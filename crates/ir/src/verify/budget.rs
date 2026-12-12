//! Charge the flat representation before cloning it or allocating graph state.
//! Work counts stored nodes, references, intervals and text bytes. Shared gate
//! bodies are charged once, regardless of how many paths reach them.
use crate::*;
use qasmkit_common::Span;

type Check = Result<(), IrError>;

fn debit(left: &mut usize, count: usize, span: Span, message: &'static str) -> Check {
    *left = left
        .checked_sub(count)
        .ok_or_else(|| IrError::new("IR001", span, message))?;
    Ok(())
}

fn check_len(len: usize, limit: usize, span: Span, message: &'static str) -> Check {
    if len > limit || u32::try_from(len).is_err() {
        return Err(IrError::new("IR001", span, message));
    }
    Ok(())
}

struct Remaining {
    work: usize,
    entries: usize,
    ops: usize,
    operands: usize,
}

impl Remaining {
    fn visit(&mut self, n: usize, span: Span) -> Check {
        debit(&mut self.work, n, span, "verification work limit exceeded")
    }

    fn declarations(&mut self, n: usize, span: Span) -> Check {
        check_len(n, self.entries, span, "declaration table limit exceeded")?;
        self.entries -= n;
        self.visit(n, span)
    }

    fn operations(&mut self, n: usize, span: Span) -> Check {
        debit(&mut self.ops, n, span, "operation limit exceeded")?;
        self.visit(n, span)
    }

    fn operands(&mut self, n: usize, span: Span) -> Check {
        debit(&mut self.operands, n, span, "operand limit exceeded")?;
        self.visit(n, span)
    }

    fn call<Q>(
        &mut self,
        modifiers: &[Modifier<Q>],
        params: &[Param],
        targets: &[Q],
        span: Span,
    ) -> Check {
        self.visit(1, span)?; // Callee
        self.operands(targets.len(), span)?;
        self.operands(params.len(), span)?;
        self.visit(modifiers.len(), span)?;
        for modifier in modifiers {
            match modifier {
                Modifier::Inv => (),
                Modifier::Pow(_) => self.operands(1, span)?,
                Modifier::Controls(group) => self.operands(group.len(), span)?,
            }
        }
        Ok(())
    }
}

pub(super) fn preflight(p: &IrProgram, o: &VerifyOptions) -> Result<usize, IrError> {
    let span = Span::DUMMY;
    if p.num_qubits > o.max_qubits {
        return Err(IrError::new("IR001", span, "qubit limit exceeded"));
    }
    check_len(p.blocks.len(), o.max_blocks, span, "block limit exceeded")?;
    check_len(
        p.exprs.len(),
        o.max_expr_nodes,
        span,
        "expression node limit exceeded",
    )?;
    check_len(
        p.hardware_qubits.len(),
        usize::MAX,
        span,
        "hardware table too large",
    )?;
    let mut budget = Remaining {
        work: o.max_work,
        entries: o.max_table_entries,
        ops: o.max_ops,
        operands: o.max_operands,
    };
    budget.visit(1, span)?; // Entry edge
    budget.visit(p.blocks.len(), span)?;
    budget.visit(p.exprs.len(), span)?;
    budget.visit(p.hardware_qubits.len(), span)?;
    budget.declarations(p.qregs.len(), span)?;
    budget.declarations(p.vars.len(), span)?;
    budget.declarations(p.gates.len(), span)?;
    for reg in &p.qregs {
        budget.visit(reg.name.len(), reg.span)?;
        budget.visit(1, reg.span)?; // Register interval
    }
    for var in &p.vars {
        budget.visit(var.name.len(), var.span)?;
        budget.operands(usize::from(var.init.is_some()), var.span)?;
        // Exact fit checks may repeatedly divide base-10^9 limbs by 2^32.
        // Charge a conservative square bound only for literal initializers.
        // Register comparisons never compute or narrow the integer's width.
        if let ClassicalType::BitReg(_) = var.ty
            && let Some(ExprNode::UnsignedInt(value, span)) =
                var.init.and_then(|id| p.exprs.get(id.index()))
        {
            let limbs = value.as_str().len().div_ceil(9);
            let work = limbs.checked_mul(limbs).ok_or_else(|| {
                IrError::new("IR001", *span, "integer width check exceeds work limit")
            })?;
            budget.visit(work, *span)?;
        }
    }
    for gate in &p.gates {
        budget.visit(gate.name.len(), gate.span)?;
        for names in [&gate.params, &gate.qubits] {
            budget.declarations(names.len(), gate.span)?;
            for name in names {
                budget.visit(name.len(), gate.span)?;
            }
        }
        if let GateDefKind::Composite { body } = &gate.kind {
            budget.operations(body.len(), gate.span)?;
            for op in body {
                match op {
                    GateBodyOp::GateCall {
                        modifiers,
                        params,
                        targets,
                        span,
                        ..
                    } => budget.call(modifiers, params, targets, *span)?,
                    GateBodyOp::Barrier {
                        targets: GateBarrierTargets::Qubits(ids),
                        span,
                    } => budget.operands(ids.len(), *span)?,
                    GateBodyOp::Barrier {
                        targets: GateBarrierTargets::AllParams,
                        ..
                    } => (),
                }
            }
        }
    }
    for block in &p.blocks {
        budget.operations(block.ops.len(), span)?;
        for op in &block.ops {
            let span = op.span();
            match op {
                Op::GateCall {
                    modifiers,
                    params,
                    targets,
                    ..
                } => budget.call(modifiers, params, targets, span)?,
                Op::Measure { target, .. } => {
                    budget.operands(1 + usize::from(target.is_some()), span)?
                }
                Op::Reset { .. } => budget.operands(1, span)?,
                Op::Barrier {
                    targets: BarrierTargets::Qubits(ids),
                    ..
                } => budget.operands(ids.len(), span)?,
                Op::Barrier {
                    targets: BarrierTargets::All | BarrierTargets::Prefix(_),
                    ..
                } => (),
                Op::If { .. } => {
                    budget.operands(1, span)?;
                    budget.visit(op.child_blocks().count(), span)?;
                }
            }
        }
    }
    for expr in &p.exprs {
        let span = expr.span();
        match expr {
            ExprNode::UnsignedInt(value, _) => budget.visit(value.as_str().len(), span)?,
            ExprNode::Var(..) | ExprNode::GateParam(..) | ExprNode::Clbit(..) => {
                budget.operands(1, span)?
            }
            ExprNode::Unary { .. } | ExprNode::Binary { .. } | ExprNode::MathCall { .. } => {
                budget.operands(expr.child_count(), span)?
            }
            ExprNode::Bool(..) | ExprNode::Int(..) | ExprNode::Float(..) | ExprNode::Pi(_) => (),
        }
    }
    Ok(budget.work)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_formals_and_utf8_bytes_use_separate_budgets() {
        let mut p = IrProgram::default();
        p.gates.push(GateDef {
            name: "g".into(),
            qubits: vec!["q".into()],
            params: vec!["θ".into()],
            kind: GateDefKind::Opaque,
            span: Span::DUMMY,
        });
        // Entry edge, block, three declarations, four UTF-8 bytes.
        let mut options = VerifyOptions {
            max_work: 9,
            max_table_entries: 3,
            ..Default::default()
        };
        preflight(&p, &options).unwrap();
        options.max_work -= 1;
        assert!(preflight(&p, &options).is_err());
        options.max_work += 1;
        options.max_table_entries -= 1;
        assert!(preflight(&p, &options).is_err());
    }

    #[test]
    fn nested_controls_and_power_are_operands() {
        let mut p = IrProgram {
            num_qubits: 3,
            ..Default::default()
        };
        let qubit = |i| QubitOperand::Static(QubitId::new(i));
        p.blocks[0].ops.push(Op::GateCall {
            target: GateTarget::Standard(StandardGate::X),
            targets: vec![qubit(0)],
            params: vec![],
            modifiers: vec![
                Modifier::Pow(Param::Float(2.0)),
                Modifier::Controls(vec![
                    Control {
                        qubit: qubit(1),
                        value: true,
                    },
                    Control {
                        qubit: qubit(2),
                        value: false,
                    },
                ]),
            ],
            span: Span::DUMMY,
        });
        let mut options = VerifyOptions {
            max_operands: 4,
            ..Default::default()
        };
        preflight(&p, &options).unwrap();
        options.max_operands -= 1;
        assert!(preflight(&p, &options).is_err());
    }
}
