//! Classical indexing, slicing, and sizeof queries.
use super::conversion::{Shape, bit_pattern, from_pattern, mask};
use super::{Evaluated, Value};
use crate::ast::{ExprId, Selection};
use crate::semantic::{Checker, RuntimeCheckKind};
use qasmkit_common::Span;

impl Checker<'_> {
    pub(super) fn sizeof(&mut self, args: &[ExprId]) -> Evaluated {
        let [arr_id, rest @ ..] = args else {
            return Err("sizeof expects one or two arguments");
        };
        let shape = match self.eval(*arr_id) {
            Value::Array { shape, .. } => shape,
            Value::Error => return Ok(Value::Error),
            _ => return Err("sizeof requires an array"),
        };
        let dim = match rest {
            [] => 0usize,
            [dim_id] => {
                let Some(n) = self.integer_constant(*dim_id) else {
                    return Ok(Value::Error);
                };
                if n < 0 || n as usize >= shape.rank {
                    return Err("sizeof dimension out of range");
                }
                n as usize
            }
            _ => return Err("sizeof expects at most two arguments"),
        };
        let extent = shape.dims[dim];
        if extent == 0 {
            Ok(Value::UInt(None))
        } else {
            Ok(Value::UInt(Some(extent as i128)))
        }
    }

    pub(super) fn index_value(
        &mut self,
        base: Value,
        selections: &[Selection],
        span: Span,
    ) -> Value {
        match base {
            Value::Error => Value::Error,
            Value::Bits { width, scalar } | Value::BitString { width, scalar, .. } => {
                if scalar {
                    self.error(span, "cannot index a scalar bit");
                    return Value::Error;
                }
                if selections.len() != 1 {
                    self.error(span, "bit register supports a single index dimension");
                    return Value::Error;
                }
                self.index_bits(base, width, &selections[0], span)
            }
            Value::SizedInt { width, .. }
            | Value::Angle {
                width: Some(width), ..
            } => {
                if selections.len() != 1 {
                    self.error(span, "bit-level indexing supports a single index dimension");
                    return Value::Error;
                }
                self.index_bits(base, width, &selections[0], span)
            }
            Value::Int(_) | Value::UInt(_) | Value::Angle { width: None, .. } => {
                if selections.len() != 1 {
                    self.error(span, "bit-level indexing supports a single index dimension");
                    return Value::Error;
                }
                self.index_bits(base, 64, &selections[0], span)
            }
            Value::Array { element, shape } => {
                if selections.len() > shape.rank {
                    self.error(span, "too many array index dimensions");
                    return Value::Error;
                }
                let mut dims = [0usize; 7];
                let mut rank = 0usize;
                for (dim_idx, selection) in selections.iter().enumerate() {
                    let extent = shape.dims[dim_idx];
                    match self.check_dim_selection(selection, extent, span) {
                        DimResult::Error => return Value::Error,
                        DimResult::Scalar => {}
                        DimResult::Slice(len) => {
                            dims[rank] = len;
                            rank += 1;
                        }
                    }
                }
                for &extent in &shape.dims[selections.len()..shape.rank] {
                    dims[rank] = extent;
                    rank += 1;
                }
                if rank == 0 {
                    element.runtime()
                } else {
                    Value::Array {
                        element,
                        shape: Shape { dims, rank },
                    }
                }
            }
            _ => {
                self.error(span, "value is not indexable");
                Value::Error
            }
        }
    }

    fn index_bits(
        &mut self,
        base: Value,
        width: usize,
        selection: &Selection,
        span: Span,
    ) -> Value {
        let base_pat = bit_pattern(base).ok().and_then(|(_, p)| p);
        match selection {
            Selection::Single(id) => match self.dim_index(*id, width) {
                IndexVal::Error => Value::Error,
                IndexVal::Dynamic => Value::Bits {
                    width: 1,
                    scalar: true,
                },
                IndexVal::Static(idx) => {
                    let bit = base_pat.map(|p| (p >> idx) & 1);
                    from_pattern(
                        Value::Bits {
                            width: 1,
                            scalar: true,
                        },
                        bit,
                    )
                    .unwrap_or(Value::Error)
                }
            },
            Selection::Set(ids) => {
                if ids.is_empty() {
                    self.error(span, "empty bit selection");
                    return Value::Error;
                }
                if ids.len() > self.options.max_width {
                    self.issue(span, "Q3R001", "bit selection width limit exceeded");
                    return Value::Error;
                }
                let mut static_indices = Vec::new();
                let mut all_static = true;
                for &id in ids {
                    match self.dim_index(id, width) {
                        IndexVal::Error => return Value::Error,
                        IndexVal::Dynamic => all_static = false,
                        IndexVal::Static(i) => {
                            if all_static && static_indices.try_reserve(1).is_ok() {
                                static_indices.push(i);
                            }
                        }
                    }
                }
                if let (true, Some(p)) = (all_static, base_pat)
                    && ids.len() <= 128
                {
                    let mut out = 0u128;
                    for (dst, &src) in static_indices.iter().enumerate() {
                        out |= ((p >> src) & 1) << dst;
                    }
                    Value::BitString {
                        width: ids.len(),
                        value: out & mask(ids.len()),
                        scalar: false,
                    }
                } else {
                    Value::Bits {
                        width: ids.len(),
                        scalar: false,
                    }
                }
            }
            Selection::Range { start, step, stop } => {
                match self.static_range(*start, *step, *stop, width, span) {
                    None => Value::Error,
                    Some((first, step_val, count)) => {
                        if count > self.options.max_width {
                            self.issue(span, "Q3R001", "bit slice width limit exceeded");
                            return Value::Error;
                        }
                        if let Some(p) = base_pat
                            && count <= 128
                        {
                            let mut out = 0u128;
                            for dst in 0..count {
                                let src = (first as i128 + step_val * dst as i128) as usize;
                                out |= ((p >> src) & 1) << dst;
                            }
                            Value::BitString {
                                width: count,
                                value: out & mask(count),
                                scalar: false,
                            }
                        } else {
                            Value::Bits {
                                width: count,
                                scalar: false,
                            }
                        }
                    }
                }
            }
        }
    }

    fn check_dim_selection(
        &mut self,
        selection: &Selection,
        extent: usize,
        span: Span,
    ) -> DimResult {
        if extent == 0 {
            return match selection {
                Selection::Single(id) => match self.eval(*id).promoted() {
                    Value::Int(_) => {
                        self.dynamic_index(*id, 0);
                        DimResult::Scalar
                    }
                    Value::Error => DimResult::Error,
                    _ => {
                        self.error(self.program.exprs[id.0].span, "expected an integer index");
                        DimResult::Error
                    }
                },
                Selection::Set(_) => {
                    self.error(span, "index sets are not allowed on arrays");
                    DimResult::Error
                }
                Selection::Range { start, step, stop } => {
                    for id in [*start, *step, *stop].into_iter().flatten() {
                        match self.eval(id).promoted() {
                            Value::Int(Some(0)) if Some(id) == *step => {
                                self.error(
                                    self.program.exprs[id.0].span,
                                    "slice step must be nonzero",
                                );
                                return DimResult::Error;
                            }
                            Value::Int(None) if Some(id) == *step => {
                                self.runtime_check(
                                    self.program.exprs[id.0].span,
                                    RuntimeCheckKind::NonzeroStep(id),
                                );
                            }
                            Value::Int(_) => self.dynamic_index(id, 0),
                            Value::Error => return DimResult::Error,
                            _ => {
                                self.error(
                                    self.program.exprs[id.0].span,
                                    "expected an integer range bound",
                                );
                                return DimResult::Error;
                            }
                        }
                    }
                    DimResult::Slice(0)
                }
            };
        }
        match selection {
            Selection::Single(id) => match self.dim_index(*id, extent) {
                IndexVal::Error => DimResult::Error,
                IndexVal::Static(_) | IndexVal::Dynamic => DimResult::Scalar,
            },
            Selection::Set(_) => {
                self.error(span, "index sets are not allowed on arrays");
                DimResult::Error
            }
            Selection::Range { start, step, stop } => {
                self.array_range(*start, *step, *stop, extent)
            }
        }
    }

    fn dim_index(&mut self, id: ExprId, extent: usize) -> IndexVal {
        let loc = self.program.exprs[id.0].span;
        match self.eval(id).promoted() {
            Value::Int(Some(n)) => {
                let idx = if n < 0 { n + extent as i128 } else { n };
                if idx < 0 || idx >= extent as i128 {
                    self.error(loc, "index outside bounds");
                    IndexVal::Error
                } else {
                    IndexVal::Static(idx as usize)
                }
            }
            Value::Int(None) => {
                self.dynamic_index(id, extent);
                IndexVal::Dynamic
            }
            Value::Error => IndexVal::Error,
            _ => {
                self.error(loc, "expected integer index");
                IndexVal::Error
            }
        }
    }

    fn static_range(
        &mut self,
        start: Option<ExprId>,
        step: Option<ExprId>,
        stop: Option<ExprId>,
        extent: usize,
        span: Span,
    ) -> Option<(usize, i128, usize)> {
        let step_val = match step {
            Some(id) => {
                let loc = self.program.exprs[id.0].span;
                match self.eval(id).promoted() {
                    Value::Int(Some(0)) => {
                        self.error(loc, "slice stride cannot be zero");
                        return None;
                    }
                    Value::Int(Some(n)) => n,
                    Value::Int(None) => {
                        self.runtime_check(loc, RuntimeCheckKind::NonzeroStep(id));
                        self.error(loc, "slice stride must be a compile-time integer");
                        return None;
                    }
                    Value::Error => return None,
                    _ => {
                        self.error(loc, "expected integer slice stride");
                        return None;
                    }
                }
            }
            None => 1,
        };
        let first = match start {
            Some(id) => match self.dim_index(id, extent) {
                IndexVal::Static(i) => i,
                IndexVal::Dynamic => {
                    self.error(
                        self.program.exprs[id.0].span,
                        "slice endpoint must be a compile-time integer",
                    );
                    return None;
                }
                IndexVal::Error => return None,
            },
            None if step_val < 0 => extent - 1,
            None => 0,
        };
        let last = match stop {
            Some(id) => match self.dim_index(id, extent) {
                IndexVal::Static(i) => i,
                IndexVal::Dynamic => {
                    self.error(
                        self.program.exprs[id.0].span,
                        "slice endpoint must be a compile-time integer",
                    );
                    return None;
                }
                IndexVal::Error => return None,
            },
            None if step_val < 0 => 0,
            None => extent - 1,
        };
        if (step_val > 0 && first <= last) || (step_val < 0 && first >= last) {
            let count = 1 + (first.abs_diff(last) as u128 / step_val.unsigned_abs()) as usize;
            Some((first, step_val, count))
        } else {
            self.error(span, "empty slice selection");
            None
        }
    }

    fn array_range(
        &mut self,
        start: Option<ExprId>,
        step: Option<ExprId>,
        stop: Option<ExprId>,
        extent: usize,
    ) -> DimResult {
        let step_val = match step {
            Some(id) => {
                let loc = self.program.exprs[id.0].span;
                match self.eval(id).promoted() {
                    Value::Int(Some(0)) => {
                        self.error(loc, "slice stride cannot be zero");
                        return DimResult::Error;
                    }
                    Value::Int(Some(n)) => Some(n),
                    Value::Int(None) => {
                        self.runtime_check(loc, RuntimeCheckKind::NonzeroStep(id));
                        None
                    }
                    Value::Error => return DimResult::Error,
                    _ => {
                        self.error(loc, "expected integer slice stride");
                        return DimResult::Error;
                    }
                }
            }
            None => Some(1),
        };
        let first = match start {
            Some(id) => match self.dim_index(id, extent) {
                IndexVal::Static(i) => Some(i),
                IndexVal::Dynamic => None,
                IndexVal::Error => return DimResult::Error,
            },
            None => step_val.map(|s| if s < 0 { extent - 1 } else { 0 }),
        };
        let last = match stop {
            Some(id) => match self.dim_index(id, extent) {
                IndexVal::Static(i) => Some(i),
                IndexVal::Dynamic => None,
                IndexVal::Error => return DimResult::Error,
            },
            None => step_val.map(|s| if s < 0 { 0 } else { extent - 1 }),
        };
        match (first, step_val, last) {
            (Some(f), Some(s), Some(l)) => {
                if (s > 0 && f <= l) || (s < 0 && f >= l) {
                    let count = 1 + (f.abs_diff(l) as u128 / s.unsigned_abs()) as usize;
                    DimResult::Slice(count)
                } else {
                    // Empty range is valid in OpenQASM 3.1 array slicing.
                    DimResult::Slice(0)
                }
            }
            _ => DimResult::Slice(0),
        }
    }
}

enum IndexVal {
    Static(usize),
    Dynamic,
    Error,
}

enum DimResult {
    Scalar,
    Slice(usize),
    Error,
}
