//! Classical initialization and executable feedback condition lowering.
use super::*;

impl<'a> Lower<'a> {
    pub(super) fn initialize(
        &mut self,
        symbol: SymbolId,
        view: &View,
        init_id: ExprId,
        s: Span,
    ) -> Result<()> {
        if self.value(init_id).is_none() {
            return Err(unsupported(s, "non-constant classical bit initializer"));
        }
        if !self.is_zero_bit_initializer(init_id, 0) {
            return Err(unsupported(
                s,
                "non-zero classical bit initializer is not supported in IR",
            ));
        }
        let layout = self
            .layout
            .get(&symbol)
            .copied()
            .ok_or_else(|| unsupported(s, "missing storage layout"))?;
        for i in 0..view.len() {
            self.mark_ready(layout.base + i);
        }
        Ok(())
    }

    fn is_zero_bit_initializer(&self, id: ExprId, depth: usize) -> bool {
        if depth > 48 {
            return false;
        }
        let unwrapped = self.unwrap_paren(id);
        if let Some(val) = self.value(unwrapped)
            && (matches!(
                val,
                Value::Int(Some(0))
                    | Value::UInt(Some(0))
                    | Value::Bool(Some(false))
                    | Value::SizedInt { value: Some(0), .. }
                    | Value::BitString { value: 0, .. }
            ) || matches!(val, Value::Bits { .. })
                && self
                    .source
                    .wide_bitstring(self.instance, unwrapped)
                    .is_some_and(UnsignedInt::is_zero))
        {
            return true;
        }
        match &self.program().exprs[unwrapped.0].kind {
            Expr::Binary { op, left, right } if op == "++" => {
                self.is_zero_bit_initializer(*left, depth + 1)
                    && self.is_zero_bit_initializer(*right, depth + 1)
            }
            _ => false,
        }
    }

    pub(super) fn branch(
        &mut self,
        cond_id: ExprId,
        then_block: &Block,
        else_block: Option<&Block>,
        block: ir::BlockId,
        depth: usize,
        s: Span,
    ) -> Result<()> {
        if let Some(truth) = self.value(cond_id).and_then(const_condition_value) {
            let selected = if truth { Some(then_block) } else { else_block };
            if let Some(selected) = selected {
                self.body(selected, block, depth + 1)?;
            }
            return Ok(());
        }
        if self.ops == 0 {
            return Err(Diagnostic::error("lowered instruction limit exceeded")
                .with_code("Q3R001")
                .with_primary_label(s, "operation budget exhausted"));
        }
        let (var, rhs_uint, swap) = self.extract_condition(cond_id)?;
        let lhs = self.expr(ExprNode::Var(var, s))?;
        let rhs = self.expr(ExprNode::UnsignedInt(rhs_uint, s))?;
        let cond_expr = self.expr(ExprNode::Binary {
            op: ir::BinaryOp::Eq,
            lhs,
            rhs,
            span: s,
        })?;

        let (then_ir, else_ir) = if self.unready == 0 {
            // Fast path: all storage is already definitely initialized on entry.
            let then_ir = self.new_block(s)?;
            self.body(then_block, then_ir, depth)?;
            let else_ir = if let Some(eb) = else_block {
                let id = self.new_block(s)?;
                self.body(eb, id, depth)?;
                Some(id)
            } else {
                None
            };
            (then_ir, else_ir)
        } else {
            self.spend(self.facts.len().saturating_mul(2), s)?;
            let mut entry_facts = vector(self.facts.len(), s)?;
            entry_facts.extend_from_slice(&self.facts);
            let entry_unready = self.unready;

            let then_ir = self.new_block(s)?;
            self.body(then_block, then_ir, depth)?;
            let then_facts = std::mem::replace(&mut self.facts, entry_facts);
            self.unready = entry_unready;

            let else_ir = if let Some(eb) = else_block {
                let id = self.new_block(s)?;
                self.body(eb, id, depth)?;
                Some(id)
            } else {
                None
            };

            // Join initialization facts across both control-flow paths.
            let mut unready = 0usize;
            for (dst, src) in self.facts.iter_mut().zip(then_facts) {
                dst.ready &= src.ready;
                if !dst.ready {
                    unready += 1;
                }
            }
            self.unready = unready;
            (then_ir, else_ir)
        };

        let (ir_then, ir_else) = if swap {
            let empty_or_else = match else_ir {
                Some(id) => id,
                None => self.new_block(s)?,
            };
            (empty_or_else, Some(then_ir))
        } else {
            (then_ir, else_ir)
        };

        self.emit(
            block,
            Op::If {
                condition: cond_expr,
                then_block: ir_then,
                else_block: ir_else,
                span: s,
            },
        )
    }

    fn new_block(&mut self, s: Span) -> Result<ir::BlockId> {
        let id = push(&mut self.ir.blocks, ir::Block::default(), s)?;
        Ok(ir::BlockId::new(id))
    }

    fn unwrap_paren(&self, mut id: ExprId) -> ExprId {
        let mut steps = 0usize;
        while steps < 48 {
            steps += 1;
            if let Expr::Paren(inner) = self.program().exprs[id.0].kind {
                id = inner;
            } else {
                break;
            }
        }
        id
    }

    fn whole_bitreg(&self, id: ExprId) -> Option<(ir::VarId, usize, Layout)> {
        let id = self.unwrap_paren(id);
        let node = &self.program().exprs[id.0];
        let Expr::Ident(_) = &node.kind else {
            return None;
        };
        let sym = self.symbols.get(&(self.instance, node.span)).copied()?;
        let Binding::Classical(view) = self.binding(sym) else {
            return None;
        };
        if view.is_scalar() {
            return None;
        }
        let layout = self.layout.get(&sym).copied()?;
        let var = ir::VarId::new(layout.index);
        if matches!(self.ir.vars[var.index()].ty, ir::ClassicalType::BitReg(_)) {
            Some((var, view.len(), layout))
        } else {
            None
        }
    }

    fn check_reg_ready(&self, layout: Layout, width: usize, read_span: Span) -> Result<()> {
        for i in 0..width {
            let fact = self.facts[layout.base + i];
            if !fact.ready {
                return Err(uninit(read_span, fact.span));
            }
        }
        Ok(())
    }

    fn const_unsigned(&self, id: ExprId) -> Option<UnsignedInt> {
        let unwrapped = self.unwrap_paren(id);
        if let Some(wide) = self.source.wide_bitstring(self.instance, unwrapped) {
            return wide.try_clone().ok();
        }
        let n = match self.value(id)? {
            Value::Int(Some(n))
            | Value::SizedInt {
                unsigned: false,
                value: Some(n),
                ..
            } if n >= 0 => n as u128,
            Value::UInt(Some(u)) => u,
            Value::SizedInt {
                unsigned: true,
                value: Some(n),
                ..
            } => n as u128,
            Value::BitString {
                value,
                scalar: false,
                ..
            } => value,
            _ => return None,
        };
        UnsignedInt::from_decimal_str(&n.to_string())
    }

    fn scalar_bit(&self, id: ExprId) -> Option<(ir::VarId, Layout)> {
        let id = self.unwrap_paren(id);
        let node = &self.program().exprs[id.0];
        let Expr::Ident(_) = &node.kind else {
            return None;
        };
        let sym = self.symbols.get(&(self.instance, node.span)).copied()?;
        let Binding::Classical(view) = self.binding(sym) else {
            return None;
        };
        if !view.is_scalar() {
            return None;
        }
        let layout = self.layout.get(&sym).copied()?;
        let var = ir::VarId::new(layout.index);
        if self.ir.vars[var.index()].ty == ir::ClassicalType::Bit {
            Some((var, layout))
        } else {
            None
        }
    }

    fn const_bit(&self, id: ExprId) -> Option<UnsignedInt> {
        let n = match self.value(id)? {
            Value::Int(Some(0))
            | Value::UInt(Some(0))
            | Value::SizedInt { value: Some(0), .. }
            | Value::Bool(Some(false))
            | Value::BitString {
                value: 0, width: 1, ..
            } => 0u64,
            Value::Int(Some(1))
            | Value::UInt(Some(1))
            | Value::SizedInt { value: Some(1), .. }
            | Value::Bool(Some(true))
            | Value::BitString {
                value: 1, width: 1, ..
            } => 1u64,
            _ => return None,
        };
        Some(UnsignedInt::from(n))
    }

    fn extract_condition(&self, cond_id: ExprId) -> Result<(ir::VarId, UnsignedInt, bool)> {
        let cond_id = self.unwrap_paren(cond_id);
        let node = &self.program().exprs[cond_id.0];
        let s = node.span;
        if let Some((var, layout)) = self.scalar_bit(cond_id) {
            self.check_reg_ready(layout, 1, s)?;
            return Ok((var, UnsignedInt::from(1u64), false));
        }
        match &node.kind {
            Expr::Unary { op, value } if op == "!" => {
                if let Some((var, layout)) = self.scalar_bit(*value) {
                    self.check_reg_ready(layout, 1, s)?;
                    return Ok((var, UnsignedInt::from(0u64), false));
                }
                Err(unsupported(
                    s,
                    "condition cannot be lowered to executable IR equality",
                ))
            }
            Expr::Cast { ty, value } if ty.name.text == "bool" => {
                if let Some((var, layout)) = self.scalar_bit(*value) {
                    self.check_reg_ready(layout, 1, s)?;
                    return Ok((var, UnsignedInt::from(1u64), false));
                }
                if let Some((var, width, layout)) = self.whole_bitreg(*value) {
                    self.check_reg_ready(layout, width, s)?;
                    if width == 1 {
                        return Ok((var, UnsignedInt::from(1u64), false));
                    }
                    return Ok((var, UnsignedInt::from(0u64), true));
                }
                Err(unsupported(
                    s,
                    "condition requires a scalar bit, whole bit register equality, or bool(bit[n])",
                ))
            }
            Expr::Binary { op, left, right } if matches!(op.as_str(), "==" | "!=") => {
                let swap = op == "!=";
                for (reg_expr, val_expr) in [(*left, *right), (*right, *left)] {
                    if let Some((var, layout)) = self.scalar_bit(reg_expr)
                        && let Some(k) = self.const_bit(val_expr)
                    {
                        self.check_reg_ready(layout, 1, s)?;
                        return Ok((var, k, swap));
                    }
                    if let Some((var, width, layout)) = self.whole_bitreg(reg_expr)
                        && let Some(k) = self.const_unsigned(val_expr)
                    {
                        self.check_reg_ready(layout, width, s)?;
                        return Ok((var, k, swap));
                    }
                }
                Err(unsupported(
                    s,
                    "condition requires scalar bit or whole bit register comparison against a compile-time constant",
                ))
            }
            _ => Err(unsupported(
                s,
                "condition cannot be lowered to executable IR equality",
            )),
        }
    }
}

fn const_condition_value(value: Value) -> Option<bool> {
    match value {
        Value::Bool(Some(value)) => Some(value),
        Value::BitString {
            width: 1,
            scalar: true,
            value,
        } => Some(value != 0),
        _ => None,
    }
}
