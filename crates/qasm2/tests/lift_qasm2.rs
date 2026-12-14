//! Integration tests for `qasmkit_qasm2::from_ir`:
//! naming, bare qubits, broadcast refolding, barriers, phase cancellation/loss,
//! topological sorting, feature rejection, budgets, diagnostics, and stack safety.

use qasmkit_common::{NoopIncludeResolver, Severity, SourceId, Span, UnsignedInt};
use qasmkit_ir::{
    self as ir, AssignTarget, BarrierTargets, BinaryOp, ClassicalVar, ClbitRef, Control, ExprId,
    ExprNode, GateBarrierTargets, GateBodyOp, GateId, GateParamId, GateQubitId, GateTarget,
    IrBuilder, IrProgram, MathFunc, Modifier, Op, Param, QubitId, QubitOperand, StandardGate,
    UnaryOp, VerifyOptions,
};
use qasmkit_qasm2 as q;
use qasmkit_qasm2::{
    ConversionLimitKind, FromIrError, FromIrOptions, StdlibRecognition, ToIrOptions,
    UGateConvention, from_ir, to_ir,
};

const S: Span = Span::new(SourceId::ROOT, 4, 12);

fn qbit(i: u32) -> QubitOperand {
    QubitOperand::Static(QubitId::new(i))
}

fn round_trip_strict(
    src: &str,
    convention: UGateConvention,
    recognition: StdlibRecognition,
) -> (String, ir::VerifiedIr, ir::VerifiedIr) {
    let analyzed = q::analyze_with_options(
        "in.qasm",
        src,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    )
    .into_verified()
    .expect("valid input QASM 2");
    let mut lower_opts = ToIrOptions::default();
    lower_opts.u_convention = convention;
    lower_opts.recognize_stdlib = recognition;
    let ir1 = to_ir(&analyzed, &lower_opts).expect("lower 1");

    let mut lift_opts = FromIrOptions::default();
    lift_opts.u_convention = convention;
    let lifted = from_ir(&ir1, &lift_opts).expect("lift");
    assert!(!lifted.has_phase_loss());
    assert!(lifted.phase_loss_diagnostics().is_empty());

    let emitted = q::emit(&lifted.into_program()).expect("strict emit");
    let re_analyzed = q::analyze_with_options(
        "out.qasm",
        &emitted,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    )
    .into_verified()
    .unwrap_or_else(|diags| panic!("re-analyze failed on:\n{emitted}\ndiags={diags:?}"));
    let mut lower2_opts = ToIrOptions::default();
    lower2_opts.u_convention = convention;
    let ir2 = to_ir(&re_analyzed, &lower2_opts).expect("lower 2");
    (emitted, ir1, ir2)
}

#[test]
fn conditional_measurement_broadcast_refolds_losslessly_and_rejects_unfoldable() {
    // 1. Whole-register conditional measurement `if (c == 0) measure q -> c;` refolds cleanly.
    let src = r#"
OPENQASM 2.0;
qreg q[3];
creg c[3];
if (c == 0) measure q -> c;
"#;
    let (emitted, ir1, ir2) =
        round_trip_strict(src, UGateConvention::Qiskit, StdlibRecognition::None);
    assert!(
        emitted.contains("if (c == 0) measure q -> c;"),
        "expected folded register measurement, got:\n{emitted}"
    );
    assert_eq!(ir1.block(ir1.entry()).unwrap().ops.len(), 1);
    assert_eq!(ir2.block(ir2.entry()).unwrap().ops.len(), 1);
    let Op::If { then_block: b2, .. } = ir2.block(ir2.entry()).unwrap().ops[0] else {
        panic!("expected If");
    };
    assert_eq!(ir2.block(b2).unwrap().ops.len(), 3);

    // 2. Permuted whole-register measurement (`q[1]->c[1], q[0]->c[0]`) still refolds cleanly.
    let mut b = IrBuilder::new();
    let qreg = b.add_qreg("q", 2, S).unwrap();
    let q0 = b.qubit(qreg, 0, S).unwrap();
    let q1 = b.qubit(qreg, 1, S).unwrap();
    let creg = b.add_bit_reg("c", 2, S).unwrap();
    let then_blk = b.add_block(S).unwrap();
    b.block(then_blk, S)
        .unwrap()
        .measure(q1, Some(ClbitRef::new(creg, 1)), S)
        .unwrap()
        .measure(q0, Some(ClbitRef::new(creg, 0)), S)
        .unwrap();
    let lhs = b.expr(ExprNode::Var(creg, S)).unwrap();
    let rhs = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry().if_else(cond, then_blk, None, S).unwrap();
    let verified = b.build_verified(&VerifyOptions::default()).unwrap();
    let lifted = from_ir(&verified, &FromIrOptions::default()).unwrap();
    let emitted = q::emit(&lifted.program).unwrap();
    assert!(emitted.contains("if (c == 0) measure q -> c;"), "{emitted}");

    // 3. Multi-op `if` where no op before the last writes the tested register splits cleanly.
    let mut b = IrBuilder::new();
    let qreg = b.add_qreg("q", 2, S).unwrap();
    let q0 = b.qubit(qreg, 0, S).unwrap();
    let q1 = b.qubit(qreg, 1, S).unwrap();
    let creg = b.add_bit_reg("c", 2, S).unwrap();
    let then_blk = b.add_block(S).unwrap();
    b.block(then_blk, S)
        .unwrap()
        .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], S)
        .unwrap()
        .measure(q1, Some(ClbitRef::new(creg, 1)), S)
        .unwrap();
    let lhs = b.expr(ExprNode::Var(creg, S)).unwrap();
    let rhs = b.expr(ExprNode::UnsignedInt(1u32.into(), S)).unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry().if_else(cond, then_blk, None, S).unwrap();
    let verified = b.build_verified(&VerifyOptions::default()).unwrap();
    let emitted = q::emit(
        &from_ir(&verified, &FromIrOptions::default())
            .unwrap()
            .program,
    )
    .unwrap();
    assert!(emitted.contains("if (c == 1) h q[0];"), "{emitted}");
    assert!(
        emitted.contains("if (c == 1) measure q[1] -> c[1];"),
        "{emitted}"
    );

    // 4. Unfoldable early-writing multi-op `if` cases must reject with UnsupportedMultiOpIf.
    let build_bad_if = |ops: Vec<Op>| {
        let mut p = IrProgram {
            num_qubits: 3,
            qregs: vec![ir::QubitReg::new("q", 0, 3, S)],
            vars: vec![ClassicalVar::bit_reg("c", 3, S)],
            blocks: vec![ir::Block::default(), ir::Block { ops }],
            entry: ir::BlockId::new(0),
            exprs: vec![
                ExprNode::Var(ir::VarId::new(0), S),
                ExprNode::UnsignedInt(0u32.into(), S),
                ExprNode::Binary {
                    op: BinaryOp::Eq,
                    lhs: ExprId::new(0),
                    rhs: ExprId::new(1),
                    span: S,
                },
            ],
            ..Default::default()
        };
        p.blocks[0].ops.push(Op::If {
            condition: ExprId::new(2),
            then_block: ir::BlockId::new(1),
            else_block: None,
            span: S,
        });
        p.into_verified(&VerifyOptions::default()).unwrap()
    };

    let meas = |qi: u32, ci: u32| Op::Measure {
        qubit: qbit(qi),
        target: Some(AssignTarget::Clbit(ClbitRef::new(ir::VarId::new(0), ci))),
        span: S,
    };
    let bad_cases = [
        // Writes c[0] then applies a gate to q[1]
        vec![
            meas(0, 0),
            Op::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: vec![],
                params: vec![],
                targets: vec![qbit(1)],
                span: S,
            },
        ],
        // Partial register measurement (2 of 3 bits)
        vec![meas(0, 0), meas(1, 1)],
        // Swapped bit indices (q[0]->c[1], q[1]->c[0], q[2]->c[2])
        vec![meas(0, 1), meas(1, 0), meas(2, 2)],
    ];
    for ops in bad_cases {
        let v = build_bad_if(ops);
        let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
        assert_eq!(err, FromIrError::UnsupportedMultiOpIf { span: S });
        assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2106"));
    }
}

#[test]
fn wide_unsigned_condition_and_zero_length_if_round_trip() {
    let huge = "340282366920938463463374607431768211456";
    let src = format!("OPENQASM 2.0;\nqreg q[1];\ncreg c[2];\nif (c == {huge}) reset q[0];\n");
    let (emitted, _, _) = round_trip_strict(&src, UGateConvention::Qiskit, StdlibRecognition::None);
    assert!(
        emitted.contains(&format!("if (c == {huge}) reset q[0];")),
        "{emitted}"
    );

    // Zero-length broadcast inside `if` produces an empty `then_block` that lifts as a no-op.
    let relaxed = q::analyze("z.qasm", "qreg z[0]; creg c[1]; if (c == 0) reset z;")
        .into_verified()
        .unwrap();
    let ir = to_ir(&relaxed, &ToIrOptions::default()).unwrap();
    let lifted = from_ir(&ir, &FromIrOptions::default()).unwrap();
    assert!(
        lifted
            .program
            .statements
            .iter()
            .all(|s| !matches!(s, q::Stmt::If { .. }))
    );
}

#[test]
fn zero_width_qregs_survive_round_trip_in_declaration_order() {
    let src = "OPENQASM 2.0;\nqreg z0[0];\nqreg z1[0];\nqreg q[1];\nqreg z2[0];\ncreg c[1];\nmeasure q[0] -> c[0];\n";
    let analyzed = q::analyze("in.qasm", src).into_verified().unwrap();
    let ir1 = to_ir(&analyzed, &ToIrOptions::default()).unwrap();
    let lifted = from_ir(&ir1, &FromIrOptions::default()).unwrap();
    let emitted = q::emit(&lifted.into_program()).unwrap();
    let re_analyzed = q::analyze("out.qasm", &emitted).into_verified().unwrap();
    let ir2 = to_ir(&re_analyzed, &ToIrOptions::default()).unwrap();
    let positions: Vec<_> = ["qreg z0[0];", "qreg z1[0];", "qreg q[1];", "qreg z2[0];"]
        .iter()
        .map(|decl| {
            emitted
                .find(decl)
                .expect("zero-width declaration was dropped")
        })
        .collect();
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{emitted}");
    assert_eq!(ir1.qregs().len(), 4);
    assert_eq!(ir2.qregs().len(), 4);
    assert_eq!(
        ir2.qregs()
            .iter()
            .map(|r| (r.name.as_str(), r.offset, r.len))
            .collect::<Vec<_>>(),
        [("z0", 0, 0), ("z1", 0, 0), ("q", 0, 1), ("z2", 1, 0)]
    );
}

#[test]
fn a_program_with_only_a_zero_width_qreg_is_emitted() {
    let analyzed = q::analyze("in.qasm", "OPENQASM 2.0;\nqreg z[0];\n")
        .into_verified()
        .unwrap();
    let ir1 = to_ir(&analyzed, &ToIrOptions::default()).unwrap();
    let lifted = from_ir(&ir1, &FromIrOptions::default()).unwrap();
    let emitted = q::emit(&lifted.into_program()).unwrap();
    let re_analyzed = q::analyze("out.qasm", &emitted).into_verified().unwrap();
    let ir2 = to_ir(&re_analyzed, &ToIrOptions::default()).unwrap();
    assert!(emitted.contains("qreg z[0];"), "{emitted}");
    assert_eq!(ir1.num_qubits(), 0);
    assert_eq!(ir1.qregs().len(), 1);
    assert_eq!(ir2.qregs().len(), 1);
    assert_eq!(ir2.qregs()[0].len, 0);
}

#[test]
fn out_of_order_gate_defs_are_topologically_sorted_for_declare_before_use() {
    let mut b = IrBuilder::new();
    let qreg = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(qreg, 0, S).unwrap();
    // GateId(0) (`outer`) calls GateId(1) (`inner`): valid in IR, must emit `inner` before `outer`.
    let outer = b
        .define_composite(
            "outer",
            vec![],
            vec!["a".into()],
            vec![GateBodyOp::GateCall {
                target: GateTarget::User(GateId::new(1)),
                modifiers: vec![],
                params: vec![],
                targets: vec![GateQubitId::new(0)],
                span: S,
            }],
            S,
        )
        .unwrap();
    b.define_composite(
        "inner",
        vec![],
        vec!["a".into()],
        vec![GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::H),
            modifiers: vec![],
            params: vec![],
            targets: vec![GateQubitId::new(0)],
            span: S,
        }],
        S,
    )
    .unwrap();
    b.entry()
        .gate(GateTarget::User(outer), vec![], &[q0], S)
        .unwrap();

    let verified = b.build_verified(&VerifyOptions::default()).unwrap();
    let lifted = from_ir(&verified, &FromIrOptions::default()).unwrap();
    let emitted = q::emit(&lifted.program).unwrap();
    let pos_h = emitted.find("gate h ").unwrap();
    let pos_inner = emitted.find("gate inner ").unwrap();
    let pos_outer = emitted.find("gate outer ").unwrap();
    assert!(pos_h < pos_inner && pos_inner < pos_outer, "{emitted}");
    let re = q::analyze_with_options(
        "re.qasm",
        &emitted,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    );
    assert!(re.verified().is_some(), "{:?}", re.diagnostics());
}

#[test]
fn barriers_fold_whole_registers_expand_tails_and_reject_uncovered_qubits() {
    // 1. Aligned million-qubit Prefix(1_000_000) folds in O(1) even with max_barrier_qubits = 0.
    let mut b = IrBuilder::new();
    b.add_qreg("big", 1_000_000, S).unwrap();
    b.add_qreg("tail", 2, S).unwrap();
    b.entry()
        .barrier(BarrierTargets::Prefix(0), S)
        .unwrap()
        .barrier(BarrierTargets::Qubits(vec![]), S)
        .unwrap()
        .barrier(BarrierTargets::Prefix(1_000_000), S)
        .unwrap()
        .barrier(BarrierTargets::All, S)
        .unwrap();
    let mut vopts = VerifyOptions::default();
    vopts.max_qubits = 1_000_002;
    let verified = b.build_verified(&vopts).unwrap();
    let mut lopts = FromIrOptions::default();
    lopts.max_barrier_qubits = 0;
    let emitted = q::emit(&from_ir(&verified, &lopts).unwrap().program).unwrap();
    assert!(emitted.contains("barrier big;"), "{emitted}");
    assert!(emitted.contains("barrier big, tail;"), "{emitted}");

    // 2. Unaligned Prefix(5) across q[3], r[4] emits `barrier q, r[0], r[1];` and charges barrier budget.
    let mut b = IrBuilder::new();
    b.add_qreg("q", 3, S).unwrap();
    b.add_qreg("r", 4, S).unwrap();
    b.entry().barrier(BarrierTargets::Prefix(5), S).unwrap();
    let verified = b.build_verified(&VerifyOptions::default()).unwrap();
    let mut lopts = FromIrOptions::default();
    lopts.max_barrier_qubits = 2;
    let emitted = q::emit(&from_ir(&verified, &lopts).unwrap().program).unwrap();
    assert!(emitted.contains("barrier q, r[0], r[1];"), "{emitted}");
    lopts.max_barrier_qubits = 1;
    let err = from_ir(&verified, &lopts).unwrap_err();
    assert!(matches!(
        err,
        FromIrError::ResourceLimit {
            kind: ConversionLimitKind::BarrierQubits,
            limit: 1,
            ..
        }
    ));

    // 3. BarrierTargets::All with uncovered bare qubit rejects with UncoveredQubit.
    let p = IrProgram {
        num_qubits: 3,
        qregs: vec![ir::QubitReg::new("q", 0, 2, S)],
        blocks: vec![ir::Block {
            ops: vec![Op::Barrier {
                targets: BarrierTargets::All,
                span: S,
            }],
        }],
        ..Default::default()
    };
    let verified = p.into_verified(&VerifyOptions::default()).unwrap();
    let err = from_ir(&verified, &FromIrOptions::default()).unwrap_err();
    assert_eq!(
        err,
        FromIrError::UncoveredQubit {
            qubit: QubitId::new(2),
            span: S
        }
    );
}

#[test]
fn namespace_identifier_and_bare_qubit_errors_report_exact_spans() {
    // Invalid identifier (uppercase)
    let mut b = IrBuilder::new();
    b.add_qreg("BadReg", 1, S).unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
    assert!(
        matches!(err, FromIrError::InvalidIdentifier { ref name, span } if name == "BadReg" && span == S)
    );
    assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2104"));

    // Invalid identifier (keyword)
    let mut b = IrBuilder::new();
    b.add_bit_reg("gate", 1, S).unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    assert!(matches!(
        from_ir(&v, &FromIrOptions::default()),
        Err(FromIrError::InvalidIdentifier { ref name, .. }) if name == "gate"
    ));

    // Invalid gate formal name
    let mut b = IrBuilder::new();
    b.declare_opaque("mygate", vec!["Theta".into()], vec!["a".into()], S)
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    assert!(matches!(
        from_ir(&v, &FromIrOptions::default()),
        Err(FromIrError::InvalidIdentifier { ref name, .. }) if name == "Theta"
    ));

    // Global namespace collision: qreg vs creg
    let s1 = Span::new(SourceId::ROOT, 1, 2);
    let s2 = Span::new(SourceId::ROOT, 10, 12);
    let mut b = IrBuilder::new();
    b.add_qreg("dup", 1, s1).unwrap();
    b.add_bit_reg("dup", 1, s2).unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
    assert_eq!(
        err,
        FromIrError::NameConflict {
            name: "dup".into(),
            span: s2,
            previous: Some(s1),
        }
    );
    let diags = err.to_diagnostics();
    assert_eq!(diags[0].code.as_deref(), Some("LQ2105"));
    assert_eq!(diags[0].labels.len(), 2);

    // Collision with standard gate name (`qreg h[1]` + `StandardGate::H`):
    // - without synthesis (`false`), external qelib1 name cannot be renamed -> NameConflict;
    // - with synthesis (`true`), lifter assigns a deterministic conflict-free alias.
    {
        let mut b = IrBuilder::new();
        let r = b.add_qreg("h", 1, s1).unwrap();
        let q0 = b.qubit(r, 0, s1).unwrap();
        b.entry()
            .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s2)
            .unwrap();
        let v = b.build_verified(&VerifyOptions::default()).unwrap();

        let mut no_synth = FromIrOptions::default();
        no_synth.synthesize_standard_gate_defs = false;
        let err = from_ir(&v, &no_synth).unwrap_err();
        assert_eq!(
            err,
            FromIrError::NameConflict {
                name: "h".into(),
                span: s2,
                previous: Some(s1),
            }
        );

        let lifted = from_ir(&v, &FromIrOptions::default()).unwrap();
        let text = qasmkit_qasm2::emit(&lifted.into_program()).unwrap();
        assert!(text.contains("gate qasmkit_h "));
        assert!(text.contains("qreg h[1];"));
        assert!(text.contains("qasmkit_h h[0];"));
        let reanalyzed = qasmkit_qasm2::analyze("renamed.qasm", &text);
        assert!(reanalyzed.into_verified().is_ok());
    }

    // Bare uncovered qubit
    let p = IrProgram {
        num_qubits: 1,
        blocks: vec![ir::Block {
            ops: vec![Op::Reset {
                qubit: qbit(0),
                span: S,
            }],
        }],
        ..Default::default()
    };
    let v = p.into_verified(&VerifyOptions::default()).unwrap();
    let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
    assert_eq!(
        err,
        FromIrError::UncoveredQubit {
            qubit: QubitId::new(0),
            span: S
        }
    );
    assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2103"));
}

#[test]
fn global_phase_cancellation_scope_isolation_and_lossy_reporting() {
    let s1 = Span::new(SourceId::ROOT, 1, 5);
    let s2 = Span::new(SourceId::ROOT, 10, 15);

    // 1. Same-scope cancelling GPhase (+0.5 and -0.5) lifts losslessly.
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Float(0.5)],
            &[],
            s1,
        )
        .unwrap()
        .gate(GateTarget::Standard(StandardGate::X), vec![], &[q0], S)
        .unwrap()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Float(-0.5)],
            &[],
            s2,
        )
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let out = from_ir(&v, &FromIrOptions::default()).unwrap();
    assert!(!out.has_phase_loss());

    // 2. Non-zero top-level GPhase fails by default and reports PhaseLoss when opted in.
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Float(0.3)],
            &[],
            s1,
        )
        .unwrap()
        .gate(GateTarget::Standard(StandardGate::X), vec![], &[q0], S)
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
    assert_eq!(err, FromIrError::UnrepresentableGlobalPhase { span: s1 });
    assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2102"));

    let mut drop_opts = FromIrOptions::default();
    drop_opts.drop_uncontrolled_gphase = true;
    let lossy = from_ir(&v, &drop_opts).unwrap();
    assert!(lossy.has_phase_loss());
    assert_eq!(lossy.phase_losses.len(), 1);
    assert_eq!(lossy.phase_losses[0].span, s1);
    let warn = lossy.phase_loss_diagnostics();
    assert_eq!(warn.len(), 1);
    assert_eq!(warn[0].severity, Severity::Warning);
    assert_eq!(warn[0].code.as_deref(), Some("LQ2W001"));

    // 3. GPhase MUST NOT cancel across an `if` branch boundary!
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    let c = b.add_bit_reg("c", 1, S).unwrap();
    let then_blk = b.add_block(S).unwrap();
    b.block(then_blk, S)
        .unwrap()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Float(-0.5)],
            &[],
            s2,
        )
        .unwrap()
        .gate(GateTarget::Standard(StandardGate::X), vec![], &[q0], S)
        .unwrap();
    let lhs = b.expr(ExprNode::Var(c, S)).unwrap();
    let rhs = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Float(0.5)],
            &[],
            s1,
        )
        .unwrap()
        .if_else(cond, then_blk, None, S)
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    assert!(matches!(
        from_ir(&v, &FromIrOptions::default()),
        Err(FromIrError::UnrepresentableGlobalPhase { .. })
    ));
    let lossy = from_ir(&v, &drop_opts).unwrap();
    // Both entry scope and conditional scope report independent losses.
    assert_eq!(lossy.phase_losses.len(), 2);

    // 4. Uncontrolled GPhase inside a GateDef body is rejected unless drop_uncontrolled_gphase = true.
    let mut b = IrBuilder::new();
    b.define_composite(
        "phased",
        vec![],
        vec!["a".into()],
        vec![
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: vec![],
                params: vec![Param::Float(0.25)],
                targets: vec![],
                span: s1,
            },
            GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: vec![],
                params: vec![],
                targets: vec![GateQubitId::new(0)],
                span: s2,
            },
        ],
        S,
    )
    .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    assert_eq!(
        from_ir(&v, &FromIrOptions::default()).unwrap_err(),
        FromIrError::UnrepresentableGlobalPhase { span: s1 }
    );
    let lossy = from_ir(&v, &drop_opts).unwrap();
    assert_eq!(lossy.phase_losses.len(), 1);
    assert_eq!(lossy.phase_losses[0].span, s1);

    // 5. Even with drop_uncontrolled_gphase = true, dynamic/unsupported GPhase exprs MUST fail.
    let mut b = IrBuilder::new();
    let c = b.add_bit_reg("c", 1, S).unwrap();
    let cv = b.expr(ExprNode::Var(c, S)).unwrap();
    let pc = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![cv],
            span: s1,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::GPhase),
            vec![Param::Expr(pc)],
            &[],
            s1,
        )
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    assert!(matches!(
        from_ir(&v, &drop_opts),
        Err(FromIrError::UnsupportedFeature {
            feature: "math_func",
            ..
        })
    ));
}

#[test]
fn unsupported_ir_features_and_nonfinite_constants_are_precisely_rejected() {
    let check_feature = |v: &ir::VerifiedIr, expected: &str| {
        let err = from_ir(v, &FromIrOptions::default()).unwrap_err();
        assert!(
            matches!(err, FromIrError::UnsupportedFeature { feature, .. } if feature == expected),
            "expected UnsupportedFeature({expected}), got {err:?}"
        );
        assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2101"));
    };

    // hardware_qubits
    let p = IrProgram {
        num_qubits: 1,
        qregs: vec![ir::QubitReg::new("q", 0, 1, S)],
        hardware_qubits: vec![Some(0)],
        ..Default::default()
    };
    check_feature(
        &p.into_verified(&VerifyOptions::default()).unwrap(),
        "hardware_qubits",
    );

    // scalar_bit
    let mut b = IrBuilder::new();
    b.add_bit("b", S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "scalar_bit",
    );

    // const_var
    let mut b = IrBuilder::new();
    let init = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let mut var = ClassicalVar::bit_reg("c", 1, S);
    var.is_const = true;
    var.init = Some(init);
    b.add_var(var).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "const_var",
    );

    // var_initializer
    let mut b = IrBuilder::new();
    let init = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let mut var = ClassicalVar::bit_reg("c", 1, S);
    var.init = Some(init);
    b.add_var(var).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "var_initializer",
    );

    // discarded_measure
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    b.entry().measure(q0, None, S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "discarded_measure",
    );

    // else_branch
    let mut b = IrBuilder::new();
    let c = b.add_bit_reg("c", 1, S).unwrap();
    let tb = b.add_block(S).unwrap();
    let eb = b.add_block(S).unwrap();
    let lhs = b.expr(ExprNode::Var(c, S)).unwrap();
    let rhs = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry().if_else(cond, tb, Some(eb), S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "else_branch",
    );

    // general_if_condition (Bool(true))
    let mut b = IrBuilder::new();
    let tb = b.add_block(S).unwrap();
    let cond = b.expr(ExprNode::Bool(true, S)).unwrap();
    b.entry().if_else(cond, tb, None, S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "general_if_condition",
    );

    // conditional_barrier
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, S).unwrap();
    let c = b.add_bit_reg("c", 1, S).unwrap();
    let tb = b.add_block(S).unwrap();
    b.block(tb, S)
        .unwrap()
        .barrier(BarrierTargets::All, S)
        .unwrap();
    let lhs = b.expr(ExprNode::Var(c, S)).unwrap();
    let rhs = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry().if_else(cond, tb, None, S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "conditional_barrier",
    );

    // nested_if
    let mut b = IrBuilder::new();
    let c = b.add_bit_reg("c", 1, S).unwrap();
    let outer_b = b.add_block(S).unwrap();
    let inner_b = b.add_block(S).unwrap();
    let mk_cond = |b: &mut IrBuilder| {
        let lhs = b.expr(ExprNode::Var(c, S)).unwrap();
        let rhs = b.expr(ExprNode::UnsignedInt(0u32.into(), S)).unwrap();
        b.expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: S,
        })
        .unwrap()
    };
    let c1 = mk_cond(&mut b);
    let c2 = mk_cond(&mut b);
    b.block(outer_b, S)
        .unwrap()
        .if_else(c2, inner_b, None, S)
        .unwrap();
    b.entry().if_else(c1, outer_b, None, S).unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "nested_if",
    );

    // gate_modifiers inside an UNREACHABLE gate definition (must still be rejected!)
    let mut b = IrBuilder::new();
    b.define_composite(
        "deadmod",
        vec![],
        vec!["c".into(), "t".into()],
        vec![GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::X),
            modifiers: vec![Modifier::Controls(vec![Control::positive(
                GateQubitId::new(0),
            )])],
            params: vec![],
            targets: vec![GateQubitId::new(1)],
            span: S,
        }],
        S,
    )
    .unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "gate_modifiers",
    );

    // unsupported math_func (ArcSin)
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    let arg = b.expr(ExprNode::Float(0.5, S)).unwrap();
    let call = b
        .expr(ExprNode::MathCall {
            func: MathFunc::ArcSin,
            args: vec![arg],
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Rx),
            vec![Param::Expr(call)],
            &[q0],
            S,
        )
        .unwrap();
    check_feature(
        &b.build_verified(&VerifyOptions::default()).unwrap(),
        "math_func",
    );

    // NonFiniteConstant from IR verified with allow_non_finite_const = true
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Rx),
            vec![Param::Float(f64::INFINITY)],
            &[q0],
            S,
        )
        .unwrap();
    let mut vopts = VerifyOptions::default();
    vopts.allow_non_finite_const = true;
    let v = b.build_verified(&vopts).unwrap();
    let err = from_ir(&v, &FromIrOptions::default()).unwrap_err();
    assert_eq!(err, FromIrError::NonFiniteConstant { span: S });
    assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2107"));
}

#[test]
fn synthesize_standard_gate_defs_false_and_budgets_and_deep_expr_stack_safety() {
    // 1. synthesize_standard_gate_defs = false omits gate h definition and emits bare `h q[0];`.
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    b.entry()
        .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], S)
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let mut opts = FromIrOptions::default();
    opts.synthesize_standard_gate_defs = false;
    let emitted = q::emit(&from_ir(&v, &opts).unwrap().program).unwrap();
    assert!(!emitted.contains("gate h"), "{emitted}");
    assert!(emitted.contains("h q[0];"), "{emitted}");

    // 2. max_statements & max_work budgets fail cleanly with structured ConversionLimitKind.
    let mut slim = FromIrOptions::default();
    slim.max_statements = 1;
    let err = from_ir(&v, &slim).unwrap_err();
    assert!(matches!(
        err,
        FromIrError::ResourceLimit {
            kind: ConversionLimitKind::Statements,
            limit: 1,
            ..
        }
    ));
    assert_eq!(err.to_diagnostics()[0].code.as_deref(), Some("LQ2108"));

    let mut tiny_work = FromIrOptions::default();
    tiny_work.max_work = 1;
    assert!(matches!(
        from_ir(&v, &tiny_work),
        Err(FromIrError::ResourceLimit {
            kind: ConversionLimitKind::Work,
            limit: 1,
            ..
        })
    ));

    // 3. Deep expression tree (4,000 nested negations) lifts iteratively on a 2 MiB stack.
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let depth = 4_000u32;
            let mut b = IrBuilder::new();
            let mut cur = b.expr(ExprNode::GateParam(GateParamId::new(0), S)).unwrap();
            for _ in 0..depth {
                cur = b
                    .expr(ExprNode::Unary {
                        op: UnaryOp::Neg,
                        operand: cur,
                        span: S,
                    })
                    .unwrap();
            }
            b.define_composite(
                "deep",
                vec!["t".into()],
                vec!["a".into()],
                vec![
                    GateBodyOp::GateCall {
                        target: GateTarget::Standard(StandardGate::Ry),
                        modifiers: vec![],
                        params: vec![Param::Expr(cur)],
                        targets: vec![GateQubitId::new(0)],
                        span: S,
                    },
                    GateBodyOp::Barrier {
                        targets: GateBarrierTargets::AllParams,
                        span: S,
                    },
                ],
                S,
            )
            .unwrap();
            let mut vopts = VerifyOptions::default();
            vopts.max_expr_depth = 5_000;
            let v = b.build_verified(&vopts).unwrap();
            let lifted = from_ir(&v, &FromIrOptions::default()).unwrap();
            let emitted = q::emit(&lifted.program).unwrap();
            assert!(emitted.contains("barrier a;"));
            drop(lifted);
        })
        .unwrap()
        .join()
        .unwrap();

    // 4. Negative i64::MIN integer and UnsignedInt inside expressions lift without overflow.
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    let n = b.expr(ExprNode::Int(i64::MIN, S)).unwrap();
    let f = b.expr(ExprNode::Float(0.5, S)).unwrap();
    let sum = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Add,
            lhs: n,
            rhs: f,
            span: S,
        })
        .unwrap();
    let u = b
        .expr(ExprNode::UnsignedInt(
            UnsignedInt::from_decimal_str("42").unwrap(),
            S,
        ))
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Ry),
            vec![Param::Expr(sum)],
            &[q0],
            S,
        )
        .unwrap()
        .gate(
            GateTarget::Standard(StandardGate::Rx),
            vec![Param::Expr(u)],
            &[q0],
            S,
        )
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let emitted = q::emit(&from_ir(&v, &FromIrOptions::default()).unwrap().program).unwrap();
    assert!(emitted.contains("-9223372036854775808"), "{emitted}");
    assert!(emitted.contains("rx(42)"), "{emitted}");
}

#[test]
fn large_phase_contributions_preserve_small_residuals_and_cancel_without_overflow() {
    let lift = |angles: &[f64]| {
        let mut b = IrBuilder::new();
        for &angle in angles {
            b.entry()
                .gate(
                    GateTarget::Standard(StandardGate::GPhase),
                    vec![Param::Float(angle)],
                    &[],
                    S,
                )
                .unwrap();
        }
        let ir = b.build_verified(&VerifyOptions::default()).unwrap();
        from_ir(&ir, &FromIrOptions::default())
    };
    let large = f64::MAX;
    assert_eq!(
        lift(&[large, 0.1, -large]).unwrap_err(),
        FromIrError::UnrepresentableGlobalPhase { span: S }
    );
    assert!(
        !lift(&[large, large, -large, -large])
            .unwrap()
            .has_phase_loss()
    );
}

#[test]
fn spec_u_phase_round_trips_with_unequal_and_extreme_angles() {
    for lambda in ["1.29", "1.7976931348623157e308"] {
        let source =
            format!("OPENQASM 2.0; qreg q[1]; U(0.71,1.7976931348623157e308,{lambda}) q[0];");
        round_trip_strict(&source, UGateConvention::SpecSu2, StdlibRecognition::None);
    }
}

#[test]
fn cu_keeps_phase_rotations_separate_in_both_conventions() {
    for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
        let mut b = IrBuilder::new();
        let r = b.add_qreg("q", 2, S).unwrap();
        let wires = [b.qubit(r, 0, S).unwrap(), b.qubit(r, 1, S).unwrap()];
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::Cu),
                vec![0.71, f64::MAX, 1.29, f64::MAX]
                    .into_iter()
                    .map(Param::Float)
                    .collect(),
                &wires,
                S,
            )
            .unwrap();
        if convention == UGateConvention::SpecSu2 {
            for phase in [-0.25 * f64::MAX, -0.25 * 1.29, -0.5 * f64::MAX] {
                b.entry()
                    .gate(
                        GateTarget::Standard(StandardGate::GPhase),
                        vec![Param::Float(phase)],
                        &[],
                        S,
                    )
                    .unwrap();
            }
        }
        let ir = b.build_verified(&VerifyOptions::default()).unwrap();
        let mut options = FromIrOptions::default();
        options.u_convention = convention;
        let lifted = from_ir(&ir, &options).unwrap();
        let emitted = q::emit(&lifted.into_program()).unwrap();
        let body = emitted
            .split_once('{')
            .unwrap()
            .1
            .split_once('}')
            .unwrap()
            .0;
        assert!(!body.contains('+') && !body.contains(" - "), "{body}");
        round_trip_strict(&emitted, convention, StdlibRecognition::None);
    }
}

#[test]
fn lift_charges_each_copy_of_broadcast_names_and_split_conditions() {
    let long = "r".repeat(1024);
    for declarations in [
        format!("qreg {long}[32]; reset {long};"),
        format!("qreg q[32]; creg {long}[1]; if ({long} == 0) reset q;"),
        format!(
            "qreg q[32]; creg c[4096]; if (c == {}) reset q;",
            "1".repeat(1024)
        ),
        format!("opaque {long} a; qreg q[32]; {long} q;"),
    ] {
        let source = format!("OPENQASM 2.0; {declarations}");
        let input = q::analyze_with_options(
            "in.qasm",
            &source,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict(),
        )
        .into_verified()
        .unwrap();
        let ir = to_ir(&input, &ToIrOptions::default()).unwrap();
        let mut options = FromIrOptions::default();
        options.max_work = 8192;
        assert!(matches!(
            from_ir(&ir, &options),
            Err(FromIrError::ResourceLimit {
                kind: ConversionLimitKind::Work,
                limit: 8192,
                ..
            })
        ));
        options.max_work = 65536;
        let lifted = from_ir(&ir, &options).unwrap();
        let emitted = q::emit(&lifted.into_program()).unwrap();
        q::analyze_with_options(
            "out.qasm",
            &emitted,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict(),
        )
        .into_verified()
        .unwrap();
    }
}

#[test]
fn symbolic_coefficients_are_not_angles_with_an_absolute_tolerance() {
    // This coefficient produces a whole radian when a = 1e14.
    let mut b = IrBuilder::new();
    let lhs = b.expr(ExprNode::Float(1e-14, S)).unwrap();
    let rhs = b.expr(ExprNode::GateParam(GateParamId::new(0), S)).unwrap();
    let angle = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Mul,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.define_composite(
        "tiny",
        vec!["a".into()],
        vec!["q".into()],
        vec![GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::GPhase),
            modifiers: vec![],
            params: vec![Param::Expr(angle)],
            targets: vec![],
            span: S,
        }],
        S,
    )
    .unwrap();
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    assert_eq!(
        from_ir(&ir, &FromIrOptions::default()).unwrap_err(),
        FromIrError::UnrepresentableGlobalPhase { span: S }
    );
}

#[test]
fn integer_arithmetic_precedes_angle_conversion_and_phase_cancellation() {
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    let lhs = b.expr(ExprNode::Int(1, S)).unwrap();
    let rhs = b.expr(ExprNode::Int(2, S)).unwrap();
    let div = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Ry),
            vec![Param::Expr(div)],
            &[q0],
            S,
        )
        .unwrap();
    let v = b.build_verified(&VerifyOptions::default()).unwrap();
    let out = from_ir(&v, &FromIrOptions::default()).unwrap();
    let text = q::emit(&out.program).unwrap();
    assert!(text.contains("ry(0) q[0]"), "{text}");

    for symbolic in [false, true] {
        let mut b = IrBuilder::new();
        let mut body = vec![];
        for n in [1_i64 << 53, (1_i64 << 53) + 1] {
            let lhs = b.expr(ExprNode::Int(n, S)).unwrap();
            let rhs = b.expr(ExprNode::Int(3, S)).unwrap();
            let mut root = b
                .expr(ExprNode::Binary {
                    op: BinaryOp::Mul,
                    lhs,
                    rhs,
                    span: S,
                })
                .unwrap();
            if symbolic {
                let lhs = b.expr(ExprNode::GateParam(GateParamId::new(0), S)).unwrap();
                root = b
                    .expr(ExprNode::Binary {
                        op: BinaryOp::Add,
                        lhs,
                        rhs: root,
                        span: S,
                    })
                    .unwrap();
            }
            if n % 2 == 1 {
                root = b
                    .expr(ExprNode::Unary {
                        op: UnaryOp::Neg,
                        operand: root,
                        span: S,
                    })
                    .unwrap();
            }
            let target = GateTarget::Standard(StandardGate::GPhase);
            let params = vec![Param::Expr(root)];
            if symbolic {
                body.push(GateBodyOp::GateCall {
                    target,
                    params,
                    modifiers: vec![],
                    targets: vec![],
                    span: S,
                });
            } else {
                b.entry().gate(target, params, &[], S).unwrap();
            }
        }
        if symbolic {
            b.define_composite("g", vec!["t".into()], vec!["a".into()], body, S)
                .unwrap();
        }
        let v = b.build_verified(&VerifyOptions::default()).unwrap();
        assert!(matches!(
            from_ir(&v, &FromIrOptions::default()),
            Err(FromIrError::UnrepresentableGlobalPhase { .. })
        ));
    }
}

#[test]
fn inspection_only_non_finite_calculation_cannot_be_exported() {
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q0 = b.qubit(r, 0, S).unwrap();
    let lhs = b.expr(ExprNode::Float(1.0, S)).unwrap();
    let rhs = b.expr(ExprNode::Float(0.0, S)).unwrap();
    let div = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Ry),
            vec![Param::Expr(div)],
            &[q0],
            S,
        )
        .unwrap();
    let mut opts = VerifyOptions::default();
    opts.allow_non_finite_const = true;
    let v = b.build_verified(&opts).unwrap();
    assert!(matches!(
        from_ir(&v, &FromIrOptions::default()),
        Err(FromIrError::NonFiniteConstant { .. })
    ));
}

#[test]
fn work_budget_charges_each_standard_gate_name_copy() {
    fn minimum_work(gate: StandardGate) -> usize {
        let mut b = IrBuilder::new();
        let r = b.add_qreg("q", 1, S).unwrap();
        let q = b.qubit(r, 0, S).unwrap();
        for _ in 0..8 {
            b.entry()
                .gate(GateTarget::Standard(gate), vec![], &[q], S)
                .unwrap();
        }
        let ir = b.build_verified(&VerifyOptions::default()).unwrap();
        let mut opts = FromIrOptions::default();
        opts.synthesize_standard_gate_defs = false;
        let (mut low, mut high) = (0, 4096);
        while low < high {
            opts.max_work = (low + high) / 2;
            match from_ir(&ir, &opts) {
                Ok(_) => high = opts.max_work,
                Err(FromIrError::ResourceLimit {
                    kind: ConversionLimitKind::Work,
                    ..
                }) => low = opts.max_work + 1,
                Err(e) => panic!("{e:?}"),
            }
        }
        opts.max_work = high;
        from_ir(&ir, &opts).unwrap();
        high
    }
    assert_eq!(
        minimum_work(StandardGate::Sxdg) - minimum_work(StandardGate::X),
        8 * 3
    );
}

#[test]
fn sparse_and_reordered_qregs_preserve_global_indices_or_reject_gaps() {
    // 1. Reordered contiguous qregs `[b@1, a@0]` with X(1) must emit `a` before `b`
    //    so re-lowering keeps X on global qubit 1.
    let reordered = IrProgram {
        num_qubits: 2,
        qregs: vec![
            ir::QubitReg::new("b", 1, 1, S),
            ir::QubitReg::new("a", 0, 1, S),
        ],
        blocks: vec![ir::Block {
            ops: vec![Op::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: Vec::new(),
                params: Vec::new(),
                targets: vec![qbit(1)],
                span: S,
            }],
        }],
        ..Default::default()
    };
    let v_reordered = reordered.into_verified(&VerifyOptions::default()).unwrap();
    let lifted = from_ir(&v_reordered, &FromIrOptions::default()).unwrap();
    let text = qasmkit_qasm2::emit(&lifted.into_program()).unwrap();
    let reanalyzed = qasmkit_qasm2::analyze("reordered.qasm", &text)
        .into_verified()
        .unwrap();
    let roundtripped =
        qasmkit_qasm2::to_ir(&reanalyzed, &qasmkit_qasm2::ToIrOptions::default()).unwrap();
    assert_eq!(roundtripped.num_qubits(), 2);
    match &roundtripped.block(roundtripped.entry()).unwrap().ops[0] {
        Op::GateCall { targets, .. } => assert_eq!(targets, &[qbit(1)]),
        other => panic!("expected X gate call, got {other:?}"),
    }

    // 2. Leading gap: `num_qubits = 3`, only `b@1` -> rejects UncoveredQubit(0).
    let leading_gap = IrProgram {
        num_qubits: 3,
        qregs: vec![ir::QubitReg::new("b", 1, 1, S)],
        blocks: vec![ir::Block {
            ops: vec![Op::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: Vec::new(),
                params: Vec::new(),
                targets: vec![qbit(1)],
                span: S,
            }],
        }],
        ..Default::default()
    };
    let v_lead = leading_gap
        .into_verified(&VerifyOptions::default())
        .unwrap();
    assert_eq!(
        from_ir(&v_lead, &FromIrOptions::default()).unwrap_err(),
        FromIrError::UncoveredQubit {
            qubit: QubitId::new(0),
            span: Span::DUMMY,
        }
    );

    // 3. Middle gap: `num_qubits = 3`, `[b@0, a@2]` -> rejects UncoveredQubit(1).
    let middle_gap = IrProgram {
        num_qubits: 3,
        qregs: vec![
            ir::QubitReg::new("b", 0, 1, S),
            ir::QubitReg::new("a", 2, 1, S),
        ],
        blocks: vec![ir::Block {
            ops: vec![Op::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: Vec::new(),
                params: Vec::new(),
                targets: vec![qbit(2)],
                span: S,
            }],
        }],
        ..Default::default()
    };
    let v_mid = middle_gap.into_verified(&VerifyOptions::default()).unwrap();
    assert_eq!(
        from_ir(&v_mid, &FromIrOptions::default()).unwrap_err(),
        FromIrError::UncoveredQubit {
            qubit: QubitId::new(1),
            span: Span::DUMMY,
        }
    );

    // 4. Trailing uncovered qubit: `num_qubits = 3`, `[b@0..2]` -> rejects UncoveredQubit(2).
    let trailing_gap = IrProgram {
        num_qubits: 3,
        qregs: vec![ir::QubitReg::new("b", 0, 2, S)],
        blocks: vec![ir::Block {
            ops: vec![Op::GateCall {
                target: GateTarget::Standard(StandardGate::X),
                modifiers: Vec::new(),
                params: Vec::new(),
                targets: vec![qbit(0)],
                span: S,
            }],
        }],
        ..Default::default()
    };
    let v_tail = trailing_gap
        .into_verified(&VerifyOptions::default())
        .unwrap();
    assert_eq!(
        from_ir(&v_tail, &FromIrOptions::default()).unwrap_err(),
        FromIrError::UncoveredQubit {
            qubit: QubitId::new(2),
            span: Span::DUMMY,
        }
    );

    // 5. User `qreg p[1]` + `StandardGate::P` (e.g. recognized from `u1(pi/3)`) lifts cleanly.
    let mut bp = IrBuilder::new();
    let rp = bp.add_qreg("p", 1, S).unwrap();
    let qp0 = bp.qubit(rp, 0, S).unwrap();
    bp.entry()
        .gate(
            GateTarget::Standard(StandardGate::P),
            vec![ir::Param::Float(std::f64::consts::FRAC_PI_3)],
            &[qp0],
            S,
        )
        .unwrap();
    let ir_p = bp.build_verified(&VerifyOptions::default()).unwrap();
    let lifted_p = from_ir(&ir_p, &FromIrOptions::default()).unwrap();
    let emitted_p = qasmkit_qasm2::emit(&lifted_p.into_program()).unwrap();
    assert!(emitted_p.contains("gate qasmkit_p("), "{emitted_p}");
    assert!(emitted_p.contains("qasmkit_p("), "{emitted_p}");
    assert!(
        qasmkit_qasm2::analyze("p_roundtrip.qasm", &emitted_p)
            .into_verified()
            .is_ok()
    );
}
