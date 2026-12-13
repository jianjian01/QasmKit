//! Select a basis from the verified, reachable circuit before evaluating parameters.
use crate::{Budget, SimError};
use qasmkit_common::Span;
use qasmkit_ir::{
    ClbitRef, ExprNode, GateBodyOp, GateDefKind, GateId, GateTarget, InlineBasis,
    IrCapabilities as Caps, Modifier, Op, StandardGate, VerifiedIr, inline_gates,
};

pub(crate) fn lower(
    ir: &VerifiedIr,
    budget: &mut Budget,
    samples: bool,
) -> Result<Option<VerifiedIr>, SimError> {
    let caps = ir.capabilities();
    if caps.contains(Caps::CLASSICAL_COMPUTE) {
        budget.work(ir.vars().len())?;
        if let Some(var) = ir.vars().iter().find(|var| var.init.is_some()) {
            return Err(SimError::unsupported(
                "explicit classical initialization",
                var.span,
            ));
        }
    }
    check_blocks(ir, budget, None, samples)?;
    if caps.contains(Caps::GENERAL_POWER) {
        return Err(SimError::unsupported(
            "general gate power",
            power_span(ir, budget)?,
        ));
    }
    if caps.contains(Caps::DYNAMIC_ANGLES) {
        // A mutable read in a condition may precede the offending angle.
        // Restrict the search to expressions used by gate calls.
        let span = dynamic_angle_span(ir, budget)?;
        return Err(SimError::unsupported("dynamic gate angle", span));
    }

    // IR verification already scanned the transitive closure, including modifiers
    // on calls inside composite gates and excluding uncalled definitions.
    let basis = if caps.contains(Caps::GATE_MODIFIERS) {
        InlineBasis::UniversalUCx
    } else if caps.contains(Caps::USER_GATES) || caps.contains(Caps::OPAQUE_GATES) {
        InlineBasis::AllStandard
    } else {
        return Ok(None);
    };
    budget.check_ir(ir, false)?;
    budget.options.inline.basis = basis;
    budget.limit_inline();
    let output = inline_gates(ir, &budget.options.inline)?;
    budget.check_ir(&output, true)?;
    let basis = budget.options.inline.basis.clone();
    check_blocks(&output, budget, Some(&basis), samples)?;
    Ok(Some(output))
}

fn dynamic_angle_span(ir: &VerifiedIr, budget: &mut Budget) -> Result<Span, SimError> {
    let n = ir.exprs().len();
    budget.work(n)?;
    let mut seen = budget.reserve(n)?;
    seen.resize(n, false);
    let mut stack = budget.reserve(n)?;
    for block in ir.blocks() {
        budget.work(block.ops.len())?;
        for op in &block.ops {
            let Op::GateCall { params, .. } = op else {
                continue;
            };
            budget.work(params.len())?;
            for param in params {
                let qasmkit_ir::Param::Expr(root) = param else {
                    continue;
                };
                if !std::mem::replace(&mut seen[root.index()], true) {
                    stack.push(*root);
                }
                while let Some(id) = stack.pop() {
                    let node = &ir.exprs()[id.index()];
                    match node {
                        ExprNode::Var(var, span) | ExprNode::Clbit(ClbitRef { var, .. }, span)
                            if !ir.vars()[var.index()].is_const =>
                        {
                            return Ok(*span);
                        }
                        _ => (),
                    }
                    budget.work(node.child_count())?;
                    for child in node.children() {
                        if !std::mem::replace(&mut seen[child.index()], true) {
                            stack.push(child);
                        }
                    }
                }
            }
        }
    }
    Ok(Span::DUMMY)
}

fn check_blocks(
    ir: &VerifiedIr,
    budget: &mut Budget,
    basis: Option<&InlineBasis>,
    samples: bool,
) -> Result<(), SimError> {
    // Verification guarantees a single entry tree with no orphan blocks.
    budget.work(ir.blocks().len())?;
    for block in ir.blocks() {
        budget.work(block.ops.len())?;
        for op in &block.ops {
            match op {
                Op::Barrier { .. } => (),
                Op::GateCall {
                    target,
                    modifiers,
                    span,
                    ..
                } => {
                    let Some(basis) = basis else { continue };
                    if !modifiers.is_empty() {
                        return Err(SimError::unsupported("residual gate modifiers", *span));
                    }
                    match (basis, target) {
                        (InlineBasis::AllStandard, GateTarget::Standard(_))
                        | (
                            InlineBasis::UniversalUCx,
                            GateTarget::Standard(
                                StandardGate::U | StandardGate::Cx | StandardGate::GPhase,
                            ),
                        ) => (),
                        _ => {
                            return Err(SimError::unsupported(
                                "gate outside the selected basis",
                                *span,
                            ));
                        }
                    }
                }
                Op::Measure { .. } | Op::Reset { .. } | Op::If { .. } if samples => (),
                Op::Measure { span, .. } => {
                    return Err(SimError::unsupported("measurement", *span));
                }
                Op::Reset { span, .. } => return Err(SimError::unsupported("reset", *span)),
                Op::If { span, .. } => {
                    return Err(SimError::unsupported("classical branch", *span));
                }
                _ => return Err(SimError::unsupported("unknown operation", op.span())),
            }
        }
    }
    Ok(())
}

// GENERAL_POWER is aggregate. Only attribute it to a call if every reachable
// power has the same source location. Leave classification entirely to IR.
fn power_span(ir: &VerifiedIr, budget: &mut Budget) -> Result<Span, SimError> {
    let n = ir.gates().len();
    budget.work(n)?;
    let mut seen = budget.reserve(n)?;
    seen.resize(n, false);
    let mut pending = budget.reserve(n)?;
    let mut location = None;
    let mut record =
        |target: GateTarget, has_power: bool, span: Span, pending: &mut Vec<GateId>| {
            if let GateTarget::User(id) = target
                && !seen[id.index()]
            {
                seen[id.index()] = true;
                pending.push(id);
            }
            if has_power {
                location = Some(match location {
                    Some(previous) if previous != span => Span::DUMMY,
                    _ => span,
                });
            }
        };
    for block in ir.blocks() {
        let ops = &block.ops;
        budget.work(ops.len())?;
        for op in ops {
            if let Op::GateCall {
                target,
                modifiers,
                span,
                ..
            } = op
            {
                budget.work(modifiers.len())?;
                record(
                    *target,
                    modifiers.iter().any(|m| matches!(m, Modifier::Pow(_))),
                    *span,
                    &mut pending,
                );
            }
        }
    }
    while let Some(id) = pending.pop() {
        if let GateDefKind::Composite { body } = &ir.gates()[id.index()].kind {
            budget.work(body.len())?;
            for op in body {
                if let GateBodyOp::GateCall {
                    target,
                    modifiers,
                    span,
                    ..
                } = op
                {
                    budget.work(modifiers.len())?;
                    record(
                        *target,
                        modifiers.iter().any(|m| matches!(m, Modifier::Pow(_))),
                        *span,
                        &mut pending,
                    );
                }
            }
        }
    }
    Ok(location.unwrap_or(Span::DUMMY))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompileOptions, ResourceLimits};
    use qasmkit_common::SourceId;
    use qasmkit_ir::{
        BinaryOp, Control, ExprNode, GateQubitId, InlineError, InlineLimitKind, IrBuilder, Param,
        QubitOperand,
    };

    const CALL: Span = Span::new(SourceId::new(1), 10, 20);
    const BODY: Span = Span::new(SourceId::new(1), 30, 40);

    fn run(builder: IrBuilder) -> Result<Option<VerifiedIr>, SimError> {
        let ir = builder.build_verified(&Default::default()).unwrap();
        let mut options = CompileOptions::default();
        options.inline.max_pow_unroll = 8;
        lower(
            &ir,
            &mut Budget::new(&options, ResourceLimits::default()),
            false,
        )
    }

    fn powered(
        composite: bool,
        powers: impl FnOnce(&mut IrBuilder) -> Vec<Param>,
    ) -> Result<Option<VerifiedIr>, SimError> {
        let mut b = IrBuilder::new();
        let r = b.add_qreg("q", 1, CALL).unwrap();
        let q = b.qubit(r, 0, CALL).unwrap();
        let params = powers(&mut b);
        let gate = GateTarget::Standard(StandardGate::H);
        if composite {
            let id = b
                .define_composite(
                    "wrapper",
                    vec![],
                    vec!["a".into()],
                    vec![GateBodyOp::GateCall {
                        target: gate,
                        modifiers: params.into_iter().map(Modifier::Pow).collect(),
                        params: vec![],
                        targets: vec![GateQubitId::new(0)],
                        span: BODY,
                    }],
                    BODY,
                )
                .unwrap();
            b.entry()
                .gate(GateTarget::User(id), vec![], &[q], CALL)
                .unwrap();
        } else {
            b.entry()
                .push(Op::GateCall {
                    target: gate,
                    modifiers: params.into_iter().map(Modifier::Pow).collect(),
                    params: vec![],
                    targets: vec![QubitOperand::Static(q)],
                    span: CALL,
                })
                .unwrap();
        }
        run(b)
    }

    fn assert_unroll(result: Result<Option<VerifiedIr>, SimError>) {
        assert!(
            matches!(
                result,
                Err(SimError::Inline(InlineError::ResourceLimit {
                    kind: InlineLimitKind::PowUnroll,
                    limit: 8,
                    ..
                }))
            ),
            "{result:?}"
        );
    }

    #[test]
    fn power_classification_precedes_unrolling() {
        let bound = 9_007_199_254_740_992.0;
        for composite in [false, true] {
            for value in [bound, -bound] {
                assert_unroll(powered(composite, |_| vec![Param::Float(value)]));
            }
            assert_unroll(powered(composite, |b| {
                vec![Param::Expr(b.expr(ExprNode::Int(i64::MIN, BODY)).unwrap())]
            }));
            let span = if composite { BODY } else { CALL };
            for result in [
                powered(composite, |_| vec![Param::Float(bound + 2.0)]),
                powered(composite, |b| {
                    let lhs = b.expr(ExprNode::Int(1, span)).unwrap();
                    let rhs = b.expr(ExprNode::Int(1, span)).unwrap();
                    vec![Param::Expr(
                        b.expr(ExprNode::Binary {
                            op: BinaryOp::Add,
                            lhs,
                            rhs,
                            span,
                        })
                        .unwrap(),
                    )]
                }),
            ] {
                assert!(
                    matches!(result, Err(SimError::Unsupported {span: s, ..}) if s == span),
                    "{result:?}"
                );
            }
        }
    }

    #[test]
    fn zero_power_does_not_bypass_the_unroll_limit() {
        for composite in [false, true] {
            let ir = powered(composite, |_| vec![Param::Float(0.0)])
                .unwrap()
                .unwrap();
            assert!(ir.blocks()[ir.entry().index()].ops.is_empty());
            for pair in [[0.0, 9.0], [9.0, 0.0]] {
                assert_unroll(powered(composite, |_| pair.map(Param::Float).to_vec()));
            }
        }
    }

    #[test]
    fn bare_gates_avoid_decomposition() {
        assert!(powered(false, |_| vec![]).unwrap().is_none());
        let ir = powered(true, |_| vec![]).unwrap().unwrap();
        assert!(matches!(
            &ir.blocks()[ir.entry().index()].ops[..],
            [Op::GateCall {
                target: GateTarget::Standard(StandardGate::H),
                ..
            }]
        ));
    }

    #[test]
    fn controlled_gate_forces_strict_basis_even_without_user_gates() {
        for value in [false, true] {
            let mut b = IrBuilder::new();
            let r = b.add_qreg("q", 2, CALL).unwrap();
            let control = QubitOperand::Static(b.qubit(r, 0, CALL).unwrap());
            let target = QubitOperand::Static(b.qubit(r, 1, CALL).unwrap());
            b.entry()
                .push(Op::GateCall {
                    target: GateTarget::Standard(StandardGate::X),
                    modifiers: vec![
                        Modifier::Controls(vec![Control::new(control, value)]),
                        Modifier::Inv,
                    ],
                    params: vec![],
                    targets: vec![target],
                    span: CALL,
                })
                .unwrap();
            let ir = run(b).unwrap().unwrap();
            assert!(!ir.capabilities().contains(Caps::GATE_MODIFIERS));
            assert!(
                ir.blocks()[ir.entry().index()]
                    .ops
                    .iter()
                    .any(|op| matches!(
                        op,
                        Op::GateCall {
                            target: GateTarget::Standard(StandardGate::Cx),
                            ..
                        }
                    ))
            );
        }
    }

    #[test]
    fn unused_power_and_opaque_definition_do_not_trigger_inlining() {
        let mut b = IrBuilder::new();
        b.declare_opaque("black_box", vec![], vec!["a".into()], BODY)
            .unwrap();
        b.define_composite(
            "unused",
            vec![],
            vec!["a".into()],
            vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: vec![Modifier::Pow(Param::Float(0.5))],
                params: vec![],
                targets: vec![GateQubitId::new(0)],
                span: BODY,
            }],
            BODY,
        )
        .unwrap();
        b.entry()
            .barrier(qasmkit_ir::BarrierTargets::All, CALL)
            .unwrap();
        assert!(run(b).unwrap().is_none());
    }

    #[test]
    fn nonunitary_operations_fail_at_source() {
        for measure in [false, true] {
            let mut b = IrBuilder::new();
            let r = b.add_qreg("q", 1, CALL).unwrap();
            let q = b.qubit(r, 0, CALL).unwrap();
            if measure {
                b.entry().measure(q, None, CALL).unwrap();
            } else {
                b.entry().reset(q, CALL).unwrap();
            }
            assert!(matches!(
                run(b),
                Err(SimError::Unsupported { span: CALL, .. })
            ));
        }
    }

    #[test]
    fn formal_power_is_rejected_before_constant_substitution() {
        let mut b = IrBuilder::new();
        let r = b.add_qreg("q", 1, CALL).unwrap();
        let q = b.qubit(r, 0, CALL).unwrap();
        let formal = b
            .expr(ExprNode::GateParam(qasmkit_ir::GateParamId::new(0), BODY))
            .unwrap();
        let gate = b
            .define_composite(
                "wrapper",
                vec!["p".into()],
                vec!["a".into()],
                vec![GateBodyOp::GateCall {
                    target: GateTarget::Standard(StandardGate::X),
                    modifiers: vec![Modifier::Pow(Param::Expr(formal))],
                    params: vec![],
                    targets: vec![GateQubitId::new(0)],
                    span: BODY,
                }],
                BODY,
            )
            .unwrap();
        b.entry()
            .gate(GateTarget::User(gate), vec![Param::Float(2.0)], &[q], CALL)
            .unwrap();
        assert!(matches!(
            run(b),
            Err(SimError::Unsupported { span: BODY, .. })
        ));
    }
}
