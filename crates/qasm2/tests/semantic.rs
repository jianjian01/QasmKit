use qasmkit_common::{
    DiagnosticPolicy, MemoryIncludeResolver, NoopIncludeResolver, RenderOptions, Severity,
    SourceMap, Span, Version,
};
use qasmkit_qasm2::ast::{
    Argument, Expr, GateDecl, GateOp, Ident, IntLiteral, QOp, RealLiteral, Stmt, UGateOp,
    VersionHeader,
};
use qasmkit_qasm2::resolved::{
    BarrierTargets, Clbit, ClbitRef, GateBarrierTargets, GateExpr, GateKind, GateQubitId, Qubit,
    QubitRef, ResolvedGateOp, ResolvedOp,
};
use qasmkit_qasm2::{
    AnalyzeOptions, BroadcastLimitExceeded, CustomGateSig, EmitOptions, ExpandOptions, ExpandedOp,
    ParseOptions, Qelib1, Qelib1Precedence, SemanticOptions, UnsignedInt, analyze, analyze_program,
    analyze_with_options, diagnostic as diag, emit_resolved, expand, lex_with_options, parse,
    parse_include_with_options, parse_with_options,
};

fn codes(diags: &[qasmkit_common::Diagnostic]) -> Vec<&str> {
    diags.iter().filter_map(|d| d.code.as_deref()).collect()
}

fn id(name: &str) -> Ident {
    Ident {
        name: name.to_owned(),
        span: Span::DUMMY,
    }
}

fn int_lit(raw: &str) -> IntLiteral {
    IntLiteral {
        raw: raw.to_owned(),
        span: Span::DUMMY,
    }
}

#[test]
fn qelib1_end_to_end_and_rz_verbatim_semantics() {
    let src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[3];
creg c[3];
h q[0];
cx q[0], q[1];
ccx q[0], q[1], q[2];
rz(pi/2) q[2];
cu3(pi/2, 0, pi) q[0], q[1];
measure q -> c;
";
    let out = analyze("circuit.qasm", src);
    assert!(out.diagnostics().is_empty(), "{:?}", out.diagnostics());
    let verified = out.verified().expect("verified program");
    let prog = verified.as_resolved();
    assert_eq!(prog.version(), Some(Version::new(2, 0)));
    assert_eq!(prog.gates().len(), 23);

    let u1_id = prog.gates().iter().find(|g| g.name() == "u1").unwrap().id();
    let rz = prog.gates().iter().find(|g| g.name() == "rz").unwrap();
    match rz.kind() {
        GateKind::User { body, .. } => match &body[0] {
            ResolvedGateOp::GateCall { gate, qubits, .. } => {
                assert_eq!(*gate, u1_id);
                assert_eq!(qubits.len(), 1);
            }
            other => panic!("unexpected rz body op: {other:?}"),
        },
        other => panic!("unexpected rz kind: {other:?}"),
    }

    // `AnalyzeOptions::strict()` verifies verbatim arXiv:1707.03429 `qelib1.inc`
    // (including `cu3`, whose parameter `t` shares a name with `gate t a`).
    let strict_out = analyze_with_options(
        "circuit.qasm",
        src,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert!(
        strict_out.diagnostics().is_empty(),
        "{:?}",
        strict_out.diagnostics()
    );
    assert!(strict_out.verified().is_some());

    // Opt-in lint `allow_gate_param_shadowing = false` still emits `Q2S009` on `cu3`
    // (and `Q2S003` at the top-level call because the rejected declaration is omitted).
    let no_shadow = AnalyzeOptions::strict()
        .with_semantic(SemanticOptions::strict().with_allow_gate_param_shadowing(false));
    let lint_out = analyze_with_options("circuit.qasm", src, &NoopIncludeResolver, &no_shadow);
    assert_eq!(codes(lint_out.diagnostics()), [diag::Q2S009, diag::Q2S003]);
    assert!(lint_out.verified().is_none());
}

#[test]
fn custom_gate_signatures_q2s001_and_redeclaration_q2s002() {
    let sem = SemanticOptions::relaxed().with_custom_gates(vec![
        CustomGateSig::new("id", 0, 1),
        CustomGateSig::new("my_swap", 0, 2),
        CustomGateSig::new("BadName", 0, 1),
        CustomGateSig::new("exp", 1, 1),
        CustomGateSig::new("zero_q", 1, 0),
        CustomGateSig::new("my_swap", 0, 2),
    ]);
    let parsed = parse("qreg q[2]; id q[0]; my_swap q[0], q[1]; gate id a { U(0,0,0) a; }");
    let out = analyze_program(
        parsed.program.version.as_ref(),
        &parsed.program.statements,
        &sem,
    );
    assert_eq!(
        codes(out.diagnostics()),
        [
            diag::Q2S001,
            diag::Q2S001,
            diag::Q2S001,
            diag::Q2S001,
            diag::Q2S002,
        ]
    );
    assert!(
        out.diagnostics()[..4]
            .iter()
            .all(|d| d.primary_span() == Some(Span::DUMMY))
    );
    assert!(
        out.diagnostics()[4]
            .notes
            .iter()
            .any(|n| n.contains("custom built-in gate"))
    );
    assert!(out.verified().is_none());

    let valid_sem =
        SemanticOptions::strict().with_custom_gates(vec![CustomGateSig::new("iswap", 0, 2)]);
    let ok = analyze_with_options(
        "m.qasm",
        "OPENQASM 2.0;\nqreg q[2];\niswap q[0], q[1];\n",
        &NoopIncludeResolver,
        &AnalyzeOptions::strict().with_semantic(valid_sem),
    );
    assert!(ok.verified().is_some(), "{:?}", ok.diagnostics());
    assert!(matches!(
        ok.partial_program().gates()[0].kind(),
        GateKind::CustomBuiltin
    ));
}

#[test]
fn global_namespace_scoping_and_kind_checks_q2s002_to_q2s004() {
    let dup = analyze("m.qasm", "qreg a[1]; creg a[1]; gate a q {} opaque a q;");
    assert_eq!(
        codes(dup.diagnostics()),
        [diag::Q2S002, diag::Q2S002, diag::Q2S002]
    );
    assert!(dup.diagnostics().iter().all(|d| d.labels.len() == 2));

    let undef = analyze(
        "m.qasm",
        "h q[0]; qreg q[1]; gate g a { h a; U(0,0,0) q; } gate h a {}",
    );
    assert_eq!(
        codes(undef.diagnostics()),
        [diag::Q2S003, diag::Q2S003, diag::Q2S003, diag::Q2S003]
    );
    assert!(
        undef.diagnostics()[3]
            .notes
            .iter()
            .any(|n| n.contains("not in scope inside `gate` bodies"))
    );

    let mismatch = analyze(
        "m.qasm",
        "\
qreg q[1];
creg c[1];
gate g(theta) a {
    theta a;
    a a;
    U(a, 0, 0) a;
    U(0, 0, 0) theta;
}
q q[0];
c q[0];
U(0, 0, 0) c[0];
measure c[0] -> q[0];
if (q == 0) reset q[0];
reset c[0];
",
    );
    assert_eq!(codes(mismatch.diagnostics()), vec![diag::Q2S004; 11]);
}

#[test]
fn register_sizes_and_indices_q2s005_to_q2s007() {
    let overflow = analyze(
        "m.qasm",
        "qreg huge[999999999999999999999999999999999999999];",
    );
    assert_eq!(codes(overflow.diagnostics()), [diag::Q2S005]);

    let zero_strict = analyze_with_options(
        "m.qasm",
        "OPENQASM 2.0;\nqreg q[0];\ncreg c[0];\n",
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert_eq!(
        codes(zero_strict.diagnostics()),
        [diag::Q2S006, diag::Q2S006]
    );

    let zero_relaxed = analyze(
        "m.qasm",
        "\
qreg z[0];
qreg r[1];
CX z, r[0];
CX z, z;
barrier z, z;
",
    );
    assert!(
        zero_relaxed.diagnostics().is_empty(),
        "{:?}",
        zero_relaxed.diagnostics()
    );
    let prog = zero_relaxed.verified().unwrap().as_resolved();
    for op in prog.operations() {
        assert_eq!(prog.broadcast_len(op), 0);
        assert_eq!(prog.collect_expanded(op, 0).unwrap().ops.len(), 0);
    }

    // Mixing a zero-length register into a gate call must still reject duplicate scalar bits.
    let zero_scalar_dup = analyze(
        "m.qasm",
        "qreg z[0]; qreg r[1]; gate g3 a, b, c {} g3 z, r[0], r[0];",
    );
    assert_eq!(codes(zero_scalar_dup.diagnostics()), [diag::Q2S014]);

    let oob = analyze(
        "m.qasm",
        "qreg q[2]; qreg z[0]; reset q[2]; reset q[999999999999999999999999999]; reset z[0];",
    );
    assert_eq!(
        codes(oob.diagnostics()),
        [diag::Q2S007, diag::Q2S007, diag::Q2S007]
    );
}

#[test]
fn gate_headers_shadowing_and_recursion_q2s008_to_q2s010() {
    let dup = analyze(
        "m.qasm",
        "gate g1(a, a) q {} gate g2 q, q {} gate g3(a) a {} opaque o(x) x;",
    );
    assert_eq!(
        codes(dup.diagnostics()),
        [diag::Q2S008, diag::Q2S008, diag::Q2S008, diag::Q2S008]
    );

    let shadow_src = "OPENQASM 2.0;\ngate rx(t) a { U(t,0,0) a; }\ngate use(rx) a { rx(rx) a; }\ngate x a { U(pi,0,pi) a; }\ngate useq x { x x; }\n";
    let shadow_ok = analyze("m.qasm", shadow_src);
    assert!(
        shadow_ok.verified().is_some(),
        "{:?}",
        shadow_ok.diagnostics()
    );

    let no_shadow = AnalyzeOptions::strict()
        .with_semantic(SemanticOptions::strict().with_allow_gate_param_shadowing(false));
    let shadow_err = analyze_with_options("m.qasm", shadow_src, &NoopIncludeResolver, &no_shadow);
    assert_eq!(
        codes(shadow_err.diagnostics()),
        [diag::Q2S009, diag::Q2S009]
    );

    let rec = analyze("m.qasm", "gate self_g a { self_g a; }");
    assert_eq!(codes(rec.diagnostics()), [diag::Q2S010]);
}

#[test]
fn arity_broadcast_overlap_and_measure_q2s011_to_q2s015() {
    let arity = analyze(
        "m.qasm",
        "\
qreg q[2];
gate p0 a { U(0,0,0) a; }
gate p1(theta) a, b { CX a, b; }
p0 q[0];
p0() q[0];
U(0, 0) q[0];
p1(0, 1) q[0], q[1];
p1(0) q[0];
",
    );
    assert_eq!(
        codes(arity.diagnostics()),
        [diag::Q2S011, diag::Q2S011, diag::Q2S012]
    );

    // Mismatched broadcast lengths (`Q2S013`) do not cascade into `Q2S014`.
    let mismatch = analyze("m.qasm", "qreg a[2]; qreg b[3]; CX a, b;");
    assert_eq!(codes(mismatch.diagnostics()), [diag::Q2S013]);

    // Error-typed operand does not add cascading `Q2S013` / `Q2S014`.
    let err_operand = analyze("m.qasm", "qreg a[2]; gate g3 x, y, z {} g3 missing, a, a;");
    assert_eq!(codes(err_operand.diagnostics()), [diag::Q2S003]);

    let overlap = analyze(
        "m.qasm",
        "\
qreg q[2];
gate bad a { CX a, a; }
CX q, q;
CX q[0], q[0];
CX q, q[1];
CX q[1], q;
",
    );
    assert_eq!(codes(overlap.diagnostics()), vec![diag::Q2S014; 5]);

    let meas = analyze(
        "m.qasm",
        "\
qreg q1[1];
creg c1[1];
qreg q2[2];
creg c3[3];
measure q1 -> c1[0];
measure q1[0] -> c1;
measure q2 -> c3;
",
    );
    assert_eq!(codes(meas.diagnostics()), vec![diag::Q2S015; 3]);
}

#[test]
fn barrier_policies_and_empty_barrier_materialization() {
    let dup_src = "qreg q[2]; gate g a { barrier a, a; } barrier q, q[1];";
    for (policy, expected_sev, expect_verified) in [
        (DiagnosticPolicy::Allow, None, true),
        (DiagnosticPolicy::Warn, Some(Severity::Warning), true),
        (DiagnosticPolicy::Error, Some(Severity::Error), false),
    ] {
        let opts = AnalyzeOptions::relaxed()
            .with_semantic(SemanticOptions::relaxed().with_duplicate_barrier_qubit(policy));
        let out = analyze_with_options("m.qasm", dup_src, &NoopIncludeResolver, &opts);
        match expected_sev {
            None => assert!(out.diagnostics().is_empty()),
            Some(sev) => {
                assert_eq!(codes(out.diagnostics()), [diag::Q2S016, diag::Q2S016]);
                assert!(out.diagnostics().iter().all(|d| d.severity == sev));
            }
        }
        assert_eq!(out.verified().is_some(), expect_verified);
    }

    let empty_src = "\
barrier;
qreg a[2];
barrier;
qreg b[3];
barrier;
gate g x, y { barrier; }
";
    let out = analyze("m.qasm", empty_src);
    let prog = out.verified().expect("verified").as_resolved();
    let a_id = prog.qregs()[0].id();
    let b_id = prog.qregs()[1].id();
    assert_eq!(prog.operations().len(), 3);
    match &prog.operations()[0] {
        ResolvedOp::Barrier { targets, .. } => {
            assert_eq!(*targets, BarrierTargets::DeclaredPrefix(0));
            assert!(targets.is_empty());
        }
        other => panic!("unexpected op 0: {other:?}"),
    }
    match &prog.operations()[1] {
        ResolvedOp::Barrier { targets, .. } => {
            assert_eq!(*targets, BarrierTargets::DeclaredPrefix(1));
            let collected: Vec<QubitRef> = targets.iter().collect();
            assert_eq!(collected, [QubitRef::Register(a_id)]);
        }
        other => panic!("unexpected op 1: {other:?}"),
    }
    match &prog.operations()[2] {
        ResolvedOp::Barrier { targets, .. } => {
            assert_eq!(*targets, BarrierTargets::DeclaredPrefix(2));
            let collected: Vec<QubitRef> = targets.iter().collect();
            assert_eq!(
                collected,
                [QubitRef::Register(a_id), QubitRef::Register(b_id)]
            );
        }
        other => panic!("unexpected op 2: {other:?}"),
    }
    match prog.gates()[0].kind() {
        GateKind::User { body, .. } => match &body[0] {
            ResolvedGateOp::Barrier { targets, .. } => {
                assert_eq!(*targets, GateBarrierTargets::AllParams(2));
                assert_eq!(targets.len(), 2);
                let indices: Vec<usize> = targets.iter().map(GateQubitId::index).collect();
                assert_eq!(indices, [0, 1]);
            }
            other => panic!("unexpected gate body op: {other:?}"),
        },
        other => panic!("unexpected gate kind: {other:?}"),
    }
}

#[test]
fn const_exprs_if_conditions_and_gate_expr_evaluation_q2s017_to_q2s020() {
    let ident_err = analyze("m.qasm", "qreg q[1]; U(x + y, 0, 0) q[0];");
    assert_eq!(codes(ident_err.diagnostics()), [diag::Q2S017, diag::Q2S017]);

    let huge_digits = format!("1{}", "0".repeat(2_000));
    let cond_src = format!(
        "\
qreg q[1];
creg c0[0];
creg c2[2];
creg c128[128];
if (c0 == 0) reset q[0];
if (c0 == 1) reset q[0];
if (c2 == 3) reset q[0];
if (c2 == 4) reset q[0];
if (c128 == 340282366920938463463374607431768211455) reset q[0];
if (c128 == 340282366920938463463374607431768211456) reset q[0];
if (c2 == {huge_digits}) reset q[0];
"
    );
    let cond_warn = analyze("m.qasm", &cond_src);
    assert_eq!(codes(cond_warn.diagnostics()), vec![diag::Q2S018; 4]);
    assert!(cond_warn.verified().is_some());
    assert!(cond_warn.diagnostics()[3].message.len() < 200);
    assert!(cond_warn.diagnostics()[3].message.contains("..."));

    let cond_err = analyze_with_options(
        "m.qasm",
        &cond_src,
        &NoopIncludeResolver,
        &AnalyzeOptions::relaxed().with_semantic(
            SemanticOptions::relaxed().with_impossible_if_condition(DiagnosticPolicy::Error),
        ),
    );
    assert!(cond_err.verified().is_none());

    let non_finite_src = "\
qreg q[1];
U(1/0, ln(0), ln(-1)) q[0];
U(sqrt(-1), (-1)^0.5, 1e9999) q[0];
";
    let nf_err = analyze("m.qasm", non_finite_src);
    assert_eq!(codes(nf_err.diagnostics()), vec![diag::Q2S019; 6]);
    assert!(nf_err.verified().is_none());

    let nf_warn = analyze_with_options(
        "m.qasm",
        non_finite_src,
        &NoopIncludeResolver,
        &AnalyzeOptions::relaxed()
            .with_semantic(SemanticOptions::relaxed().with_non_finite_expr(DiagnosticPolicy::Warn)),
    );
    assert!(nf_warn.verified().is_some());
    assert_eq!(codes(nf_warn.diagnostics()), vec![diag::Q2S019; 6]);
    match &nf_warn.partial_program().operations()[0] {
        ResolvedOp::UGate {
            theta, phi, lambda, ..
        } => {
            assert_eq!((theta.value, phi.value, lambda.value), (None, None, None));
        }
        other => panic!("unexpected op: {other:?}"),
    }

    // Approximate `sin(pi)` tolerance and `GateExpr::evaluate`.
    let trig = analyze(
        "m.qasm",
        "qreg q[1]; gate g(a) t { U(a ^ 0, sin(pi), cos(a)) t; } U(sin(pi), cos(pi), 0) q[0];",
    );
    let prog = trig.verified().unwrap().as_resolved();
    match &prog.operations()[0] {
        ResolvedOp::UGate { theta, phi, .. } => {
            assert!(theta.value.unwrap().abs() < 1e-15);
            assert!((phi.value.unwrap() + 1.0).abs() < 1e-15);
        }
        other => panic!("unexpected op: {other:?}"),
    }
    match prog.gates()[0].kind() {
        GateKind::User { body, .. } => match &body[0] {
            ResolvedGateOp::UGate { theta, lambda, .. } => {
                assert_eq!(theta.evaluate(&[2.0]), Some(1.0));
                assert_eq!(theta.evaluate(&[]), None);
                assert_eq!(theta.evaluate(&[f64::NAN]), None);
                assert_eq!(theta.evaluate(&[f64::INFINITY]), None);
                assert!((lambda.evaluate(&[std::f64::consts::PI]).unwrap() + 1.0).abs() < 1e-15);
            }
            other => panic!("unexpected gate op: {other:?}"),
        },
        other => panic!("unexpected gate kind: {other:?}"),
    }
    assert_eq!(
        GateExpr::Int(UnsignedInt::from_decimal_str("42").unwrap()).evaluate(&[]),
        Some(42.0)
    );

    // Unexpanded `include` passed directly to `analyze_program`.
    let parsed_inc = parse("include \"qelib1.inc\";");
    let inc_out = analyze_program(
        parsed_inc.program.version.as_ref(),
        &parsed_inc.program.statements,
        &SemanticOptions::default(),
    );
    assert_eq!(codes(inc_out.diagnostics()), [diag::Q2S020]);
    assert!(inc_out.verified().is_none());
}

#[test]
fn conditional_broadcast_and_bounded_expansion() {
    let out = analyze(
        "m.qasm",
        "\
qreg q[2];
qreg anc[1];
creg c[2];
if (c == 0) measure q -> c;
CX q, anc[0];
barrier q, anc[0];
",
    );
    let prog = out.verified().unwrap().as_resolved();
    let q_id = prog.qregs()[0].id();
    let anc_id = prog.qregs()[1].id();
    let c_id = prog.cregs()[0].id();

    let meas_op = &prog.operations()[0];
    let group = prog.collect_expanded(meas_op, 2).expect("fits");
    let cond = group.condition.expect("single outer condition preserved");
    assert_eq!(cond.register, c_id);
    assert_eq!(cond.value.as_str(), "0");
    assert_eq!(group.ops.len(), 2);
    assert!(matches!(
        group.ops[0],
        ExpandedOp::Measure {
            qubit: Qubit { reg: qr, index: 0 },
            clbit: Clbit { reg: cr, index: 0 },
            ..
        } if qr == q_id && cr == c_id
    ));
    assert!(matches!(
        group.ops[1],
        ExpandedOp::Measure {
            qubit: Qubit { reg: qr, index: 1 },
            clbit: Clbit { reg: cr, index: 1 },
            ..
        } if qr == q_id && cr == c_id
    ));
    assert_eq!(
        prog.collect_expanded(meas_op, 1),
        Err(BroadcastLimitExceeded {
            required: 2,
            limit: 1,
        })
    );

    // Mixed register + scalar repeats the scalar qubit across lanes.
    let cx_group = prog.collect_expanded(&prog.operations()[1], 2).unwrap();
    assert!(cx_group.condition.is_none());
    assert!(matches!(
        cx_group.ops[1],
        ExpandedOp::CxGate {
            control: Qubit { reg: qr, index: 1 },
            target: Qubit { reg: ar, index: 0 },
            ..
        } if qr == q_id && ar == anc_id
    ));
    assert!(matches!(
        prog.operations()[0],
        ResolvedOp::If { ref op, .. } if matches!(
            op.as_ref(),
            ResolvedOp::Measure {
                qubit: QubitRef::Register(qr),
                clbit: ClbitRef::Register(cr),
                ..
            } if *qr == q_id && *cr == c_id
        )
    ));

    // Barrier expansion counts individual flattened qubits against `max_ops`.
    let barrier_op = &prog.operations()[2];
    assert_eq!(prog.broadcast_len(barrier_op), 1);
    assert_eq!(
        prog.collect_expanded(barrier_op, 2),
        Err(BroadcastLimitExceeded {
            required: 3,
            limit: 2,
        })
    );
    let b_mat = prog.collect_expanded(barrier_op, 3).unwrap();
    assert_eq!(b_mat.ops.len(), 1);
    match &b_mat.ops[0] {
        ExpandedOp::Barrier { qubits, .. } => assert_eq!(qubits.len(), 3),
        other => panic!("unexpected expanded op: {other:?}"),
    }

    // Huge register broadcasts lazily without materializing all lanes.
    let huge = analyze("m.qasm", "qreg big[10000000]; reset big; barrier big;");
    let hprog = huge.verified().unwrap().as_resolved();
    let reset_op = &hprog.operations()[0];
    assert_eq!(hprog.broadcast_len(reset_op), 10_000_000);
    let first_two: Vec<_> = hprog.iter_expanded(reset_op).ops.take(2).collect();
    assert_eq!(first_two.len(), 2);
    assert_eq!(
        hprog.collect_expanded(reset_op, 100),
        Err(BroadcastLimitExceeded {
            required: 10_000_000,
            limit: 100,
        })
    );
    assert_eq!(
        hprog.collect_expanded(&hprog.operations()[1], 100),
        Err(BroadcastLimitExceeded {
            required: 10_000_000,
            limit: 100,
        })
    );
}

#[test]
fn verified_proof_token_blocks_error_nodes_and_invalid_raw_asts() {
    let sem = SemanticOptions::relaxed();
    let qreg_q = Stmt::QReg {
        name: id("q"),
        size: int_lit("2"),
        span: Span::DUMMY,
    };

    let bad_versions = [
        VersionHeader {
            raw: "3.0".to_owned(),
            version: Some(Version::new(3, 0)),
            span: Span::DUMMY,
        },
        VersionHeader {
            raw: "2.0e0".to_owned(),
            version: Some(Version::new(2, 0)),
            span: Span::DUMMY,
        },
        VersionHeader {
            raw: "2.0".to_owned(),
            version: None,
            span: Span::DUMMY,
        },
        VersionHeader {
            raw: "02".to_owned(),
            version: Some(Version::major_only(2)),
            span: Span::DUMMY,
        },
    ];
    for ver in &bad_versions {
        let out = analyze_program(Some(ver), std::slice::from_ref(&qreg_q), &sem);
        assert!(out.verified().is_none(), "expected unverified for {ver:?}");
        assert!(out.into_verified().is_err());
    }

    let cases: Vec<(&str, Vec<Stmt>)> = vec![
        ("stmt_error", vec![Stmt::Error(Span::DUMMY)]),
        ("qop_error", vec![Stmt::QOp(QOp::Error(Span::DUMMY))]),
        (
            "gate_op_error",
            vec![Stmt::Gate(GateDecl {
                name: id("g"),
                params: vec![],
                has_param_parens: false,
                qubits: vec![id("a")],
                body: vec![GateOp::Error(Span::DUMMY)],
                span: Span::DUMMY,
            })],
        ),
        (
            "expr_error",
            vec![
                qreg_q.clone(),
                Stmt::QOp(QOp::UGate(UGateOp {
                    params: vec![
                        Expr::Error(Span::DUMMY),
                        Expr::Int(int_lit("0")),
                        Expr::Int(int_lit("0")),
                    ],
                    target: Argument::Register {
                        name: id("q"),
                        span: Span::DUMMY,
                    },
                    span: Span::DUMMY,
                })),
            ],
        ),
        (
            "indexed_gate_operand",
            vec![Stmt::Gate(GateDecl {
                name: id("g"),
                params: vec![],
                has_param_parens: false,
                qubits: vec![id("a")],
                body: vec![GateOp::UGate(UGateOp {
                    params: vec![
                        Expr::Int(int_lit("0")),
                        Expr::Int(int_lit("0")),
                        Expr::Int(int_lit("0")),
                    ],
                    target: Argument::Indexed {
                        name: id("a"),
                        index: int_lit("0"),
                        span: Span::DUMMY,
                    },
                    span: Span::DUMMY,
                })],
                span: Span::DUMMY,
            })],
        ),
        (
            "invalid_ident_uppercase",
            vec![Stmt::QReg {
                name: id("Bad"),
                size: int_lit("1"),
                span: Span::DUMMY,
            }],
        ),
        (
            "invalid_ident_keyword",
            vec![Stmt::QReg {
                name: id("exp"),
                size: int_lit("1"),
                span: Span::DUMMY,
            }],
        ),
        (
            "leading_zero_int",
            vec![Stmt::QReg {
                name: id("q"),
                size: int_lit("01"),
                span: Span::DUMMY,
            }],
        ),
        (
            "invalid_real_nan",
            vec![
                qreg_q.clone(),
                Stmt::QOp(QOp::UGate(UGateOp {
                    params: vec![
                        Expr::Real(RealLiteral {
                            raw: "NaN".to_owned(),
                            span: Span::DUMMY,
                        }),
                        Expr::Int(int_lit("0")),
                        Expr::Int(int_lit("0")),
                    ],
                    target: Argument::Register {
                        name: id("q"),
                        span: Span::DUMMY,
                    },
                    span: Span::DUMMY,
                })),
            ],
        ),
        (
            "empty_gate_qubits",
            vec![Stmt::Gate(GateDecl {
                name: id("g"),
                params: vec![],
                has_param_parens: false,
                qubits: vec![],
                body: vec![],
                span: Span::DUMMY,
            })],
        ),
    ];
    for (label, stmts) in cases {
        let out = analyze_program(None, &stmts, &sem);
        assert!(out.verified().is_none(), "expected unverified for {label}");
    }

    // Valid integer version header `2` passes `analyze_program`.
    let int_ver = VersionHeader {
        raw: "2".to_owned(),
        version: Some(Version::major_only(2)),
        span: Span::DUMMY,
    };
    assert!(
        analyze_program(Some(&int_ver), &[qreg_q], &sem)
            .verified()
            .is_some()
    );

    // Strict parse failure blocks `FullAnalyzeOutput::verified()` even with zero semantic diagnostics.
    let no_ver = analyze_with_options(
        "m.qasm",
        "qreg q[1];",
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert_eq!(codes(no_ver.diagnostics()), [diag::Q2P001]);
    assert!(no_ver.verified().is_none());

    // Cross-program handle lookup never panics.
    let small = analyze("a.qasm", "qreg a[1];")
        .into_verified()
        .unwrap()
        .into_resolved();
    let large = analyze("b.qasm", "qreg b0[1]; qreg b1[2]; reset b1;")
        .into_verified()
        .unwrap()
        .into_resolved();
    assert!(small.qreg(large.qregs()[1].id()).is_none());
    assert_eq!(small.broadcast_len(&large.operations()[0]), 0);
}

#[test]
fn option_presets_and_setters_match_design() {
    assert_eq!(ExpandOptions::default(), ExpandOptions::relaxed());
    assert_eq!(ExpandOptions::strict(), ExpandOptions::relaxed());
    let exp = ExpandOptions::default()
        .with_max_depth(8)
        .with_max_included_files(16)
        .with_max_expanded_statements(32)
        .with_deduplicate_includes(true);
    assert_eq!(
        (
            exp.max_depth,
            exp.max_included_files,
            exp.max_expanded_statements,
            exp.deduplicate_includes
        ),
        (8, 16, 32, true)
    );

    let sr = SemanticOptions::relaxed();
    let ss = SemanticOptions::strict();
    assert_eq!(SemanticOptions::default(), sr);
    assert!(sr.allow_zero_length_register);
    assert!(!ss.allow_zero_length_register);
    assert!(sr.allow_gate_param_shadowing);
    assert!(ss.allow_gate_param_shadowing);
    assert_eq!(sr.duplicate_barrier_qubit, DiagnosticPolicy::Warn);
    assert_eq!(ss.duplicate_barrier_qubit, DiagnosticPolicy::Error);
    assert_eq!(sr.impossible_if_condition, DiagnosticPolicy::Warn);
    assert_eq!(ss.impossible_if_condition, DiagnosticPolicy::Warn);
    assert_eq!(sr.non_finite_expr, DiagnosticPolicy::Error);
    assert_eq!(ss.non_finite_expr, DiagnosticPolicy::Error);

    let ao = AnalyzeOptions::strict()
        .with_parse(ParseOptions::relaxed())
        .with_expand(exp)
        .with_semantic(sr)
        .with_qelib1(Qelib1::None)
        .with_qelib1_precedence(Qelib1Precedence::UserFirst);
    assert_eq!(ao.qelib1, Qelib1::None);
    assert_eq!(ao.qelib1_precedence, Qelib1Precedence::UserFirst);
}

#[test]
fn strict_mode_invokes_all_23_qelib1_gates() {
    let src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[3];
u3(0.1, 0.2, 0.3) q[0];
u2(0.1, 0.2) q[0];
u1(0.1) q[0];
cx q[0], q[1];
id q[0];
x q[0];
y q[0];
z q[0];
h q[0];
s q[0];
sdg q[0];
t q[0];
tdg q[0];
rx(0.4) q[0];
ry(0.5) q[0];
rz(0.6) q[0];
cz q[0], q[1];
cy q[0], q[1];
ch q[0], q[1];
ccx q[0], q[1], q[2];
crz(0.7) q[0], q[1];
cu1(0.8) q[0], q[1];
cu3(0.1, 0.2, 0.3) q[0], q[1];
";
    let out = analyze_with_options(
        "all23.qasm",
        src,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert!(out.diagnostics().is_empty(), "{:?}", out.diagnostics());
    let prog = out.verified().expect("all 23 gates verified").as_resolved();
    assert_eq!(prog.gates().len(), 23);
    assert_eq!(prog.operations().len(), 23);
    for (idx, op) in prog.operations().iter().enumerate() {
        match op {
            ResolvedOp::GateCall { gate, .. } => assert_eq!(gate.index(), idx),
            other => panic!("expected gate call at {idx}, got {other:?}"),
        }
    }
}

#[test]
fn collect_expanded_rejects_usize_max_and_barrier_overflow_without_panic() {
    let max = usize::MAX;
    let src = format!("qreg a[{max}]; qreg b[1]; reset a; barrier a; barrier a, b; barrier;");
    let out = analyze("max.qasm", &src);
    let prog = out.verified().expect("verified").as_resolved();

    for (idx, expected_required) in [(0, max), (1, max), (2, max), (3, max)] {
        let err = prog
            .collect_expanded(&prog.operations()[idx], max)
            .expect_err("must return capacity error without panicking");
        assert_eq!(
            err,
            BroadcastLimitExceeded {
                required: expected_required,
                limit: max,
            }
        );
        assert!(err.to_string().contains("allocatable capacity"));
    }

    // Clamped `DeclaredPrefix(u32::MAX)` returns immediately without iterating 4 billion times.
    let small = analyze("s.qasm", "qreg s[2];")
        .into_verified()
        .unwrap()
        .into_resolved();
    assert_eq!(
        small.barrier_qubit_len(&BarrierTargets::DeclaredPrefix(u32::MAX)),
        2
    );
}

#[test]
fn repeated_empty_barriers_stay_compact_in_top_level_and_gate_body() {
    use std::fmt::Write as _;
    let mut src = String::new();
    for i in 0..1_000 {
        let _ = writeln!(src, "qreg q{i}[1];");
    }
    for _ in 0..1_000 {
        src.push_str("barrier;\n");
    }
    let params: Vec<String> = (0..200).map(|i| format!("a{i}")).collect();
    let _ = writeln!(src, "gate wide {} {{", params.join(", "));
    for _ in 0..200 {
        src.push_str("barrier;\n");
    }
    src.push_str("}\n");

    let out = analyze("barriers.qasm", &src);
    let prog = out.verified().expect("verified").as_resolved();
    assert_eq!(prog.operations().len(), 1_000);
    for op in prog.operations() {
        assert!(matches!(
            op,
            ResolvedOp::Barrier {
                targets: BarrierTargets::DeclaredPrefix(1_000),
                ..
            }
        ));
    }
    match prog.gates()[0].kind() {
        GateKind::User { body, .. } => {
            assert_eq!(body.len(), 200);
            for op in body {
                assert!(matches!(
                    op,
                    ResolvedGateOp::Barrier {
                        targets: GateBarrierTargets::AllParams(200),
                        ..
                    }
                ));
            }
        }
        other => panic!("unexpected gate kind: {other:?}"),
    }
}

#[test]
fn long_identifiers_custom_gate_names_and_q2l003_note_are_truncated() {
    let long_id = "q".repeat(300);
    let sem_out = analyze("m.qasm", &format!("reset {long_id};"));
    assert_eq!(codes(sem_out.diagnostics()), [diag::Q2S003]);
    assert!(sem_out.diagnostics()[0].message.len() < 120);
    assert!(sem_out.diagnostics()[0].message.contains("..."));

    let bad_custom = format!("Bad\0{}", "x".repeat(300));
    let custom_out = analyze_program(
        None,
        &[],
        &SemanticOptions::relaxed().with_custom_gates(vec![CustomGateSig::new(bad_custom, 0, 1)]),
    );
    assert_eq!(codes(custom_out.diagnostics()), [diag::Q2S001]);
    assert!(custom_out.diagnostics()[0].message.len() < 120);
    assert!(!custom_out.diagnostics()[0].message.contains('\0'));

    let long_exp = format!(
        "OPENQASM 2.0;\nqreg q[1];\nU({}e5, 0, 0) q[0];\n",
        "1".repeat(300)
    );
    let lex_out = qasmkit_qasm2::lex_with_options(&long_exp, &ParseOptions::strict());
    assert_eq!(codes(&lex_out.diagnostics), [diag::Q2L003]);
    assert!(lex_out.diagnostics[0].notes[0].len() < 120);
    assert!(lex_out.diagnostics[0].notes[0].contains("..."));
}

#[test]
fn minor_semantic_diagnostic_wording_symmetry_and_suppression() {
    // Singular wording for 1 angle parameter / 1 qubit argument, and Q2S012 suppresses Q2S013/Q2S014.
    let arity = analyze(
        "m.qasm",
        "qreg a[2]; qreg b[3]; gate one(t) x {} one a, b, a;",
    );
    assert_eq!(codes(arity.diagnostics()), [diag::Q2S011, diag::Q2S012]);
    assert!(
        arity.diagnostics()[0]
            .message
            .contains("1 angle parameter,")
    );
    assert!(arity.diagnostics()[1].message.contains("1 qubit argument,"));

    // Cross-kind duplicate gate param `gate g(a) a` does not cascade into `Q2S004`.
    let dup = analyze("m.qasm", "gate g(a) a { U(a, 0, 0) a; a a; }");
    assert_eq!(codes(dup.diagnostics()), [diag::Q2S008]);

    // Symmetric barrier overlap reporting for `q[0], q, q[1]` and `q, q[0], q[1]`.
    let b1 = analyze("m.qasm", "qreg q[2]; barrier q[0], q, q[1];");
    let b2 = analyze("m.qasm", "qreg q[2]; barrier q, q[0], q[1];");
    assert_eq!(codes(b1.diagnostics()), [diag::Q2S016, diag::Q2S016]);
    assert_eq!(codes(b2.diagnostics()), [diag::Q2S016, diag::Q2S016]);

    // Unresolved operand in `barrier` suppresses cascading `Q2S016`.
    let b_err = analyze("m.qasm", "qreg q[2]; barrier missing, q[0], q[0];");
    assert_eq!(codes(b_err.diagnostics()), [diag::Q2S003]);
}

#[test]
fn expanded_op_iter_variants_protocol_dual_register_broadcast_and_cross_reg_overlap() {
    fn assert_iter_traits<T: ExactSizeIterator + std::iter::FusedIterator>() {}
    assert_iter_traits::<qasmkit_qasm2::ExpandedOpIter<'_>>();
    assert_iter_traits::<qasmkit_qasm2::BarrierTargetsIter<'_>>();
    assert_iter_traits::<qasmkit_qasm2::GateBarrierTargetsIter<'_>>();

    let out = analyze(
        "m.qasm",
        "\
qreg q[2];
qreg left[2];
qreg right[2];
qreg scalar[1];
gate g(a) x { U(a, 0, 0) x; }
gate tri a, b, c {}
U(0, 0, 0) q;
g(pi) q;
reset q;
tri scalar[0], left, right;
",
    );
    let prog = out.verified().unwrap().as_resolved();
    for idx in 0..4 {
        let mut iter = prog.iter_expanded(&prog.operations()[idx]).ops;
        assert_eq!(iter.len(), 2);
        assert_eq!(iter.size_hint(), (2, Some(2)));
        assert!(iter.next().is_some());
        assert_eq!(iter.len(), 1);
        assert!(iter.next().is_some());
        assert_eq!(iter.len(), 0);
        assert!(iter.next().is_none());
        assert!(iter.next().is_none());
    }
    let tri_group = prog.collect_expanded(&prog.operations()[3], 2).unwrap();
    let scalar_id = prog.qregs()[3].id();
    let left_id = prog.qregs()[1].id();
    let right_id = prog.qregs()[2].id();
    for lane in 0..2 {
        match &tri_group.ops[lane] {
            ExpandedOp::GateCall { qubits, .. } => {
                assert_eq!(
                    qubits,
                    &[
                        Qubit {
                            reg: scalar_id,
                            index: 0
                        },
                        Qubit {
                            reg: left_id,
                            index: lane
                        },
                        Qubit {
                            reg: right_id,
                            index: lane
                        },
                    ]
                );
            }
            other => panic!("unexpected op: {other:?}"),
        }
    }

    // Cross-register `register + bit` overlap with and without `if`.
    let overlap = analyze(
        "m.qasm",
        "\
qreg q1[2];
qreg q2[2];
creg c[1];
gate ccx a, b, c {}
ccx q2, q1, q2[0];
if (c == 0) ccx q2, q1, q2[0];
",
    );
    assert_eq!(codes(overlap.diagnostics()), [diag::Q2S014, diag::Q2S014]);
    assert!(overlap.verified().is_none());
}

#[test]
fn cross_stage_order_opaque_custom_shadow_multi_error_and_policy_retention() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("bad.inc", "qreg broken[;\n");
    let full = analyze_with_options(
        "main.qasm",
        "OPENQASM 2.0;\n;\ninclude \"bad.inc\";\ninclude \"missing.inc\";\nreset undef;\n",
        &mem,
        &AnalyzeOptions::strict(),
    );
    let expected = [diag::Q2P006, diag::Q2P009, diag::Q2I001, diag::Q2S003];
    assert_eq!(codes(full.diagnostics()), expected);
    let err_diags = full.into_verified().expect_err("must stay unverified");
    assert_eq!(codes(&err_diags), expected);

    // `opaque` invocation, zero-param parens equivalence, and shadowing a custom built-in.
    let sem = SemanticOptions::strict()
        .with_allow_gate_param_shadowing(false)
        .with_custom_gates(vec![CustomGateSig::new("foo", 1, 1)]);
    let opaque_out = analyze_with_options(
        "m.qasm",
        "\
OPENQASM 2.0;
qreg q[2];
opaque o(a) x;
opaque o0() x;
gate g0() x {}
o(0) q[0];
o q[0];
o(0) q[0], q[1];
o0 q[0];
o0() q[0];
g0 q[0];
g0() q[0];
gate use(foo) a { foo(foo) a; }
",
        &NoopIncludeResolver,
        &AnalyzeOptions::strict().with_semantic(sem),
    );
    assert_eq!(
        codes(opaque_out.diagnostics()),
        [diag::Q2S011, diag::Q2S012, diag::Q2S009]
    );
    assert!(
        opaque_out.diagnostics()[2]
            .notes
            .iter()
            .any(|n| n.contains("custom built-in gate"))
    );

    // Multiple errors inside one `GateCall` collected in parallel without cascading overlap.
    let multi = analyze(
        "m.qasm",
        "qreg q[1]; gate g(a) x, y {} g(x, 0) missing, q[0], q[0];",
    );
    assert_eq!(
        codes(multi.diagnostics()),
        [diag::Q2S017, diag::Q2S003, diag::Q2S011, diag::Q2S012]
    );

    // `Allow` retains operation while `Error` omits it for `Q2S018` and `Q2S019`.
    let policy_src = "qreg q[1]; creg c[1]; U(1/0, 0, 0) q[0]; if (c == 9) reset q[0];";
    let allow_opts = AnalyzeOptions::relaxed().with_semantic(
        SemanticOptions::relaxed()
            .with_non_finite_expr(DiagnosticPolicy::Allow)
            .with_impossible_if_condition(DiagnosticPolicy::Allow),
    );
    let allowed = analyze_with_options("m.qasm", policy_src, &NoopIncludeResolver, &allow_opts);
    assert!(allowed.diagnostics().is_empty());
    assert_eq!(
        allowed.verified().unwrap().as_resolved().operations().len(),
        2
    );

    let err_opts = AnalyzeOptions::relaxed().with_semantic(
        SemanticOptions::relaxed()
            .with_non_finite_expr(DiagnosticPolicy::Error)
            .with_impossible_if_condition(DiagnosticPolicy::Error),
    );
    let rejected = analyze_with_options("m.qasm", policy_src, &NoopIncludeResolver, &err_opts);
    assert!(rejected.verified().is_none());
    assert!(rejected.partial_program().operations().is_empty());

    // Cross-program `creg` / `gate` handles (out-of-bounds yields `None`; broadcast never panics).
    let small = analyze("a.qasm", "qreg q[1];")
        .into_verified()
        .unwrap()
        .into_resolved();
    let large = analyze(
        "b.qasm",
        "qreg q0[1]; qreg q1[2]; creg c0[1]; creg c1[2]; gate g0 a {} gate g1 a {} g1 q1; measure q1 -> c1;",
    )
    .into_verified()
    .unwrap()
    .into_resolved();
    assert!(small.creg(large.cregs()[1].id()).is_none());
    assert!(small.gate(large.gates()[1].id()).is_none());
    assert!(small.qreg(large.qregs()[0].id()).is_some());
    for op in large.operations() {
        assert_eq!(small.broadcast_len(op), 0);
        assert_eq!(small.iter_expanded(op).ops.count(), 0);
        assert!(small.collect_expanded(op, 4).unwrap().ops.is_empty());
    }
}

#[test]
fn large_conditions_large_angles_intermediate_overflow_and_deferred_gate_math() {
    // 2^300 + 123456789 fits inside `creg cond[500]`.
    let big_cond = "2037035976334486086268445688409378161051468393665936250636140449354381299763336706306854165";
    let cond_src = format!(
        "\
OPENQASM 2.0;
qreg q[2];
creg cond[500];
creg out[2];
if (cond == {big_cond}) U(0, 0, 0) q;
if (cond == {big_cond}) CX q[0], q[1];
if (cond == {big_cond}) reset q;
if (cond == {big_cond}) measure q[0] -> out[0];
if (cond == {big_cond}) measure q -> out;
"
    );
    let cond_out = analyze_with_options(
        "cond.qasm",
        &cond_src,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert!(
        cond_out.diagnostics().is_empty(),
        "{:?}",
        cond_out.diagnostics()
    );
    let prog = cond_out.verified().unwrap().as_resolved();
    for op in prog.operations() {
        let group = prog.iter_expanded(op);
        assert_eq!(group.condition.unwrap().value.as_str(), big_cond);
    }

    // 2^200 exact float angle, left-associative intermediate overflow, and edge finite evaluations.
    let two_200 = "1606938044258990275541962092341162602522202993782792835301376";
    let expr_src = format!(
        "\
qreg q[1];
U({two_200}, -{two_200}, {two_200} * 2.0) q[0];
U(1.7976931348623157e308 * 0.5 * 2.0, 0.5 * 1.7976931348623157e308 * 2.0, 1.7976931348623157e308 * 2.0 * 0.5) q[0];
U(-0.0, 0 ^ 0, (-1) ^ 2) q[0];
U(tan(pi / 2), 0, 0) q[0];
gate deferred(a) t {{
    U(a / (a - a), ln(0 - a), sqrt(0 - a)) t;
    U((0 - a) ^ 0.5, 0, 0) t;
}}
"
    );
    let opts = AnalyzeOptions::relaxed()
        .with_semantic(SemanticOptions::relaxed().with_non_finite_expr(DiagnosticPolicy::Warn));
    let out = analyze_with_options("expr.qasm", &expr_src, &NoopIncludeResolver, &opts);
    assert_eq!(codes(out.diagnostics()), [diag::Q2S019]);
    let prog = out.verified().unwrap().as_resolved();
    if let ResolvedOp::UGate {
        theta, phi, lambda, ..
    } = &prog.operations()[0]
    {
        assert_eq!(theta.value, Some(2.0_f64.powi(200)));
        assert_eq!(phi.value, Some(-(2.0_f64.powi(200))));
        assert_eq!(lambda.value, Some(2.0_f64.powi(201)));
    }
    if let ResolvedOp::UGate {
        theta, phi, lambda, ..
    } = &prog.operations()[1]
    {
        assert_eq!(theta.value, Some(f64::MAX));
        assert_eq!(phi.value, Some(f64::MAX));
        assert_eq!(lambda.value, None);
    }
    if let ResolvedOp::UGate {
        theta, phi, lambda, ..
    } = &prog.operations()[2]
    {
        assert!(theta.value.unwrap().is_sign_negative() && theta.value.unwrap() == 0.0);
        assert_eq!(phi.value, Some(1.0));
        assert_eq!(lambda.value, Some(1.0));
    }
    if let ResolvedOp::UGate { theta, .. } = &prog.operations()[3] {
        assert!(theta.value.is_some());
    }
    if let GateKind::User { body, .. } = prog.gates()[0].kind() {
        if let ResolvedGateOp::UGate {
            theta, phi, lambda, ..
        } = &body[0]
        {
            assert_eq!(theta.evaluate(&[1.0]), None);
            assert_eq!(phi.evaluate(&[1.0]), None);
            assert_eq!(lambda.evaluate(&[1.0]), None);
        }
        if let ResolvedGateOp::UGate { theta, .. } = &body[1] {
            assert_eq!(theta.evaluate(&[1.0]), None);
        }
    }
}

#[test]
fn deterministic_pseudo_random_semantic_invariants() {
    let fragments = [
        "OPENQASM 2.0;\n",
        "qreg q[2];\n",
        "qreg r[0];\n",
        "creg c[2];\n",
        "gate g(a) x { U(a, 0, pi) x; barrier; }\n",
        "gate g2 x, y { CX x, y; }\n",
        "opaque op(t) x;\n",
        "h q[0];\n",
        "g(pi/2) q;\n",
        "g(1/0) q[0];\n",
        "g2 q[0], q[1];\n",
        "g2 q, q[0];\n",
        "g2 q, r;\n",
        "CX q[0], q[1];\n",
        "U(0, sin(pi), 1) q;\n",
        "measure q -> c;\n",
        "measure q -> c[0];\n",
        "reset q;\n",
        "barrier;\n",
        "barrier q, q[0];\n",
        "if (c == 1) reset q;\n",
        "if (c == 9) measure q -> c;\n",
        "include \"missing.inc\";\n",
        ";\n",
        "bad token\n",
    ];
    let mut state: u64 = 0x51a7_c0de_1234_9876;
    let mut next = || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 32) as usize
    };
    let check_qref = |prog: &qasmkit_qasm2::ResolvedProgram, qref: QubitRef| match qref {
        QubitRef::Register(id) => assert!(prog.qreg(id).is_some()),
        QubitRef::Bit(b) => {
            let reg = prog.qreg(b.reg).expect("valid qreg id");
            assert!(b.index < reg.size());
        }
    };
    let check_cref = |prog: &qasmkit_qasm2::ResolvedProgram, cref: ClbitRef| match cref {
        ClbitRef::Register(id) => assert!(prog.creg(id).is_some()),
        ClbitRef::Bit(b) => {
            let reg = prog.creg(b.reg).expect("valid creg id");
            assert!(b.index < reg.size());
        }
    };
    let check_angle = |angle: &qasmkit_qasm2::resolved::ConstAngle| {
        if let Some(v) = angle.value {
            assert!(v.is_finite());
        }
    };

    for case in 0..300 {
        let len = (next() % 12) + 1;
        let mut src = String::new();
        for _ in 0..len {
            src.push_str(fragments[next() % fragments.len()]);
        }
        let opts = if case % 2 == 0 {
            AnalyzeOptions::relaxed()
        } else {
            AnalyzeOptions::strict()
        };
        let out = analyze_with_options("fuzz.qasm", &src, &NoopIncludeResolver, &opts);
        assert_eq!(out.has_errors(), out.verified().is_none(), "src:\n{src}");
        let prog = out.partial_program();
        for op in prog.operations() {
            let mut cur = op;
            if let ResolvedOp::If {
                condition,
                op: inner,
                ..
            } = cur
            {
                assert!(prog.creg(condition.register).is_some());
                cur = inner;
            }
            match cur {
                ResolvedOp::UGate {
                    theta,
                    phi,
                    lambda,
                    target,
                    ..
                } => {
                    check_angle(theta);
                    check_angle(phi);
                    check_angle(lambda);
                    check_qref(prog, *target);
                }
                ResolvedOp::CxGate {
                    control, target, ..
                } => {
                    check_qref(prog, *control);
                    check_qref(prog, *target);
                }
                ResolvedOp::GateCall {
                    gate,
                    params,
                    qubits,
                    ..
                } => {
                    let sym = prog.gate(*gate).expect("valid gate id");
                    assert_eq!(params.len(), sym.num_params());
                    assert_eq!(qubits.len(), sym.num_qubits());
                    for p in params {
                        check_angle(p);
                    }
                    for &q in qubits {
                        check_qref(prog, q);
                    }
                }
                ResolvedOp::Measure { qubit, clbit, .. } => {
                    check_qref(prog, *qubit);
                    check_cref(prog, *clbit);
                }
                ResolvedOp::Reset { target, .. } => check_qref(prog, *target),
                ResolvedOp::Barrier { targets, .. } => {
                    for q in targets.iter() {
                        check_qref(prog, q);
                    }
                }
                _ => {}
            }
            let iter = prog.iter_expanded(op).ops;
            let expected_len = iter.len();
            assert_eq!(iter.count(), expected_len);
        }
    }
}

#[test]
fn deep_expr_and_long_sum_chain_survive_small_stack_end_to_end() {
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let deep = format!(
                "qreg q[1]; U({}1{}, 0, 0) q[0];",
                "(".repeat(255),
                ")".repeat(255)
            );
            let out_deep = analyze("deep.qasm", &deep);
            let cloned_deep = out_deep.clone();
            assert_eq!(out_deep, cloned_deep);
            assert!(out_deep.verified().is_some());
            drop(cloned_deep);
            drop(out_deep);

            let chain = format!("qreg q[1]; U(1{}, 0, 0) q[0];", " + 1".repeat(200));
            let out_chain = analyze("chain.qasm", &chain);
            let cloned_chain = out_chain.clone();
            assert_eq!(out_chain, cloned_chain);
            if let ResolvedOp::UGate { theta, .. } =
                &out_chain.verified().unwrap().as_resolved().operations()[0]
            {
                assert_eq!(theta.value, Some(201.0));
                assert_eq!(theta.expr.evaluate(), Some(201.0));
            }
        })
        .expect("spawn thread");
    handle
        .join()
        .expect("thread finished without stack overflow");
}

#[test]
fn into_parts_preserves_sources_warnings_and_verification_token() {
    let warn_out = analyze("warn.qasm", "qreg q[1]; barrier q[0], q[0];");
    let parts = warn_out.into_parts();
    let verified = parts.program.expect("warning keeps program verified");
    assert_eq!(verified.as_resolved().qregs().len(), 1);
    assert_eq!(codes(&parts.diagnostics), [diag::Q2S016]);
    assert!(
        parts.diagnostics[0]
            .render(&parts.sources)
            .contains("warn.qasm")
    );

    let err_out = analyze("err.qasm", "qreg q[1]; missing q[0];");
    let err_parts = err_out.into_parts();
    let partial = err_parts.program.expect_err("error yields partial program");
    assert_eq!(partial.qregs().len(), 1);
    assert_eq!(codes(&err_parts.diagnostics), [diag::Q2S003]);
    assert!(
        err_parts.diagnostics[0]
            .render(&err_parts.sources)
            .contains("err.qasm")
    );

    let parsed = qasmkit_qasm2::parse("qreg q[1]; barrier q[0], q[0];");
    let (sem_prog, sem_diags) = analyze_program(
        parsed.program.version.as_ref(),
        &parsed.program.statements,
        &SemanticOptions::relaxed(),
    )
    .into_parts();
    assert!(sem_prog.is_ok());
    assert_eq!(codes(&sem_diags), [diag::Q2S016]);
}

#[test]
fn strict_mode_invokes_all_42_qiskit_legacy_gates_and_round_trips_emit() {
    let src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[5];
u3(0.1, 0.2, 0.3) q[0];
u2(0.1, 0.2) q[0];
u1(0.1) q[0];
cx q[0], q[1];
id q[0];
u0(2) q[0];
u(0.1, 0.2, 0.3) q[0];
p(0.5) q[0];
x q[0];
y q[0];
z q[0];
h q[0];
s q[0];
sdg q[0];
t q[0];
tdg q[0];
rx(0.4) q[0];
ry(0.5) q[0];
rz(0.6) q[0];
sx q[0];
sxdg q[0];
cz q[0], q[1];
cy q[0], q[1];
swap q[0], q[1];
ch q[0], q[1];
ccx q[0], q[1], q[2];
cswap q[0], q[1], q[2];
crx(0.7) q[0], q[1];
cry(0.8) q[0], q[1];
crz(0.9) q[0], q[1];
cu1(0.8) q[0], q[1];
cp(0.8) q[0], q[1];
cu3(0.1, 0.2, 0.3) q[0], q[1];
csx q[0], q[1];
cu(0.1, 0.2, 0.3, 0.4) q[0], q[1];
rxx(0.5) q[0], q[1];
rzz(0.6) q[0], q[1];
rccx q[0], q[1], q[2];
rc3x q[0], q[1], q[2], q[3];
c3x q[0], q[1], q[2], q[3];
c3sqrtx q[0], q[1], q[2], q[3];
c4x q[0], q[1], q[2], q[3], q[4];
";
    let legacy_opts = AnalyzeOptions::strict().with_qelib1(Qelib1::QiskitLegacy);
    let out = analyze_with_options("all42.qasm", src, &NoopIncludeResolver, &legacy_opts);
    assert!(out.diagnostics().is_empty(), "{:?}", out.diagnostics());
    assert_eq!(
        out.include_edges()[0].canonical_id,
        qasmkit_qasm2::stdlib::QELIB1_QISKIT_LEGACY_ID
    );
    let verified = out.verified().expect("all 42 legacy gates verified");
    let prog = verified.as_resolved();
    assert_eq!(prog.gates().len(), 42);
    assert_eq!(prog.operations().len(), 42);
    for (idx, op) in prog.operations().iter().enumerate() {
        match op {
            ResolvedOp::GateCall { gate, .. } => assert_eq!(gate.index(), idx),
            other => panic!("expected gate call at {idx}, got {other:?}"),
        }
    }

    // Verify Qiskit legacy differences from paper Spec:
    // - `crz` delegates to `rz` (not `u1`)
    // - `cu3` has 6 body ops starting with `u1((lambda+phi)/2) c;`
    let rz_id = prog.gates().iter().find(|g| g.name() == "rz").unwrap().id();
    let u1_id = prog.gates().iter().find(|g| g.name() == "u1").unwrap().id();
    let crz = prog.gates().iter().find(|g| g.name() == "crz").unwrap();
    match crz.kind() {
        GateKind::User { body, .. } => match &body[0] {
            ResolvedGateOp::GateCall { gate, .. } => assert_eq!(*gate, rz_id),
            other => panic!("unexpected legacy crz body op: {other:?}"),
        },
        other => panic!("unexpected crz kind: {other:?}"),
    }
    let cu3 = prog.gates().iter().find(|g| g.name() == "cu3").unwrap();
    match cu3.kind() {
        GateKind::User { body, .. } => {
            assert_eq!(body.len(), 6);
            match &body[0] {
                ResolvedGateOp::GateCall { gate, qubits, .. } => {
                    assert_eq!(*gate, u1_id);
                    assert_eq!(qubits.len(), 1);
                    assert_eq!(qubits[0].index(), 0);
                }
                other => panic!("unexpected legacy cu3 first op: {other:?}"),
            }
        }
        other => panic!("unexpected cu3 kind: {other:?}"),
    }

    // Self-contained canonical emission re-analyzes cleanly under strict mode without qelib1.
    let emitted = emit_resolved(verified, &EmitOptions::default()).expect("emit legacy program");
    let reanalyzed = analyze_with_options(
        "emitted.qasm",
        &emitted,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict().with_qelib1(Qelib1::None),
    );
    assert!(
        reanalyzed.diagnostics().is_empty(),
        "{}",
        reanalyzed.render_diagnostics()
    );
    let re_prog = reanalyzed.verified().expect("re-verified").as_resolved();
    assert_eq!(re_prog.gates().len(), 42);
    assert_eq!(re_prog.operations().len(), 42);

    // Default `Qelib1::Spec` rejects legacy-only extension gates with `Q2S003`.
    let spec_out = analyze_with_options(
        "spec_rejects.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[5];\nswap q[0], q[1];\ncswap q[0], q[1], q[2];\np(0.5) q[0];\nsx q[0];\nrzz(0.1) q[0], q[1];\nc4x q[0], q[1], q[2], q[3], q[4];\n",
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    );
    assert_eq!(codes(spec_out.diagnostics()), [diag::Q2S003; 6]);
    assert!(spec_out.verified().is_none());
}

#[test]
fn output_render_diagnostics_convenience_methods_work_across_stages() {
    let lex_src = "OPENQASM 2.0;\n1e3;\n";
    let lex_out = lex_with_options(lex_src, &ParseOptions::strict());
    let lex_rendered = lex_out.render_diagnostics("lex.qasm", lex_src);
    assert!(lex_rendered.contains("error[Q2L003]"));
    assert!(lex_rendered.contains("--> lex.qasm:2:1"));

    let parse_src = "qreg q[1];\n";
    let parse_out = parse_with_options(parse_src, &ParseOptions::strict());
    let parse_rich =
        parse_out.render_diagnostics_with("parse.qasm", parse_src, &RenderOptions::rich());
    assert!(parse_rich.contains("error[Q2P001]"));
    assert!(parse_rich.contains("--> parse.qasm:1:1"));

    let inc_src = "OPENQASM 2.0;\nqreg q[1];\n";
    let inc_out = parse_include_with_options(inc_src, &ParseOptions::strict());
    assert!(
        inc_out
            .render_diagnostics("part.inc", inc_src)
            .contains("error[Q2P004]")
    );

    let mut sources = SourceMap::new();
    let root_src = "OPENQASM 2.0;\ninclude \"missing.inc\";\n";
    let root_id = sources.add_file("exp.qasm", root_src).unwrap();
    let parsed_exp = qasmkit_qasm2::parse_in_source(root_id, root_src, &ParseOptions::strict());
    let exp_out = expand(
        "exp.qasm",
        &parsed_exp.program,
        &mut sources,
        &NoopIncludeResolver,
        &ParseOptions::strict(),
        &ExpandOptions::strict(),
    );
    assert!(
        exp_out
            .render_diagnostics(&sources)
            .contains("error[Q2I001]")
    );

    let sem_src = "OPENQASM 2.0;\nqreg q[2];\nCX q[0], q[0];\n";
    let mut sem_sources = SourceMap::new();
    let sem_root = sem_sources.add_file("sem.qasm", sem_src).unwrap();
    let sem_parsed = qasmkit_qasm2::parse_in_source(sem_root, sem_src, &ParseOptions::strict());
    let sem_out = analyze_program(
        sem_parsed.program.version.as_ref(),
        &sem_parsed.program.statements,
        &SemanticOptions::strict(),
    );
    let sem_rich = sem_out.render_diagnostics_with(&sem_sources, &RenderOptions::rich());
    assert!(sem_rich.contains("error[Q2S014]"), "{sem_rich}");
    assert!(sem_rich.contains("3 | CX q[0], q[0];"), "{sem_rich}");

    // One-shot FullAnalyzeOutput and FullAnalyzeParts with grouped rich & terminal presets.
    let full_src = "\
OPENQASM 2.0;
qreg q[2];
CX q[0], q[0];
qreg q[3];
";
    let full_out = analyze("full.qasm", full_src);
    let plain = full_out.render_diagnostics();
    let rich = full_out.render_diagnostics_with(&RenderOptions::rich().with_summary(true));
    let term = full_out.render_diagnostics_with(&RenderOptions::terminal());
    assert!(plain.contains("error[Q2S014]"), "{plain}");
    assert!(plain.contains("error[Q2S002]"), "{plain}");
    assert!(rich.ends_with("\nerror: 2 errors emitted\n"), "{rich}");
    assert!(term.contains("\x1b[1;31m"), "{term}");

    let parts = full_out.into_parts();
    assert_eq!(parts.render_diagnostics(), plain);
    assert_eq!(
        parts.render_diagnostics_with(&RenderOptions::rich().with_summary(true)),
        rich
    );
}

#[test]
fn broadened_public_accessors_deref_and_lazy_barrier_qubits() {
    use qasmkit_qasm2::{
        Argument, CustomGateSig, ExpandedOp, Ident, IntLiteral, Program, Qubit, RealLiteral,
        ResolvedOp, ResolvedProgram,
    };

    // Exercise top-level AST constructors and Argument::name.
    let reg_arg = Argument::reg("q");
    assert_eq!(reg_arg.name().name, "q");
    assert_eq!(Ident::new("x", Span::DUMMY).name, "x");
    assert_eq!(IntLiteral::new("7", Span::DUMMY).raw, "7");
    assert_eq!(RealLiteral::new("1.5", Span::DUMMY).raw, "1.5");
    assert!(
        Program::new(None, Vec::new(), Span::DUMMY)
            .statements
            .is_empty()
    );

    let opts = AnalyzeOptions::relaxed().with_semantic(
        SemanticOptions::relaxed().with_custom_gates(vec![CustomGateSig::new("iswap", 0, 2)]),
    );
    let src = "\
qreg z[0];
qreg a[2];
qreg b[3];
creg c[4];
gate g(theta) x { U(theta, 0, 0) x; }
opaque opq x;
barrier;
barrier z, b[2], a;
g(pi) a[0];
";
    let out = analyze_with_options("acc.qasm", src, &NoopIncludeResolver, &opts);
    let verified = out.verified().expect("valid program");

    // Deref + AsRef allow calling ResolvedProgram methods directly on VerifiedProgram.
    let resolved_ref: &ResolvedProgram = verified.as_ref();
    assert_eq!(verified.total_qubits(), 5);
    assert_eq!(verified.total_clbits(), 4);
    assert_eq!(resolved_ref.qreg_by_name("b").map(|r| r.size()), Some(3));
    assert_eq!(verified.qreg_by_name("missing"), None);
    assert_eq!(verified.creg_by_name("c").map(|r| r.id().as_u32()), Some(0));
    assert_eq!(verified.creg_by_name("missing"), None);

    let custom_gate = verified.gate_by_name("iswap").unwrap();
    assert!(custom_gate.is_custom_builtin());
    assert!(!custom_gate.is_user());
    assert!(!custom_gate.is_opaque());
    let user_gate = verified.gate_by_name("g").unwrap();
    assert!(user_gate.is_user());
    let opaque_gate = verified.gate_by_name("opq").unwrap();
    assert!(opaque_gate.is_opaque());
    assert_eq!(verified.gate_by_name("missing"), None);

    // Lazy iter_barrier_qubits covers DeclaredPrefix and Explicit mixes, skipping zero-len regs.
    let a_id = verified.qreg_by_name("a").unwrap().id();
    let b_id = verified.qreg_by_name("b").unwrap().id();
    if let ResolvedOp::Barrier { targets, .. } = &verified.operations()[0] {
        let qubits: Vec<Qubit> = verified.iter_barrier_qubits(targets).collect();
        assert_eq!(
            qubits,
            vec![
                Qubit {
                    reg: a_id,
                    index: 0
                },
                Qubit {
                    reg: a_id,
                    index: 1
                },
                Qubit {
                    reg: b_id,
                    index: 0
                },
                Qubit {
                    reg: b_id,
                    index: 1
                },
                Qubit {
                    reg: b_id,
                    index: 2
                },
            ]
        );
    } else {
        panic!("expected first barrier");
    }
    if let ResolvedOp::Barrier { targets, .. } = &verified.operations()[1] {
        let qubits: Vec<Qubit> = verified.iter_barrier_qubits(targets).collect();
        assert_eq!(
            qubits,
            vec![
                Qubit {
                    reg: b_id,
                    index: 2
                },
                Qubit {
                    reg: a_id,
                    index: 0
                },
                Qubit {
                    reg: a_id,
                    index: 1
                },
            ]
        );
    } else {
        panic!("expected second barrier");
    }

    // ExpandedOp::span returns the originating op span.
    let call_op = &verified.operations()[2];
    let group = verified.collect_expanded(call_op, 10).unwrap();
    assert_eq!(group.ops.len(), 1);
    assert_eq!(group.ops[0].span(), call_op.span());
    assert!(matches!(group.ops[0], ExpandedOp::GateCall { .. }));

    // Zero-allocation lazy barrier iteration handles usize::MAX-wide registers safely.
    let huge_src = format!("OPENQASM 2.0;\nqreg big[{}];\nbarrier big;\n", usize::MAX);
    let huge_out = analyze("huge.qasm", &huge_src);
    let huge_verified = huge_out.verified().expect("valid huge register");
    assert_eq!(huge_verified.total_qubits(), usize::MAX);
    let mut iter = huge_verified
        .iter_expanded(&huge_verified.operations()[0])
        .ops;
    assert_eq!(iter.try_next(usize::MAX).unwrap_err().required, usize::MAX);
    assert_eq!(iter.len(), 1);
    let small = analyze("small", "qreg q[2]; barrier q; reset q;");
    let program = small.verified().unwrap();
    let mut iter = program.iter_expanded(&program.operations()[0]).ops;
    assert_eq!(iter.try_next(1).unwrap_err().required, 2);
    assert_eq!(iter.len(), 1);
    assert!(
        matches!(iter.try_next(2), Ok(Some(ExpandedOp::Barrier { qubits, .. })) if qubits.len() == 2)
    );
    assert!(iter.try_next(0).unwrap().is_none());
    let mut reset = program.iter_expanded(&program.operations()[1]).ops;
    assert!(matches!(
        reset.try_next(0),
        Ok(Some(ExpandedOp::Reset { .. }))
    ));
    assert_eq!(reset.len(), 1);
    if let ResolvedOp::Barrier { targets, .. } = &huge_verified.operations()[0] {
        let first_three: Vec<usize> = huge_verified
            .iter_barrier_qubits(targets)
            .take(3)
            .map(|q| q.index)
            .collect();
        assert_eq!(first_three, [0, 1, 2]);
    } else {
        panic!("expected huge barrier");
    }
}
