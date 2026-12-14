//! Classical type declarations, I/O interfaces, array initializers, and assignments.
use super::*;

impl Checker<'_> {
    pub(super) fn declared_type(&mut self, ty: &Type) -> Value {
        let keyword = ty.name.text.as_str();
        let span = ty.name.span;
        match keyword {
            "bool" => {
                if ty.width.is_some() || ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "bool does not accept a size designator");
                    return Value::Error;
                }
                Value::Bool(None)
            }
            "int" | "uint" => {
                if ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "invalid integer type designator");
                    return Value::Error;
                }
                let unsigned = keyword == "uint";
                match ty.width {
                    None => {
                        if unsigned {
                            Value::UInt(None)
                        } else {
                            Value::Int(None)
                        }
                    }
                    Some(id) => {
                        let Some(width) = self.positive(id) else {
                            return Value::Error;
                        };
                        match expr::sized_int(width, unsigned, None) {
                            Ok(v) => v,
                            Err(msg) => {
                                self.error(span, msg);
                                Value::Error
                            }
                        }
                    }
                }
            }
            "float" => {
                if ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "invalid float type designator");
                    return Value::Error;
                }
                match ty.width {
                    None => Value::Real(None),
                    Some(id) => {
                        let Some(width) = self.positive(id) else {
                            return Value::Error;
                        };
                        match width {
                            32 => Value::Float32(None),
                            64 => Value::Real(None),
                            _ => {
                                self.error(span, "unsupported float precision (expected 32 or 64)");
                                Value::Error
                            }
                        }
                    }
                }
            }
            "angle" => {
                if ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "invalid angle type designator");
                    return Value::Error;
                }
                let width = match ty.width {
                    None => None,
                    Some(id) => {
                        let Some(w) = self.positive(id) else {
                            return Value::Error;
                        };
                        if !(1..=53).contains(&w) {
                            self.error(span, "unsupported angle precision");
                            return Value::Error;
                        }
                        Some(w)
                    }
                };
                Value::Angle { width, value: None }
            }
            "complex" => {
                if ty.width.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "invalid complex type designator");
                    return Value::Error;
                }
                let width = match &ty.element {
                    None => None,
                    Some(elem) => {
                        if elem.name.text != "float" {
                            self.error(elem.name.span, "complex element type must be float");
                            return Value::Error;
                        }
                        match self.declared_type(elem) {
                            Value::Float32(_) => Some(32),
                            Value::Real(_) => elem.width.map(|_| 64),
                            _ => return Value::Error,
                        }
                    }
                };
                Value::Complex { width, value: None }
            }
            "bit" | "creg" => {
                if ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "invalid bit type designator");
                    return Value::Error;
                }
                match ty.width {
                    None => Value::Bits {
                        width: 1,
                        scalar: true,
                    },
                    Some(id) => {
                        let Some(width) = self.positive(id) else {
                            return Value::Error;
                        };
                        if width > self.options.max_width {
                            self.issue(span, "Q3R001", "declaration width limit exceeded");
                            return Value::Error;
                        }
                        Value::Bits {
                            width,
                            scalar: false,
                        }
                    }
                }
            }
            "array" => {
                let Some(elem_ty) = &ty.element else {
                    self.error(span, "array requires an element type");
                    return Value::Error;
                };
                let elem_val = self.declared_type(elem_ty);
                let Some(element) = elem_val.scalar_type() else {
                    if elem_val != Value::Error {
                        self.error(elem_ty.name.span, "array element type must be scalar");
                    }
                    return Value::Error;
                };
                if ty.dimensions.is_empty() || ty.dimensions.len() > 7 {
                    self.error(span, "array must have between 1 and 7 dimensions");
                    return Value::Error;
                }
                let mut dims = [0usize; 7];
                let mut total = 1usize;
                for (i, &dim_id) in ty.dimensions.iter().enumerate() {
                    let Some(d) = self.positive(dim_id) else {
                        return Value::Error;
                    };
                    let Some(next) = total.checked_mul(d) else {
                        self.issue(span, "Q3R001", "array size overflow");
                        return Value::Error;
                    };
                    if next > self.options.max_width {
                        self.issue(span, "Q3R001", "array element count limit exceeded");
                        return Value::Error;
                    }
                    total = next;
                    dims[i] = d;
                }
                Value::Array {
                    element,
                    shape: Shape {
                        dims,
                        rank: ty.dimensions.len(),
                    },
                }
            }
            "duration" => {
                if ty.width.is_some() || ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "duration does not accept a size designator");
                    return Value::Error;
                }
                self.resolved.timing_used = true;
                Value::Duration(None)
            }
            "stretch" => {
                if ty.width.is_some() || ty.element.is_some() || !ty.dimensions.is_empty() {
                    self.error(span, "stretch does not accept a size designator");
                    return Value::Error;
                }
                self.resolved.timing_used = true;
                Value::Stretch
            }
            _ => {
                self.error(span, "unsupported classical type");
                Value::Error
            }
        }
    }

    pub(super) fn declare_stmt(
        &mut self,
        ty: &Type,
        name: &Name,
        constant: bool,
        init: Option<ExprId>,
    ) {
        let keyword = ty.name.text.as_str();
        if matches!(keyword, "qubit" | "qreg") {
            let width = match ty.width {
                Some(id) => {
                    let Some(n) = self.positive(id) else { return };
                    n
                }
                None => 1,
            };
            if width > self.options.max_width {
                self.issue(name.span, "Q3R001", "declaration width limit exceeded");
                return;
            }
            if self.scopes.len() != 1 {
                self.issue(name.span, "Q3S003", "qubit requires global scope");
                return;
            }
            if constant {
                self.error(name.span, "qubit cannot be const");
                return;
            }
            let view = View::whole(
                SymbolId(self.resolved.symbols.len()),
                width,
                ty.width.is_none(),
            );
            self.define(name, Binding::Quantum(view));
            return;
        }

        if keyword == "array" {
            if self.scopes.len() != 1 {
                self.issue(name.span, "Q3S003", "array requires global scope");
                return;
            }
            if constant {
                self.error(name.span, "array cannot be const");
                return;
            }
            let target = self.declared_type(ty);
            if target == Value::Error {
                return;
            }
            if let Some(init_id) = init {
                self.check_array_init(target, init_id);
            }
            if let Some(id) = self.define(name, Binding::Value(target)) {
                let r = self.resolved.globals.try_reserve(1);
                if self.allocate(name.span, r) {
                    self.resolved.globals.push(id);
                }
            }
            return;
        }

        if matches!(keyword, "bit" | "creg") {
            let target = self.declared_type(ty);
            let Value::Bits { width, scalar } = target else {
                return;
            };
            if constant {
                let Some(init_id) = init else {
                    self.error(name.span, "const declaration requires an initializer");
                    return;
                };
                let val = self.eval(init_id);
                let converted = match expr::convert(target, val, false) {
                    Ok(v) => v,
                    Err(msg) => {
                        self.error(self.program.exprs[init_id.0].span, msg);
                        return;
                    }
                };
                if converted == Value::Error {
                    return;
                }
                if !converted.is_const() {
                    self.error(
                        name.span,
                        "constant initializer is not a compile-time value",
                    );
                    return;
                }
                if let Some(id) = self.define(name, Binding::Value(converted)) {
                    let r = self.immutable.try_reserve(1);
                    if self.allocate(name.span, r) {
                        self.immutable.insert(id);
                    }
                }
                return;
            }
            let view = View::whole(SymbolId(self.resolved.symbols.len()), width, scalar);
            if let Some(init_id) = init {
                self.write(&view, init_id);
            }
            if let Some(id) = self.define(name, Binding::Classical(view))
                && self.scopes.len() == 1
            {
                let r = self.resolved.globals.try_reserve(1);
                if self.allocate(name.span, r) {
                    self.resolved.globals.push(id);
                }
            }
            return;
        }

        if keyword == "stretch" {
            if constant {
                self.error(name.span, "stretch cannot be const");
                return;
            }
            if let Some(init_id) = init {
                match self.eval(init_id) {
                    Value::Stretch | Value::Error => {}
                    _ => {
                        self.error(
                            self.program.exprs[init_id.0].span,
                            "expected a stretch expression",
                        );
                    }
                }
            }
            self.resolved.timing_used = true;
            self.runtime_check(name.span, RuntimeCheckKind::TimingSchedule);
            if let Some(id) = self.define(name, Binding::Value(Value::Stretch)) {
                let r = self.immutable.try_reserve(1);
                if self.allocate(name.span, r) {
                    self.immutable.insert(id);
                }
                if let Some(init_id) = init {
                    let r = self.resolved.stretch_constraints.try_reserve(1);
                    if self.allocate(name.span, r) {
                        self.resolved.stretch_constraints.push(StretchConstraint {
                            instance: self.instance,
                            symbol: id,
                            expr: init_id,
                            span: name.span,
                        });
                    }
                }
            }
            return;
        }

        // Classical scalar declaration.
        let target = self.declared_type(ty);
        if target == Value::Error {
            return;
        }
        if matches!(target, Value::Stretch) {
            self.error(ty.name.span, "stretch cannot be an input or output");
            return;
        }
        let binding_val = if constant {
            let Some(init_id) = init else {
                self.error(name.span, "const declaration requires an initializer");
                return;
            };
            let val = self.eval(init_id);
            match expr::convert(target, val, false) {
                Ok(Value::Error) => return,
                Ok(v) if v.is_const() => v,
                Ok(_) => {
                    self.error(
                        name.span,
                        "constant initializer is not a compile-time value",
                    );
                    return;
                }
                Err(msg) => {
                    self.error(self.program.exprs[init_id.0].span, msg);
                    return;
                }
            }
        } else {
            if let Some(init_id) = init {
                let val = self.eval(init_id);
                if let Err(msg) = expr::convert(target, val, false) {
                    self.error(self.program.exprs[init_id.0].span, msg);
                }
            }
            target
        };
        if let Some(id) = self.define(name, Binding::Value(binding_val)) {
            if constant {
                let r = self.immutable.try_reserve(1);
                if self.allocate(name.span, r) {
                    self.immutable.insert(id);
                }
            } else if self.scopes.len() == 1 {
                let r = self.resolved.globals.try_reserve(1);
                if self.allocate(name.span, r) {
                    self.resolved.globals.push(id);
                }
            }
        }
    }

    fn check_array_init(&mut self, target: Value, init_id: ExprId) {
        let Value::Array { element, shape } = target else {
            return;
        };
        let node = &self.program.exprs[init_id.0];
        let span = node.span;
        match &node.kind {
            Expr::Array(_) => {
                self.check_array_literal(element, &shape.dims[..shape.rank], init_id);
            }
            _ => {
                let val = self.eval(init_id);
                if let Err(msg) = expr::convert(target, val, false) {
                    self.error(span, msg);
                }
            }
        }
    }

    pub(super) fn concat_values(
        &mut self,
        left: Value,
        right: Value,
        span: Span,
    ) -> Result<Value, &'static str> {
        if left == Value::Error || right == Value::Error {
            return Ok(Value::Error);
        }
        match (left, right) {
            (
                Value::Array {
                    element: le,
                    shape: ls,
                },
                Value::Array {
                    element: re,
                    shape: rs,
                },
            ) => {
                if le != re
                    || ls.rank != rs.rank
                    || (1..ls.rank)
                        .any(|i| ls.dims[i] != rs.dims[i] && ls.dims[i] != 0 && rs.dims[i] != 0)
                {
                    return Err("incompatible array shapes for concatenation");
                }
                let new_d0 = if ls.dims[0] == 0 || rs.dims[0] == 0 {
                    0
                } else {
                    let Some(sum) = ls.dims[0].checked_add(rs.dims[0]) else {
                        self.issue(span, "Q3R001", "array size overflow");
                        return Ok(Value::Error);
                    };
                    sum
                };
                let mut dims = ls.dims;
                dims[0] = new_d0;
                for (d, &rd) in dims[1..ls.rank].iter_mut().zip(&rs.dims[1..ls.rank]) {
                    if *d == 0 {
                        *d = rd;
                    }
                }
                if new_d0 > 0 {
                    let mut total = 1usize;
                    for &d in &dims[..ls.rank] {
                        if d == 0 {
                            total = 0;
                            break;
                        }
                        let Some(next) = total.checked_mul(d) else {
                            self.issue(span, "Q3R001", "array size overflow");
                            return Ok(Value::Error);
                        };
                        total = next;
                    }
                    if total > self.options.max_width {
                        self.issue(span, "Q3R001", "array element count limit exceeded");
                        return Ok(Value::Error);
                    }
                }
                Ok(Value::Array {
                    element: le,
                    shape: Shape {
                        dims,
                        rank: ls.rank,
                    },
                })
            }
            (
                Value::Bits { width: w1, .. } | Value::BitString { width: w1, .. },
                Value::Bits { width: w2, .. } | Value::BitString { width: w2, .. },
            ) => {
                let Some(width) = w1.checked_add(w2) else {
                    self.issue(span, "Q3R001", "bit expression width limit exceeded");
                    return Ok(Value::Error);
                };
                if width > self.options.max_width {
                    self.issue(span, "Q3R001", "bit expression width limit exceeded");
                    return Ok(Value::Error);
                }
                if let (Value::BitString { value: v1, .. }, Value::BitString { value: v2, .. }) =
                    (left, right)
                    && width <= 128
                {
                    let combined = v1 | (v2.checked_shl(w1 as u32).unwrap_or(0));
                    Ok(Value::BitString {
                        width,
                        value: combined,
                        scalar: false,
                    })
                } else {
                    Ok(Value::Bits {
                        width,
                        scalar: false,
                    })
                }
            }
            _ => Err("concatenation requires matching array or bit operands"),
        }
    }

    fn check_array_literal(&mut self, element: ScalarType, dims: &[usize], id: ExprId) {
        let node = &self.program.exprs[id.0];
        let span = node.span;
        if !self.spend(span, 1) {
            return;
        }
        let Expr::Array(items) = &node.kind else {
            self.error(span, "expected nested array initializer");
            return;
        };
        if items.len() != dims[0] {
            self.error(span, "array initializer length mismatch");
            return;
        }
        let mut shape = Shape {
            rank: dims.len(),
            dims: [0; 7],
        };
        shape.dims[..dims.len()].copy_from_slice(dims);
        self.record_type(
            id,
            ExpressionType::Classical(Value::Array { element, shape }),
        );
        let target = element.runtime();
        for &item_id in items {
            if self.halted {
                return;
            }
            if dims.len() > 1 {
                self.check_array_literal(element, &dims[1..], item_id);
            } else {
                let val = self.eval(item_id);
                if let Err(msg) = expr::convert(target, val, false) {
                    self.error(self.program.exprs[item_id.0].span, msg);
                }
            }
        }
    }

    pub(super) fn io_stmt(&mut self, input: bool, ty: &Type, name: &Name, span: Span) {
        if self.scopes.len() != 1 {
            self.issue(
                span,
                "Q3S003",
                "input/output declaration requires global scope",
            );
            return;
        }
        let target = self.declared_type(ty);
        if target == Value::Error {
            return;
        }
        if matches!(target, Value::Stretch) {
            self.error(ty.name.span, "stretch cannot be an input or output");
            return;
        }
        let binding = match target {
            Value::Bits { width, scalar } => {
                let view = View::whole(SymbolId(self.resolved.symbols.len()), width, scalar);
                Binding::Classical(view)
            }
            other => Binding::Value(other),
        };
        let Some(id) = self.define(name, binding) else {
            return;
        };
        if input {
            let r = self.immutable.try_reserve(1);
            if self.allocate(name.span, r) {
                self.immutable.insert(id);
            }
            let r = self.resolved.inputs.try_reserve(1);
            if self.allocate(name.span, r) {
                self.resolved.inputs.push(id);
            }
        } else {
            let r = self.resolved.outputs.try_reserve(1);
            if self.allocate(name.span, r) {
                self.resolved.outputs.push(id);
            }
        }
    }

    pub(super) fn assign_stmt(&mut self, target: ExprId, op: &str, value: ExprId, span: Span) {
        let Some(root_sym) = self.lvalue_root(target) else {
            self.error(
                self.program.exprs[target.0].span,
                "invalid assignment target",
            );
            return;
        };
        if self.immutable.contains(&root_sym) {
            self.error(
                self.program.exprs[target.0].span,
                "cannot assign to const, input, readonly, or stretch variable",
            );
            return;
        }
        let rhs_node = &self.program.exprs[value.0];
        if let Expr::Measure(source) = rhs_node.kind {
            if op != "=" {
                self.error(span, "measurement requires simple assignment `=`");
                return;
            }
            self.mark_side_effect();
            self.measure_to_target(source, target, rhs_node.span);
            self.record_measurement(value, source);
            return;
        }
        if matches!(
            self.resolved.symbols[root_sym.0].kind,
            Binding::Classical(_)
        ) && op == "="
        {
            // Also evaluate classical index views if static so lower.rs can read them.
            if let Some(v) = self.view(target, false) {
                self.write(&v, value);
            }
            return;
        }
        let lhs_ty = self.eval(target);
        if lhs_ty == Value::Error {
            return;
        }
        let rhs_val = self.eval(value);
        if rhs_val == Value::Error {
            return;
        }
        if op == "=" {
            if let Err(msg) = expr::convert(lhs_ty, rhs_val, false) {
                self.error(rhs_node.span, msg);
            }
        } else {
            let Some(bin_op) = op.strip_suffix('=') else {
                self.error(span, "invalid assignment operator");
                return;
            };
            let res = if matches!(lhs_ty, Value::Duration(_) | Value::Stretch)
                || matches!(rhs_val, Value::Duration(_) | Value::Stretch)
            {
                self.timing_binary(bin_op, lhs_ty, rhs_val, span)
            } else {
                expr::binary(bin_op, lhs_ty, rhs_val)
            };
            match res {
                Ok(res) => {
                    if let Err(msg) = expr::convert(lhs_ty, res, false) {
                        self.error(span, msg);
                    }
                }
                Err(msg) => self.error(span, msg),
            }
        }
    }

    pub(super) fn lvalue_root(&mut self, mut id: ExprId) -> Option<SymbolId> {
        let mut steps = 0usize;
        loop {
            steps += 1;
            if steps > 48 {
                return None;
            }
            let node = &self.program.exprs[id.0];
            match &node.kind {
                Expr::Ident(name) => {
                    let (sym, binding) = self.lookup(name, node.span)?;
                    return match binding {
                        Binding::Classical(_) | Binding::Value(_) => Some(sym),
                        _ => None,
                    };
                }
                Expr::Index { base, .. } | Expr::MultiIndex { base, .. } => id = *base,
                _ => return None,
            }
        }
    }
}
