use qasmkit_common::{SourceId, Span};
use qasmkit_ir::*;

const S: Span = Span::new(SourceId::ROOT, 10, 17);
fn q(n: u32) -> QubitOperand {
    QubitOperand::Static(QubitId::new(n))
}
fn rejected(p: &IrProgram, code: &str) {
    let errors = p.verify(&VerifyOptions::default()).unwrap_err();
    assert!(errors.iter().any(|e| e.code == code), "{code}: {errors:?}");
}

#[test]
fn empty_intervals_and_empty_barriers_have_distinct_representations() {
    let mut b = IrBuilder::new();
    b.add_qreg("a", 0, S).unwrap();
    b.add_qreg("b", 2, S).unwrap();
    b.add_qreg("c", 0, S).unwrap();
    for target in [
        BarrierTargets::All,
        BarrierTargets::Prefix(0),
        BarrierTargets::Qubits(vec![]),
    ] {
        b.entry().barrier(target, S).unwrap();
    }
    let mut p = b.build();
    p.qregs[0].offset = 1;
    let v = p.verify(&VerifyOptions::default()).unwrap();
    assert_eq!(v.block(v.entry()).unwrap().ops.len(), 3);
    assert!(v.qreg(QubitRegId::new(3)).is_none());
    assert!(v.block(BlockId::new(u32::MAX)).is_none());
    assert!(v.gate(GateId::new(0)).is_none());
    assert!(v.expr(ExprId::new(0)).is_none());
    assert!(v.var(VarId::new(0)).is_none());
    p.qregs[0].len = 1;
    rejected(&p, "IR002");
    p.qregs[0].len = u32::MAX;
    rejected(&p, "IR002");
}

#[test]
fn names_and_hardware_bindings() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, Span::DUMMY).unwrap();
    b.add_qreg("q", 1, S).unwrap();
    let mut p = b.build();
    let errors = p.verify(&VerifyOptions::default()).unwrap_err();
    let e = &errors[0];
    assert_eq!(
        (e.code, e.span, e.secondary_span),
        ("IR003", S, Some(Span::DUMMY))
    );
    assert_eq!(e.to_diagnostic().code.as_deref(), Some("IR003"));
    p.qregs[1].name = "r".into();
    p.hardware_qubits = vec![None];
    rejected(&p, "IR004");
    p.hardware_qubits = vec![Some(2), Some(2)];
    rejected(&p, "IR004");
    p.hardware_qubits[0] = None;
    assert_eq!(
        p.verify(&VerifyOptions::default()).unwrap().capabilities(),
        IrCapabilities::HARDWARE_QUBITS
    );
}

#[test]
fn orphaned_and_multiply_owned_nodes_never_verify() {
    let mut p = IrProgram::default();
    p.exprs.push(ExprNode::Bool(true, S));
    rejected(&p, "IR007");
    p.blocks.push(Block::default());
    rejected(&p, "IR006");
    for child in [0, 1] {
        p.blocks[0].ops = vec![Op::If {
            condition: ExprId::new(0),
            then_block: BlockId::new(child),
            else_block: Some(BlockId::new(1)),
            span: S,
        }];
        rejected(&p, "IR006");
    }
}

#[test]
fn every_gate_definition_is_checked_even_if_unreachable() {
    let mut p = IrProgram::default();
    let def = |name: &str, callee: u32| GateDef {
        name: name.into(),
        params: vec![],
        qubits: vec!["a".into()],
        span: S,
        kind: GateDefKind::Composite {
            body: vec![GateBodyOp::GateCall {
                target: GateTarget::User(GateId::new(callee)),
                modifiers: vec![],
                params: vec![],
                targets: vec![GateQubitId::new(0)],
                span: S,
            }],
        },
    };
    p.gates = vec![def("a", 1), def("b", 0)];
    rejected(&p, "IR008");
    p.gates[1].kind = GateDefKind::Opaque;
    let mut options = VerifyOptions::default();
    options.max_gate_depth = 2;
    p.verify(&options).unwrap();
    options.max_gate_depth = 1;
    assert_eq!(p.verify(&options).unwrap_err()[0].code, "IR001");
    p.gates[0].params.push("a".into());
    rejected(&p, "IR016");
    p.gates[0] = def("a", u32::MAX);
    rejected(&p, "IR005");
}

#[test]
fn gate_signatures_overlap_and_finiteness() {
    let mut p = IrProgram {
        num_qubits: 2,
        ..Default::default()
    };
    let call = |params, targets, modifiers| Op::GateCall {
        target: GateTarget::Standard(StandardGate::Rx),
        params,
        targets,
        modifiers,
        span: S,
    };
    let angle = vec![Param::Float(0.0)];
    let control = Modifier::Controls(vec![Control {
        qubit: q(0),
        value: false,
    }]);
    for (op, code) in [
        (call(vec![], vec![q(0)], vec![]), "IR011"),
        (call(angle.clone(), vec![], vec![]), "IR012"),
        (call(angle.clone(), vec![q(0)], vec![control]), "IR010"),
        (
            call(angle.clone(), vec![q(0)], vec![Modifier::Controls(vec![])]),
            "IR018",
        ),
        (
            Op::Barrier {
                targets: BarrierTargets::Qubits(vec![q(0), q(0)]),
                span: S,
            },
            "IR010",
        ),
        (
            call(vec![Param::Float(f64::INFINITY)], vec![q(1)], vec![]),
            "IR017",
        ),
    ] {
        p.blocks[0].ops = vec![op];
        rejected(&p, code);
    }
    let mut opts = VerifyOptions::default();
    opts.allow_non_finite_const = true;
    p.verify(&opts).unwrap();
}

#[test]
fn measurement_checks_width_and_write_access() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, S).unwrap();
    let var = b.add_bit_reg("c", 0, S).unwrap();
    b.entry()
        .measure(QubitId::new(0), Some(ClbitRef { var, index: 0 }), S)
        .unwrap();
    let mut p = b.build();
    rejected(&p, "IR013");
    p.vars[0].ty = ClassicalType::BitReg(1);
    p.vars[0].is_const = true;
    rejected(&p, "IR024");
    p.vars[0].init = Some(ExprId::new(0));
    p.exprs.push(ExprNode::UnsignedInt(0u32.into(), S));
    rejected(&p, "IR020");
    p.vars[0].is_const = false;
    p.verify(&VerifyOptions::default()).unwrap();
}

#[test]
fn recursive_gate_cycle_blames_back_edge_instead_of_innocent_leaf() {
    let s_leaf = Span::new(SourceId::ROOT, 0, 5);
    let s_b = Span::new(SourceId::ROOT, 10, 15);
    let s_c = Span::new(SourceId::ROOT, 20, 25);
    let s_call_leaf = Span::new(SourceId::ROOT, 30, 35);
    let s_call_c = Span::new(SourceId::ROOT, 40, 45);
    let s_back_edge = Span::new(SourceId::ROOT, 50, 55);

    let call = |callee: u32, span: Span| GateBodyOp::GateCall {
        target: GateTarget::User(GateId::new(callee)),
        modifiers: vec![],
        params: vec![],
        targets: vec![GateQubitId::new(0)],
        span,
    };
    // gate[0] (leaf) has no calls; gate[1] -> gate[0], gate[2]; gate[2] -> gate[1].
    let p = IrProgram {
        gates: vec![
            GateDef::composite("leaf", vec![], vec!["a".into()], vec![], s_leaf),
            GateDef::composite(
                "b",
                vec![],
                vec!["a".into()],
                vec![call(0, s_call_leaf), call(2, s_call_c)],
                s_b,
            ),
            GateDef::composite(
                "c",
                vec![],
                vec!["a".into()],
                vec![call(1, s_back_edge)],
                s_c,
            ),
        ],
        ..Default::default()
    };
    let errors = p.validate(&VerifyOptions::default()).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    let err = &errors[0];
    assert_eq!(err.code, "IR008");
    assert_eq!(err.span, s_back_edge);
    assert_eq!(err.secondary_span, Some(s_b));
    let diag = err.to_diagnostic();
    assert!(diag.labels.iter().any(|l| {
        l.span == s_b
            && l.message
                .as_deref()
                .is_some_and(|m| m.contains("recursive call"))
    }));
}

#[test]
fn validate_checks_without_cloning_and_matches_into_verified() {
    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 1, S).unwrap();
    let bit = b.qubit(q, 0, S).unwrap();
    let scalar = b.add_bit("m", S).unwrap();
    b.entry().measure_var(bit, scalar, S).unwrap();
    let p = b.build();

    assert_eq!(p.entry_block().map(|blk| blk.ops.len()), Some(1));
    assert_eq!(p.qreg(q).map(|r| r.name.as_str()), Some("q"));
    assert_eq!(p.var(scalar).map(|v| v.ty), Some(ClassicalType::Bit));

    let caps = p.validate(&VerifyOptions::default()).unwrap();
    assert_eq!(caps, IrCapabilities::MEASURE);
    assert_eq!(caps.profile(), IrProfile::Static);

    let verified = p.clone().into_verified(&VerifyOptions::default()).unwrap();
    assert_eq!(verified.capabilities(), caps);
    assert_eq!(verified.try_clone().unwrap(), verified);
    assert_eq!(p.try_clone().unwrap(), p);
    assert_eq!(
        p.verify(&VerifyOptions::default()).unwrap().program(),
        verified.program()
    );
}

#[test]
fn consecutive_wide_barriers_do_not_leak_qubit_dedup_scratch() {
    let mut p = IrProgram {
        num_qubits: 16,
        ..Default::default()
    };
    let wide = |start: u32| Op::Barrier {
        targets: BarrierTargets::Qubits((start..start + 8).map(q).collect()),
        span: S,
    };
    // Two identical >4-qubit barriers in a row must both pass (scratch cleared between ops).
    p.blocks[0].ops = vec![wide(0), wide(0), wide(8)];
    p.validate(&VerifyOptions::default()).unwrap();

    // A duplicate within a wide barrier (at index 7 colliding with index 0) must still fail IR010.
    p.blocks[0].ops.push(Op::Barrier {
        targets: BarrierTargets::Qubits(vec![q(0), q(1), q(2), q(3), q(4), q(5), q(6), q(0)]),
        span: S,
    });
    rejected(&p, "IR010");
}
