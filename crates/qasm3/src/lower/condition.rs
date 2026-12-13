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
        let Some(val) = self.value(init_id) else {
            return Err(unsupported(s, "non-constant classical bit initializer"));
        };
        let unwrapped = self.unwrap_paren(init_id);
        let is_zero = matches!(
            val,
            Value::Int(Some(0))
                | Value::UInt(Some(0))
                | Value::Bool(Some(false))
                | Value::SizedInt { value: Some(0), .. }
                | Value::BitString { value: 0, .. }
        ) || (matches!(val, Value::Bits { .. })
            && self
                .source
                .wide_bitstring(self.instance, unwrapped)
                .is_some_and(UnsignedInt::is_zero));
        if !is_zero {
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
            self.facts[layout.base + i].ready = true;
        }
        Ok(())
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

        self.spend(self.facts.len().saturating_mul(2), s)?;
        let mut entry_facts = vector(self.facts.len(), s)?;
        entry_facts.extend_from_slice(&self.facts);

        let then_ir = self.new_block(s)?;
        self.body(then_block, then_ir, depth)?;
        let then_facts = std::mem::replace(&mut self.facts, entry_facts);

        let else_ir = if let Some(eb) = else_block {
            let id = self.new_block(s)?;
            self.body(eb, id, depth)?;
            Some(id)
        } else {
            None
        };

        // Join initialization facts across both control-flow paths.
        for (dst, src) in self.facts.iter_mut().zip(then_facts) {
            dst.ready &= src.ready;
        }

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
            Value::Int(Some(n)) | Value::UInt(Some(n)) | Value::SizedInt { value: Some(n), .. }
                if n >= 0 =>
            {
                n as u128
            }
            Value::BitString {
                value,
                scalar: false,
                ..
            } => value,
            _ => return None,
        };
        UnsignedInt::from_decimal_str(&n.to_string())
    }

    fn extract_condition(&self, cond_id: ExprId) -> Result<(ir::VarId, UnsignedInt, bool)> {
        let cond_id = self.unwrap_paren(cond_id);
        let node = &self.program().exprs[cond_id.0];
        let s = node.span;
        match &node.kind {
            Expr::Cast { ty, value } if ty.name.text == "bool" => {
                if let Some((var, width, layout)) = self.whole_bitreg(*value) {
                    self.check_reg_ready(layout, width, s)?;
                    if width == 1 {
                        return Ok((var, UnsignedInt::from(1u64), false));
                    }
                    return Ok((var, UnsignedInt::from(0u64), true));
                }
                Err(unsupported(
                    s,
                    "condition requires a whole bit register equality or bool(bit[n])",
                ))
            }
            Expr::Binary { op, left, right } if matches!(op.as_str(), "==" | "!=") => {
                let swap = op == "!=";
                for (reg_expr, val_expr) in [(*left, *right), (*right, *left)] {
                    if let Some((var, width, layout)) = self.whole_bitreg(reg_expr)
                        && let Some(k) = self.const_unsigned(val_expr)
                    {
                        self.check_reg_ready(layout, width, s)?;
                        return Ok((var, k, swap));
                    }
                }
                Err(unsupported(
                    s,
                    "condition requires whole bit register comparison against a compile-time constant",
                ))
            }
            _ => Err(unsupported(
                s,
                "condition cannot be lowered to executable IR equality",
            )),
        }
    }
}
