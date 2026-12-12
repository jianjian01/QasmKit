use qasmkit_common::NoopIncludeResolver;
use qasmkit_ir::{
    self as ir, BarrierTargets, ExprNode, GateBarrierTargets, GateBodyOp, GateDefKind, Op,
};
use qasmkit_qasm2 as q;
use qasmkit_qasm2::{ToIrError, ToIrOptions, UGateConvention, to_ir};

fn lower(src: &str, options: &ToIrOptions) -> Result<ir::VerifiedIr, ToIrError> {
    let input = q::analyze("test.qasm", src);
    let Some(verified) = input.verified() else {
        panic!("invalid test input: {:?}", input.diagnostics());
    };
    to_ir(verified, options)
}

fn limited(src: &str, options: &ToIrOptions) {
    let err = lower(src, options).unwrap_err();
    assert!(matches!(err, ToIrError::ResourceLimit { .. }), "{err:?}");
}

fn entry(program: &ir::VerifiedIr) -> &[Op] {
    &program.block(program.entry()).unwrap().ops
}

fn qubit(i: u32) -> ir::QubitOperand {
    ir::QubitOperand::Static(ir::QubitId::new(i))
}

#[test]
fn implicit_barriers_count_declared_qubits_without_materialization() {
    let mut opts = ToIrOptions::default();
    opts.max_barrier_qubits = 0;
    opts.max_work = 100;
    let p = lower(
        "barrier; qreg a[3]; qreg z[0]; barrier z; barrier; qreg b[999997]; barrier;",
        &opts,
    )
    .unwrap();
    let targets: Vec<_> = entry(&p)
        .iter()
        .map(|op| {
            let Op::Barrier { targets, .. } = op else {
                panic!("{op:?}")
            };
            targets.clone()
        })
        .collect();
    assert_eq!(
        targets,
        [
            BarrierTargets::Prefix(0),
            BarrierTargets::Qubits(vec![]),
            BarrierTargets::Prefix(3),
            BarrierTargets::All
        ]
    );
    assert_eq!(p.num_qubits(), 1_000_000);
    assert_eq!(
        p.qregs()
            .iter()
            .map(|r| (r.offset, r.len))
            .collect::<Vec<_>>(),
        [(0, 3), (3, 0), (3, 999997)]
    );
}

#[test]
fn explicit_barriers_preserve_order_and_share_one_budget_with_gate_bodies() {
    let src =
        "gate g a,b { barrier; barrier b,a,b; } qreg q[3]; barrier q[2],q,q[0]; barrier q[1];";
    let mut opts = ToIrOptions::default();
    opts.max_barrier_qubits = 6;
    let p = lower(src, &opts).unwrap();
    let GateDefKind::Composite { body } = &p.gates()[0].kind else {
        panic!()
    };
    assert!(matches!(&body[..], [
        GateBodyOp::Barrier{targets: GateBarrierTargets::AllParams,..},
        GateBodyOp::Barrier{targets: GateBarrierTargets::Qubits(ids),..}
    ] if ids == &[ir::GateQubitId::new(1),ir::GateQubitId::new(0)]));
    assert!(matches!(entry(&p), [
        Op::Barrier{targets:BarrierTargets::Qubits(first),..},
        Op::Barrier{targets:BarrierTargets::Qubits(second),..}
    ] if first == &[qubit(2),qubit(0),qubit(1)] && second == &[qubit(1)]));
    opts.max_barrier_qubits = 5;
    limited(src, &opts);

    opts.max_barrier_qubits = 1;
    opts.max_work = 32;
    lower("qreg q[1]; barrier q;", &opts).unwrap();
    limited(&format!("qreg q[1]; barrier {}q;", "q,".repeat(64)), &opts);
    limited("qreg q[1000000]; barrier q;", &opts);

    // Consecutive wide (>8 qubit) explicit barriers reuse the dedup scratch without leaking state.
    let wide_src = "qreg q[12]; barrier q, q[0], q[11]; barrier q[11], q, q[5];";
    let wide_p = lower(wide_src, &ToIrOptions::default()).unwrap();
    let expected_first: Vec<_> = (0..12).map(qubit).collect();
    let mut expected_second = vec![qubit(11)];
    expected_second.extend((0..11).map(qubit));
    assert!(matches!(entry(&wide_p), [
        Op::Barrier { targets: BarrierTargets::Qubits(a), .. },
        Op::Barrier { targets: BarrierTargets::Qubits(b), .. },
    ] if a == &expected_first && b == &expected_second));
}

#[test]
fn measurement_broadcast_tests_the_register_once_before_any_writeback() {
    for k in ["0", "340282366920938463463374607431768211456"] {
        let src =
            format!("qreg a[1]; qreg q[3]; creg z[0]; creg c[3]; if (c == {k}) measure q -> c;");
        let mut opts = ToIrOptions::default();
        opts.max_expanded_ops = 4;
        let p = lower(&src, &opts).unwrap();
        assert_eq!(p.vars()[0].ty, ir::ClassicalType::BitReg(0));
        assert_eq!(p.vars()[1].ty, ir::ClassicalType::BitReg(3));
        let [
            Op::If {
                condition,
                then_block,
                else_block: None,
                ..
            },
        ] = entry(&p)
        else {
            panic!()
        };
        let ExprNode::Binary {
            op: ir::BinaryOp::Eq,
            lhs,
            rhs,
            ..
        } = &p.exprs()[condition.index()]
        else {
            panic!()
        };
        let c = ir::VarId::new(1);
        assert!(matches!(&p.exprs()[lhs.index()],ExprNode::Var(id,_) if *id == c));
        assert!(matches!(&p.exprs()[rhs.index()],ExprNode::UnsignedInt(v,_) if v.as_str() == k));
        let ops = &p.block(*then_block).unwrap().ops;
        assert_eq!(ops.len(), 3);
        for (i, op) in (0u32..).zip(ops) {
            assert!(
                matches!(op,Op::Measure{qubit:q,target:Some(ir::AssignTarget::Clbit(bit)),..}
                if *q == qubit(i+1) && bit.var == c && bit.index == i)
            );
        }
        opts.max_expanded_ops = 3;
        limited(&src, &opts);
    }
}

#[test]
fn register_width_and_offset_arithmetic_are_checked() {
    let mut opts = ToIrOptions::default();
    opts.verify.max_qubits = 4;
    limited("qreg a[3]; qreg b[2];", &opts);
    opts.verify.max_qubits = u32::MAX;
    assert!(matches!(
        lower("qreg a[4294967295]; qreg b[1];", &opts),
        Err(ToIrError::RepresentationOverflow { .. })
    ));
    #[cfg(target_pointer_width = "64")]
    for src in ["qreg a[4294967296];", "creg c[4294967296];"] {
        assert!(matches!(
            lower(src, &opts),
            Err(ToIrError::RepresentationOverflow { .. })
        ));
    }
    let p = lower("creg c[4294967295];", &opts).unwrap();
    assert_eq!(p.vars()[0].ty, ir::ClassicalType::BitReg(u32::MAX));
}

#[test]
fn nonfinite_constants_report_original_argument_across_gate_kinds() {
    let sem = q::SemanticOptions::relaxed()
        .with_non_finite_expr(qasmkit_common::DiagnosticPolicy::Warn)
        .with_custom_gates(vec![q::CustomGateSig::new("injected", 1, 1)]);
    let analyze_options = q::AnalyzeOptions::relaxed().with_semantic(sem);
    for call in [
        "U(0,sqrt(-1),0)",
        "injected(sqrt(-1))",
        "blackbox(sqrt(-1))",
        "g(sqrt(-1))",
    ] {
        let src =
            format!("opaque blackbox(t) a; gate g(t) a {{ U(t,0,0) a; }} qreg q[1]; {call} q;");
        let input =
            q::analyze_with_options("test.qasm", &src, &NoopIncludeResolver, &analyze_options);
        let verified = input.verified().unwrap();
        let mut opts = ToIrOptions::default();
        let ToIrError::NonFiniteConstant { span } = to_ir(verified, &opts).unwrap_err() else {
            panic!()
        };
        assert_eq!(input.sources().slice(span), Some("sqrt(-1)"));
        opts.verify.allow_non_finite_const = true;
        let p = to_ir(verified, &opts).unwrap();
        for name in ["injected", "blackbox"] {
            let gate = p.gates().iter().find(|g| g.name == name).unwrap();
            assert_eq!(gate.kind, GateDefKind::Opaque);
            assert_eq!((gate.params.len(), gate.qubits.len()), (1, 1));
        }
    }
}

#[test]
fn operation_budget_counts_each_phase_and_body_instruction() {
    let src = "gate g a { U(0,0,0) a; } qreg q[2]; U(0,0,0) q;";
    let mut opts = ToIrOptions::default();
    opts.max_expanded_ops = 3;
    lower(src, &opts).unwrap();
    opts.u_convention = UGateConvention::SpecSu2;
    // One U and two independent symbolic half phases in the gate body,
    // plus two lanes of U and one combined constant correction each.
    opts.max_expanded_ops = 6;
    limited(src, &opts);
    opts.max_expanded_ops = 7;
    let p = lower(src, &opts).unwrap();
    assert_eq!(entry(&p).len(), 4);
    limited("qreg q[1000000]; reset q;", &opts);
}

#[test]
fn final_validation_failure_is_preserved_even_when_reports_are_suppressed() {
    let src = "qreg q[1]; creg c[1]; if(c==0) reset q;";
    let mut opts = ToIrOptions::default();
    opts.verify.max_block_depth = 0;
    assert!(
        matches!(lower(src,&opts),Err(ToIrError::Verification(errors)) if errors.len()==1 && errors[0].code=="IR001")
    );
    opts.verify.max_errors = 0;
    assert_eq!(lower(src, &opts), Err(ToIrError::Verification(vec![])));
}

#[test]
fn indexed_operands_stay_fixed_across_register_lanes() {
    let p = lower(
        "qreg a[2]; qreg b[3]; CX a[1],b; reset b;",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(entry(&p).len(), 6);
    for i in 0..3 {
        let bit = qubit(i as u32 + 2);
        assert!(
            matches!(&entry(&p)[i],Op::GateCall{target:ir::GateTarget::Standard(ir::StandardGate::Cx),targets,..} if targets==&[qubit(1),bit])
        );
        assert!(matches!(entry(&p)[i+3],Op::Reset{qubit,..} if qubit==bit));
    }
}

#[test]
fn symbolic_arithmetic_is_rebuilt_for_each_phase_use() {
    let src = "gate g(t) a { U(sqrt(1/2),sin(t)^2,-cos(t)) a; } qreg q[1]; g(pi) q;";
    let mut opts = ToIrOptions::default();
    opts.u_convention = UGateConvention::SpecSu2;
    let p = lower(src, &opts).unwrap();
    let count = |f| {
        p.exprs()
            .iter()
            .filter(|e| matches!(e,ExprNode::MathCall{func,..} if *func==f))
            .count()
    };
    assert_eq!(count(ir::MathFunc::Sqrt), 1);
    assert_eq!(count(ir::MathFunc::Sin), 2);
    assert_eq!(count(ir::MathFunc::Cos), 2);
    let GateDefKind::Composite { body } = &p.gates()[0].kind else {
        panic!()
    };
    assert!(matches!(
        body[1],
        GateBodyOp::GateCall {
            target: ir::GateTarget::Standard(ir::StandardGate::GPhase),
            ..
        }
    ));
    opts.verify.max_expr_nodes = p.exprs().len() - 1;
    limited(src, &opts);
}

#[test]
fn verify_budgets_fail_upfront_as_structured_resource_limits_even_when_max_errors_is_zero() {
    use qasmkit_qasm2::ConversionLimitKind;

    let src = "qreg q[5]; U(0,0,0) q;";
    for (label, mutate, expected_kind) in [
        (
            "max_ops",
            (|o: &mut ToIrOptions| o.verify.max_ops = 1) as fn(&mut ToIrOptions),
            ConversionLimitKind::Ops,
        ),
        (
            "max_operands",
            (|o: &mut ToIrOptions| o.verify.max_operands = 1) as fn(&mut ToIrOptions),
            ConversionLimitKind::Operands,
        ),
        (
            "max_blocks",
            (|o: &mut ToIrOptions| o.verify.max_blocks = 0) as fn(&mut ToIrOptions),
            ConversionLimitKind::Blocks,
        ),
        (
            "max_table_entries",
            (|o: &mut ToIrOptions| o.verify.max_table_entries = 0) as fn(&mut ToIrOptions),
            ConversionLimitKind::TableEntries,
        ),
    ] {
        let mut opts = ToIrOptions::default();
        opts.verify.max_errors = 0;
        mutate(&mut opts);
        let err = lower(src, &opts).unwrap_err();
        assert!(
            matches!(err, ToIrError::ResourceLimit { kind, .. } if kind == expected_kind),
            "{label}: got {err:?}"
        );
        let diags = err.to_diagnostics();
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].code.as_deref(), Some("LQ2001"));
    }
}

#[test]
fn lower_error_to_diagnostics_and_display_cover_error_categories() {
    let mut overflow_opts = ToIrOptions::default();
    overflow_opts.verify.max_qubits = u32::MAX;
    let overflow = lower("qreg a[4294967295]; qreg b[1];", &overflow_opts).unwrap_err();
    assert!(matches!(overflow, ToIrError::RepresentationOverflow { .. }));
    assert!(overflow.to_string().contains("representation"));
    assert_eq!(overflow.to_diagnostics()[0].code.as_deref(), Some("LQ2004"));

    let sem =
        q::SemanticOptions::relaxed().with_non_finite_expr(qasmkit_common::DiagnosticPolicy::Warn);
    let analyzed = q::analyze_with_options(
        "nf.qasm",
        "qreg q[1]; U(1.0 / 0.0, 0, 0) q;",
        &NoopIncludeResolver,
        &q::AnalyzeOptions::relaxed().with_semantic(sem),
    );
    let nf = to_ir(analyzed.verified().unwrap(), &ToIrOptions::default()).unwrap_err();
    assert!(matches!(nf, ToIrError::NonFiniteConstant { .. }));
    assert_eq!(nf.to_diagnostics()[0].code.as_deref(), Some("LQ2002"));

    let mut depth_opts = ToIrOptions::default();
    depth_opts.verify.max_block_depth = 0;
    let ver = lower("qreg q[1]; creg c[1]; if (c == 0) reset q;", &depth_opts).unwrap_err();
    assert!(matches!(ver, ToIrError::Verification(_)));
    let ver_diags = ver.to_diagnostics();
    assert_eq!(ver_diags.len(), 1);
    assert_eq!(ver_diags[0].code.as_deref(), Some("IR001"));
}
