use qasmkit_common::{SourceId, Span};
use qasmkit_ir::*;

const DEF: Span = Span::new(SourceId::ROOT, 2, 16);
const CALL: Span = Span::new(SourceId::ROOT, 80, 95);

fn builder() -> IrBuilder {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 2, CALL).unwrap();
    b
}

fn local(target: GateTarget, params: Vec<Param>) -> GateBodyOp {
    GateBodyOp::GateCall {
        target,
        params,
        modifiers: vec![],
        targets: vec![GateQubitId::new(0)],
        span: DEF,
    }
}

fn circuit(
    mut b: IrBuilder,
    target: GateTarget,
    modifiers: Vec<Modifier<QubitOperand>>,
    params: Vec<Param>,
) -> VerifiedIr {
    b.entry()
        .push(Op::GateCall {
            target,
            modifiers,
            params,
            targets: vec![QubitOperand::Static(QubitId::new(1))],
            span: CALL,
        })
        .unwrap();
    b.build_verified(&VerifyOptions::default()).unwrap()
}

fn ops(ir: &VerifiedIr) -> &[Op] {
    &ir.program().entry_block().unwrap().ops
}

fn limit(ir: &VerifiedIr, options: &InlineOptions, expected: InlineLimitKind, ceiling: usize) {
    let before = ir.program().clone();
    let err = inline_gates(ir, options).unwrap_err();
    assert!(
        matches!(err, InlineError::ResourceLimit { kind, limit, span: CALL, .. } if kind == expected && limit == ceiling),
        "{err:?}"
    );
    assert_eq!(ir.program(), &before);
}

#[test]
fn fractional_power_does_not_commute_with_inverse() {
    let half = Modifier::Pow(Param::Float(0.5));
    for chain in [vec![half.clone(), Modifier::Inv], vec![Modifier::Inv, half]] {
        let ir = circuit(
            builder(),
            GateTarget::Standard(StandardGate::X),
            chain.clone(),
            vec![],
        );
        let mut options = InlineOptions::default();
        let out = inline_gates(&ir, &options).unwrap();
        assert_eq!(ops(&out), ops(&ir));
        options.basis = InlineBasis::UniversalUCx;
        assert!(matches!(
            inline_gates(&ir, &options),
            Err(InlineError::UnsupportedModifier { span: CALL, .. })
        ));

        let mut b = builder();
        let id = b
            .define_composite(
                "pair",
                vec![],
                vec!["a".into()],
                vec![
                    local(GateTarget::Standard(StandardGate::H), vec![]),
                    local(GateTarget::Standard(StandardGate::X), vec![]),
                ],
                DEF,
            )
            .unwrap();
        let composite = circuit(b, GateTarget::User(id), chain, vec![]);
        assert!(matches!(
            inline_gates(&composite, &InlineOptions::default()),
            Err(InlineError::UnsupportedModifier {
                span: CALL,
                definition_span: Some(DEF),
                ..
            })
        ));
    }
}

#[test]
fn opaque_policy_applies_after_pruning_and_remapping() {
    for basis in [InlineBasis::UniversalUCx, InlineBasis::Custom(vec![])] {
        let mut options = InlineOptions::default();
        options.basis = basis;
        let mut b = builder();
        b.define_composite("dead", vec![], vec!["a".into()], vec![], DEF)
            .unwrap();
        let id = b
            .declare_opaque("external", vec![], vec!["a".into()], DEF)
            .unwrap();
        let bare = circuit(b, GateTarget::User(id), vec![], vec![]);
        let mut raw = bare.program().clone();
        let Op::GateCall { modifiers, .. } = &mut raw.blocks[0].ops[0] else {
            unreachable!()
        };
        modifiers.push(Modifier::Inv);
        let modified = raw.verify(&VerifyOptions::default()).unwrap();
        assert!(matches!(
            inline_gates(&modified, &options),
            Err(InlineError::UnsupportedModifier {
                span: CALL,
                definition_span: Some(DEF),
                ..
            })
        ));
        let out = inline_gates(&bare, &options).unwrap();
        assert_eq!(out.program().gates.len(), 1);
        assert_eq!(out.program().gates[0].name, "external");
        assert!(
            matches!(ops(&out), [Op::GateCall{target: GateTarget::User(id), modifiers,..}] if id.index()==0 && modifiers.is_empty())
        );
        options.allow_opaque = false;
        assert!(matches!(
            inline_gates(&bare, &options),
            Err(InlineError::UnsupportedBasis {
                span: CALL,
                definition_span: Some(DEF),
                ..
            })
        ));
    }
}

fn tree(depth: usize, empty: bool) -> VerifiedIr {
    let mut b = builder();
    let mut body = if empty {
        vec![]
    } else {
        vec![local(GateTarget::Standard(StandardGate::X), vec![])]
    };
    for i in 0..depth {
        let id = b
            .define_composite(format!("g{i}"), vec![], vec!["a".into()], body, DEF)
            .unwrap();
        let call = local(GateTarget::User(id), vec![]);
        body = vec![call.clone(), call];
    }
    circuit(
        b,
        GateTarget::User(GateId::new(depth as u32 - 1)),
        vec![],
        vec![],
    )
}

#[test]
fn double_call_trees_charge_depth_emission_and_empty_visits() {
    let mut options = InlineOptions::default();
    options.max_inlined_ops = 16;
    options.max_call_depth = 5;
    let small = tree(5, false);
    assert_eq!(ops(&inline_gates(&small, &options).unwrap()).len(), 16);
    options.max_call_depth = 4;
    limit(&small, &options, InlineLimitKind::CallDepth, 4);
    options.max_call_depth = 30;
    limit(&tree(30, false), &options, InlineLimitKind::InlinedOps, 16);
    options.max_inlined_ops = 0;
    options.max_work = 1024;
    assert!(ops(&inline_gates(&tree(5, true), &options).unwrap()).is_empty());
    limit(&tree(30, true), &options, InlineLimitKind::Work, 1024);
}

fn repeated_sum(depth: usize, dynamic: bool) -> VerifiedIr {
    let mut b = builder();
    let mut target = GateTarget::Standard(StandardGate::Rx);
    for i in 0..depth {
        let x = ExprNode::GateParam(GateParamId::new(0), DEF);
        let lhs = b.expr(x.clone()).unwrap();
        let rhs = b.expr(x).unwrap();
        let sum = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Add,
                lhs,
                rhs,
                span: DEF,
            })
            .unwrap();
        let id = b
            .define_composite(
                format!("g{i}"),
                vec!["x".into()],
                vec!["a".into()],
                vec![local(target, vec![Param::Expr(sum)])],
                DEF,
            )
            .unwrap();
        target = GateTarget::User(id);
    }
    let arg = if dynamic {
        let c = b.add_bit_reg("c", 3, CALL).unwrap();
        let bits = b.expr(ExprNode::Var(c, CALL)).unwrap();
        Param::Expr(
            b.expr(ExprNode::MathCall {
                func: MathFunc::Popcount,
                args: vec![bits],
                span: CALL,
            })
            .unwrap(),
        )
    } else {
        Param::Float(0.25)
    };
    circuit(b, target, vec![], vec![arg])
}

#[test]
fn dynamic_substitution_is_bounded_even_for_one_output_gate() {
    let mut options = InlineOptions::default();
    options.max_generated_exprs = 1024;
    options.max_inlined_ops = 1;
    for depth in [1, 4, 30] {
        assert!(matches!(
            inline_gates(&repeated_sum(depth, true), &options),
            Err(InlineError::UnsupportedArgument { span: CALL })
        ));
    }
    options.max_generated_exprs = 8;
    limit(
        &repeated_sum(30, true),
        &options,
        InlineLimitKind::GeneratedExprs,
        8,
    );
    options.max_generated_exprs = 1024;
    let folded = inline_gates(&repeated_sum(30, false), &options).unwrap();
    assert_eq!(ops(&folded)[0].parameters(), &[Param::Float(268435456.0)]);
    assert!(folded.program().exprs.is_empty());
}

#[test]
fn nested_integer_powers_share_the_unroll_ceiling() {
    let mut b = builder();
    let id = b
        .define_composite(
            "wrapped",
            vec![],
            vec!["a".into()],
            vec![local(GateTarget::Standard(StandardGate::X), vec![])],
            DEF,
        )
        .unwrap();
    let ir = circuit(
        b,
        GateTarget::User(id),
        vec![
            Modifier::Pow(Param::Float(3.0)),
            Modifier::Pow(Param::Float(2.0)),
        ],
        vec![],
    );
    let mut options = InlineOptions::default();
    options.max_pow_unroll = 5;
    limit(&ir, &options, InlineLimitKind::PowUnroll, 5);
    options.max_pow_unroll = 6;
    let out = inline_gates(&ir, &options).unwrap();
    assert_eq!(ops(&out).len(), 6);
    assert!(ops(&out).iter().all(|op| matches!(op,Op::GateCall{target:GateTarget::Standard(StandardGate::X),modifiers,..} if modifiers.is_empty())));
}

#[test]
fn unused_arguments_of_empty_gate_consume_work() {
    let mut b = builder();
    let id = b
        .define_composite(
            "empty",
            (0..512).map(|i| format!("p{i}")).collect(),
            vec!["a".into()],
            vec![],
            DEF,
        )
        .unwrap();
    let ir = circuit(
        b,
        GateTarget::User(id),
        vec![],
        vec![Param::Float(1.0); 512],
    );
    let mut options = InlineOptions::default();
    options.max_inlined_ops = 0;
    assert!(ops(&inline_gates(&ir, &options).unwrap()).is_empty());
    options.max_work = 128;
    limit(&ir, &options, InlineLimitKind::Work, 128);
}

#[test]
fn negative_power_reverses_each_copy_and_controls_skip_barriers() {
    let mut b = builder();
    let id = b
        .define_composite(
            "wrapped",
            vec![],
            vec!["a".into()],
            vec![
                local(GateTarget::Standard(StandardGate::T), vec![]),
                GateBodyOp::Barrier {
                    targets: GateBarrierTargets::AllParams,
                    span: DEF,
                },
                GateBodyOp::GateCall {
                    target: GateTarget::Standard(StandardGate::GPhase),
                    modifiers: vec![],
                    params: vec![Param::Float(0.3)],
                    targets: vec![],
                    span: DEF,
                },
            ],
            DEF,
        )
        .unwrap();
    let control = Modifier::Controls(vec![Control {
        qubit: QubitOperand::Static(QubitId::new(0)),
        value: false,
    }]);
    let ir = circuit(
        b,
        GateTarget::User(id),
        vec![control.clone(), Modifier::Pow(Param::Float(-2.0))],
        vec![],
    );
    let out = inline_gates(&ir, &InlineOptions::default()).unwrap();
    let target = QubitOperand::Static(QubitId::new(1));
    let expected = [
        Op::GateCall {
            target: GateTarget::Standard(StandardGate::GPhase),
            modifiers: vec![control.clone(), Modifier::Inv],
            params: vec![Param::Float(0.3)],
            targets: vec![],
            span: CALL,
        },
        Op::Barrier {
            targets: BarrierTargets::Qubits(vec![target]),
            span: CALL,
        },
        Op::GateCall {
            target: GateTarget::Standard(StandardGate::T),
            modifiers: vec![control, Modifier::Inv],
            params: vec![],
            targets: vec![target],
            span: CALL,
        },
    ];
    assert_eq!(ops(&out), [expected.clone(), expected].concat());

    let mut raw = ir.program().clone();
    let Op::GateCall { modifiers, .. } = &mut raw.blocks[0].ops[0] else {
        unreachable!()
    };
    modifiers[1] = Modifier::Pow(Param::Float(0.0));
    let zero = raw.verify(&VerifyOptions::default()).unwrap();
    let mut options = InlineOptions::default();
    options.max_inlined_ops = 0;
    assert!(ops(&inline_gates(&zero, &options).unwrap()).is_empty());
}

#[test]
fn zero_power_cannot_erase_a_fallible_argument() {
    let mut b = builder();
    let reg = b.add_bit_reg("c", 2, CALL).unwrap();
    let bits = b.expr(ExprNode::Var(reg, CALL)).unwrap();
    let rhs = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![bits],
            span: CALL,
        })
        .unwrap();
    let lhs = b.expr(ExprNode::Float(1., CALL)).unwrap();
    let arg = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
            span: CALL,
        })
        .unwrap();
    let ir = circuit(
        b,
        GateTarget::Standard(StandardGate::Rx),
        vec![Modifier::Pow(Param::Float(0.))],
        vec![Param::Expr(arg)],
    );
    let mut options = InlineOptions::default();
    assert_eq!(ops(&inline_gates(&ir, &options).unwrap()).len(), 1);
    options.basis = InlineBasis::UniversalUCx;
    assert!(matches!(
        inline_gates(&ir, &options),
        Err(InlineError::UnsupportedArgument { span: CALL })
    ));
}

#[test]
fn custom_basis_checks_reachable_calls_even_when_definitions_are_retained() {
    let ir = tree(2, false);
    let mut options = InlineOptions::default();
    options.prune_unused_gates = false;
    options.basis = InlineBasis::Custom(vec![StandardGate::U]);
    let out = inline_gates(&ir, &options).unwrap();
    assert_eq!(out.gates(), ir.gates());
    assert_eq!(ops(&out).len(), 2);
    for op in ops(&out) {
        assert!(matches!(op, Op::GateCall {
            target: GateTarget::Standard(StandardGate::U), modifiers, ..
        } if modifiers.is_empty()));
    }
    options.basis = InlineBasis::Custom(vec![StandardGate::Cx]);
    assert!(matches!(
        inline_gates(&ir, &options),
        Err(InlineError::UnsupportedBasis { span: CALL, .. })
    ));
}

#[test]
fn revalidation_failure_survives_diagnostic_truncation() {
    let ir = tree(1, false);
    let mut options = InlineOptions::default();
    options.verify.max_errors = 0;
    options.verify.max_qubits = 1;
    let err = inline_gates(&ir, &options).unwrap_err();
    assert!(matches!(err, InlineError::Verification(_)));
    assert!(!err.to_diagnostics().is_empty());
}

#[test]
fn dead_gate_body_only_counts_against_combined_operation_limit() {
    let mut raw = tree(1, false).program().clone();
    raw.blocks[0].ops.clear();
    let ir = raw.verify(&VerifyOptions::default()).unwrap();
    let mut options = InlineOptions::default();
    options.prune_unused_gates = false;
    options.max_inlined_ops = 0;
    options.verify.max_ops = 1;
    assert_eq!(inline_gates(&ir, &options).unwrap().gates(), ir.gates());
    options.verify.max_ops = 0;
    assert!(matches!(
        inline_gates(&ir, &options),
        Err(InlineError::ResourceLimit {
            kind: InlineLimitKind::InlinedOps,
            span: DEF,
            limit: 0,
            ..
        })
    ));
}

#[test]
fn zero_power_still_checks_other_integer_exponents() {
    let mut options = InlineOptions::default();
    options.basis = InlineBasis::UniversalUCx;
    options.max_pow_unroll = 2;
    for exponent in [3.0, 1e300] {
        for powers in [[0.0, exponent], [exponent, 0.0]] {
            let ir = circuit(
                builder(),
                GateTarget::Standard(StandardGate::X),
                powers.map(|x| Modifier::Pow(Param::Float(x))).to_vec(),
                vec![],
            );
            limit(&ir, &options, InlineLimitKind::PowUnroll, 2);
        }
    }
}
