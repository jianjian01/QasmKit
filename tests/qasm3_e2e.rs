//! End-to-end Q3-3 acceptance tests: feedback, simulation, phase/modifier
//! verification, initialization proofs, physical qubits, and 2 <-> 3 roundtrips.

use qasmkit::common::UnsignedInt;
use qasmkit::{ir, qasm2, qasm3};
use qasmkit_sim::{Complex, OutputKind, RunOptions, Simulator};
use std::f64::consts::FRAC_1_SQRT_2;

fn lower_default(src: &str) -> ir::VerifiedIr {
    let out = qasm3::analyze("main.qasm", src);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("analysis failed for:\n{src}\n{:?}", out.diagnostics));
    qasm3::to_ir(verified).unwrap_or_else(|e| panic!("to_ir failed for:\n{src}\n{e:?}"))
}

fn lower_zeroed(src: &str) -> ir::VerifiedIr {
    let out = qasm3::analyze("main.qasm", src);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("analysis failed for:\n{src}\n{:?}", out.diagnostics));
    let opts = qasm3::LowerOptions {
        assume_zeroed_qubits: true,
        ..Default::default()
    };
    qasm3::to_ir_with_options(verified, &opts)
        .unwrap_or_else(|e| panic!("to_ir failed for:\n{src}\n{e:?}"))
}

fn run_opts(shots: u64, seed: u64) -> RunOptions {
    let mut opts = RunOptions::default();
    opts.shots = shots;
    opts.seed = seed;
    opts
}

fn assert_amp(actual: Complex, re: f64, im: f64, ctx: &str) {
    assert!(
        (actual.re - re).abs() <= 1e-12 && (actual.im - im).abs() <= 1e-12,
        "{ctx}: expected ({re}, {im}), got ({}, {})",
        actual.re,
        actual.im
    );
}

#[test]
fn bell_feedback_baseline_matches_sim_and_roundtrips() {
    let src = r#"OPENQASM 3.0;
        include "stdgates.inc";
        gate pair a, b { h a; cx a, b; }
        qubit[2] q;
        bit[1] flag;
        bit[1] result;
        reset q;
        pair q[0], q[1];
        flag[0] = measure q[0];
        if (bool(flag)) { x q[1]; }
        result[0] = measure q[1];
    "#;
    let verified_ir = lower_default(src);
    let prog = verified_ir.program();

    // Assert condition lowered to Eq(Var(flag), UnsignedInt(1)) with else_block == None.
    let if_op = prog.blocks[prog.entry.index()]
        .ops
        .iter()
        .find(|op| matches!(op, ir::Op::If { .. }))
        .expect("expected Op::If");
    let ir::Op::If {
        condition,
        else_block,
        ..
    } = if_op
    else {
        unreachable!()
    };
    assert!(else_block.is_none());
    let ir::ExprNode::Binary {
        op: ir::BinaryOp::Eq,
        lhs,
        rhs,
        ..
    } = &prog.exprs[condition.index()]
    else {
        panic!("expected Eq condition");
    };
    assert!(matches!(prog.exprs[lhs.index()], ir::ExprNode::Var(v, _) if v.index() == 0));
    assert_eq!(
        prog.exprs[rhs.index()],
        ir::ExprNode::UnsignedInt(
            UnsignedInt::from_decimal_str("1").unwrap(),
            prog.exprs[rhs.index()].span()
        )
    );

    // Sample with fixed seed: deterministic, result is always 0, flag is ~50/50.
    let sim = Simulator::default();
    let sample_opts = run_opts(256, 42);
    let s1 = sim.sample(&verified_ir, &sample_opts).unwrap();
    let s2 = sim.sample(&verified_ir, &sample_opts).unwrap();
    assert_eq!(s1.counts, s2.counts);
    assert_eq!(s1.counts.len(), 2);
    for (outcome, count) in &s1.counts {
        let bits = outcome.to_string();
        assert!(bits == "00" || bits == "01", "unexpected outcome {bits}");
        assert!(*count > 80, "unexpected skew for {bits}: {count}");
    }

    // Roundtrip through from_ir -> analyze -> to_ir -> sim produces identical counts.
    let lifted = qasm3::from_ir(&verified_ir).unwrap();
    let round_ir = lower_default(&lifted);
    let s3 = sim.sample(&round_ir, &sample_opts).unwrap();
    assert_eq!(s1.counts, s3.counts);
}

#[test]
fn one_bit_and_two_bit_feedback_branch_rewrites() {
    let sim = Simulator::default();
    let opts = run_opts(16, 7);

    // 1-bit nested branch that re-measures flag inside the branch: outer condition evaluated once.
    for prepare_one in [false, true] {
        let prep = if prepare_one { "x q[0];" } else { "" };
        let src = format!(
            r#"OPENQASM 3.0;
            include "stdgates.inc";
            qubit[2] q;
            bit[1] flag;
            bit[1] out;
            reset q;
            {prep}
            flag[0] = measure q[0];
            if (bool(flag)) {{
                x q[0];
                flag[0] = measure q[0];
                if (flag == 0) {{ x q[1]; }}
            }} else {{
                x q[1];
            }}
            out[0] = measure q[1];
        "#
        );
        let ir = lower_default(&src);
        let res = sim.sample(&ir, &opts).unwrap();
        // Both paths flip q[1] to |1>, so out is always 1 and flag ends at 0!
        assert_eq!(res.counts.len(), 1);
        let (key, count) = res.counts.first().unwrap();
        assert_eq!(*count, 16);
        assert_eq!(key.to_string(), "10");
    }

    // 2-bit register non-zero test for values 0, 1, 2, 3 (no else -> swapped with empty then).
    for val in 0u8..4 {
        let mut prep = String::new();
        if val & 1 != 0 {
            prep.push_str("x q[0];");
        }
        if val & 2 != 0 {
            prep.push_str("x q[1];");
        }
        let src = format!(
            r#"OPENQASM 3.0;
            include "stdgates.inc";
            qubit[3] q;
            bit[2] reg;
            bit[1] out;
            reset q;
            {prep}
            reg = measure q[0:1];
            if (bool(reg)) {{ x q[2]; }}
            out[0] = measure q[2];
        "#
        );
        let ir = lower_default(&src);
        // IR has swapped branches (empty then, non-empty else), so QASM 2 export rejects it.
        assert!(qasm2::from_ir(&ir, &Default::default()).is_err());

        let res = sim.sample(&ir, &opts).unwrap();
        assert_eq!(res.counts.len(), 1);
        let (key, count) = res.counts.first().unwrap();
        assert_eq!(*count, 16);
        let expected_out = if val != 0 { "1" } else { "0" };
        let key_str = key.to_string();
        assert!(
            key_str.starts_with(expected_out),
            "val={val} expected out={expected_out}, got key={key_str}"
        );
    }
}

#[test]
fn initialization_proofs_enforce_reset_and_classical_writes() {
    // Missing reset -> Q3C002.
    let no_reset = "OPENQASM 3.0; include \"stdgates.inc\"; qubit q; x q;";
    let out = qasm3::analyze("a.qasm", no_reset);
    let err = qasm3::to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));
    // Succeeds when caller guarantees zeroed qubits.
    assert!(lower_zeroed(no_reset).program().num_qubits == 1);

    // Reset on only one branch -> Q3C002.
    let one_branch = r#"OPENQASM 3.0;
        qubit[2] q;
        bit[1] c;
        reset q[0];
        c[0] = measure q[0];
        if (bool(c)) { reset q[1]; }
    "#;
    let out = qasm3::analyze("b.qasm", one_branch);
    let err = qasm3::to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Reset on BOTH branches -> succeeds.
    let both_branches = r#"OPENQASM 3.0;
        qubit[2] q;
        bit[1] c;
        reset q[0];
        c[0] = measure q[0];
        if (bool(c)) { reset q[1]; } else { reset q[1]; }
    "#;
    let _ = lower_default(both_branches);

    // Partial classical write before reading whole register -> Q3C002.
    let partial_c = r#"OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        bit[2] c;
        reset q;
        c[0] = measure q[0];
        if (bool(c)) { x q[1]; }
    "#;
    let out = qasm3::analyze("c.qasm", partial_c);
    let err = qasm3::to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Uninitialized classical bit at exit -> Q3C002; explicit zero init succeeds.
    let uninit_exit = "OPENQASM 3.0; qubit q; bit[2] c; reset q;";
    let out = qasm3::analyze("d.qasm", uninit_exit);
    assert_eq!(
        qasm3::to_ir(out.verified().unwrap())
            .unwrap_err()
            .code
            .as_deref(),
        Some("Q3C002")
    );
    let zero_init = r#"OPENQASM 3.0; qubit q; bit[2] c = "00"; reset q;"#;
    let _ = lower_default(zero_init);

    // Lowering operation budget failure -> Q3R001.
    let out = qasm3::analyze("e.qasm", "OPENQASM 3.0; qubit[4] q; reset q;");
    let err = qasm3::to_ir_with_options(
        out.verified().unwrap(),
        &qasm3::LowerOptions {
            max_ops: 2,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3R001"));
}

#[test]
fn phase_and_modifier_counterexamples_match_exact_amplitudes() {
    let sim = Simulator::default();
    let evolve = |src: &str| {
        let ir = lower_zeroed(src);
        let plan = sim.compile(&ir, OutputKind::Statevector).unwrap();
        sim.evolve(&plan).unwrap()
    };

    // 1. U(2*pi, 0, 0) in QASM 3 is +I (NOT -I!).
    let st = evolve("OPENQASM 3.0; qubit q; U(2 * pi, 0, 0) q;");
    assert_amp(st.amplitudes()[0], 1.0, 0.0, "U(2*pi,0,0) |0>");
    assert_amp(st.amplitudes()[1], 0.0, 0.0, "U(2*pi,0,0) |1>");

    // 2. ctrl @ U(pi, 0, pi) a, b: on |10> applies iX -> i|11>.
    let st = evolve(
        r#"OPENQASM 3.0; include "stdgates.inc"; qubit[2] q; x q[0]; ctrl @ U(pi, 0, pi) q[0], q[1];"#,
    );
    assert_amp(st.amplitudes()[3], 0.0, 1.0, "ctrl @ U(pi,0,pi) |10>");

    // 3. ctrl @ gphase(pi/2) q: on |+> gives (|0> + i|1>) / sqrt(2).
    let st =
        evolve(r#"OPENQASM 3.0; include "stdgates.inc"; qubit q; h q; ctrl @ gphase(pi / 2) q;"#);
    assert_amp(st.amplitudes()[0], FRAC_1_SQRT_2, 0.0, "ctrl @ gphase |0>");
    assert_amp(st.amplitudes()[1], 0.0, FRAC_1_SQRT_2, "ctrl @ gphase |1>");

    // 4. negctrl @ x, inv @ s, pow(2) @ s.
    let st = evolve(
        r#"OPENQASM 3.0; include "stdgates.inc"; qubit[2] q; negctrl @ x q[0], q[1]; inv @ s q[1]; pow(2) @ s q[1];"#,
    );
    // |00> -> |01> (q[1]=1, index 2), then inv@s gives -i, pow(2)@s = Z gives -1 -> +i|01>.
    assert_amp(st.amplitudes()[2], 0.0, 1.0, "negctrl/inv/pow chain");

    // 5. 3.0 vs 3.1 cu(pi, 0, pi, 0) phase difference on |10>.
    let st30 = evolve(
        r#"OPENQASM 3.0; include "stdgates.inc"; qubit[2] q; x q[0]; cu(pi, 0, pi, 0) q[0], q[1];"#,
    );
    assert_amp(st30.amplitudes()[3], 1.0, 0.0, "3.0 cu(pi,0,pi,0) |10>");
    let st31 = evolve(
        r#"OPENQASM 3.1; include "stdgates.inc"; qubit[2] q; x q[0]; cu(pi, 0, pi, 0) q[0], q[1];"#,
    );
    assert_amp(st31.amplitudes()[3], 0.0, 1.0, "3.1 cu(pi,0,pi,0) |10>");

    // 6. Fractional power preserves modifier order in IR and is rejected by current sim.
    let ir_a =
        lower_zeroed(r#"OPENQASM 3.1; include "stdgates.inc"; qubit q; pow(0.5) @ inv @ x q;"#);
    let ir_b =
        lower_zeroed(r#"OPENQASM 3.1; include "stdgates.inc"; qubit q; inv @ pow(0.5) @ x q;"#);
    let mods_a = match &ir_a.program().blocks[ir_a.program().entry.index()].ops[0] {
        ir::Op::GateCall { modifiers, .. } => modifiers,
        _ => panic!("expected gate call"),
    };
    let mods_b = match &ir_b.program().blocks[ir_b.program().entry.index()].ops[0] {
        ir::Op::GateCall { modifiers, .. } => modifiers,
        _ => panic!("expected gate call"),
    };
    assert!(matches!(
        mods_a.as_slice(),
        [ir::Modifier::Pow(_), ir::Modifier::Inv]
    ));
    assert!(matches!(
        mods_b.as_slice(),
        [ir::Modifier::Inv, ir::Modifier::Pow(_)]
    ));
    assert!(sim.compile(&ir_a, OutputKind::Statevector).is_err());
}

#[test]
fn physical_qubits_preserve_sparse_bindings_and_reject_qasm2() {
    let src = r#"OPENQASM 3.1;
        include "stdgates.inc";
        qubit q;
        bit[1] c;
        reset q;
        reset $1000;
        x $1000;
        cx $1000, q;
        c[0] = measure q;
    "#;
    let verified_ir = lower_default(src);
    let prog = verified_ir.program();
    assert_eq!(prog.num_qubits, 2);
    assert_eq!(prog.hardware_qubits, vec![None, Some(1000)]);

    // QASM 2 export rejects hardware bindings.
    assert!(qasm2::from_ir(&verified_ir, &Default::default()).is_err());

    // Roundtrip through qasm3::from_ir preserves $1000 and control direction.
    let lifted = qasm3::from_ir_with_options(
        &verified_ir,
        &qasm3::LiftOptions {
            version: qasmkit::common::Version::new(3, 1),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(lifted.contains("$1000"));
    let round_ir = lower_default(&lifted);
    assert_eq!(round_ir.program().hardware_qubits, vec![None, Some(1000)]);

    // Sampling confirms $1000=1 flipped q to 1 -> c=1 always.
    let sim = Simulator::default();
    let res = sim.sample(&round_ir, &run_opts(8, 1)).unwrap();
    assert_eq!(res.counts.len(), 1);
    assert_eq!(res.counts[0].0.to_string(), "1");
    assert_eq!(res.counts[0].1, 8);
}

#[test]
fn qasm2_and_qasm3_bidirectional_subset_roundtrip() {
    let q2_src = r#"OPENQASM 2.0;
        include "qelib1.inc";
        qreg q[2];
        creg c[2];
        reset q[0];
        reset q[1];
        h q[0];
        CX q[0], q[1];
        measure q -> c;
    "#;
    let q2_ver = qasm2::analyze("bell2.qasm", q2_src)
        .into_verified()
        .unwrap();
    let mut to_ir_opts = qasm2::ToIrOptions::default();
    to_ir_opts.recognize_stdlib = qasm2::StdlibRecognition::VerifiedQelib1;
    let ir_from_2 = qasm2::to_ir(&q2_ver, &to_ir_opts).unwrap();

    // 2 -> IR -> 3: classical default zero becomes explicit in QASM 3.
    let q3_text = qasm3::from_ir(&ir_from_2).unwrap();
    assert!(q3_text.contains(r#"bit[2] v0 = "00";"#));
    let ir_from_3 = lower_default(&q3_text);

    // 3 -> IR -> 2: roundtrip back to QASM 2 with zero phase loss.
    let q2_lifted = qasm2::from_ir(&ir_from_3, &Default::default()).unwrap();
    let q2_text = qasm2::emit(&q2_lifted.into_program()).unwrap();
    let q2_back = qasm2::analyze("round2.qasm", &q2_text)
        .into_verified()
        .unwrap();
    let ir_back_2 = qasm2::to_ir(&q2_back, &to_ir_opts).unwrap();

    // Verify identical Bell distribution across all 3 IRs.
    let sim = Simulator::default();
    let sample_opts = run_opts(128, 99);
    let c1 = sim.sample(&ir_from_2, &sample_opts).unwrap().counts;
    let c2 = sim.sample(&ir_from_3, &sample_opts).unwrap().counts;
    let c3 = sim.sample(&ir_back_2, &sample_opts).unwrap().counts;
    assert_eq!(c1, c2);
    assert_eq!(c2, c3);
    assert_eq!(c1.len(), 2);
    let keys: Vec<String> = c1.iter().map(|(k, _)| k.to_string()).collect();
    assert!(keys.contains(&"00".to_string()) && keys.contains(&"11".to_string()));
}

#[test]
fn qasm3_1_switch_and_io_baseline_and_minimal_variants() {
    // §11.2 OpenQASM 3.1 switch + input/output baseline.
    let src31 = r#"OPENQASM 3.1;
input int[32] mode;
output bit result;
qubit q;
reset q;
switch (mode) {
  case 0, 2 { U(pi, 0, pi) q; }
  default { }
}
result = measure q;
"#;
    let out = qasm3::analyze("switch31.qasm", src31);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("expected 3.1 switch+io valid: {:?}", out.diagnostics));
    let emitted = qasm3::emit_resolved(verified, &qasm3::EmitOptions::default()).unwrap();
    let re = qasm3::analyze("re.qasm", &emitted);
    assert!(re.verified().is_some(), "{:?}", re.diagnostics);

    // IR lowering rejects unsupported input/output declaration with Q3C001.
    let err = qasm3::to_ir(verified).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    // Replacing header with 3.0 pinpoints version gate Q3V001.
    let src30 = src31.replacen("OPENQASM 3.1;", "OPENQASM 3.0;", 1);
    let out30 = qasm3::analyze("switch30.qasm", &src30);
    assert!(out30.verified().is_none());
    assert!(
        out30
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3V001")),
        "{:?}",
        out30.diagnostics
    );

    // Removing all cases/default from switch fails.
    let empty_switch = "OPENQASM 3.1;\nint[32] mode = 1;\nswitch (mode) { }\n";
    assert!(
        qasm3::analyze("empty_sw.qasm", empty_switch)
            .verified()
            .is_none()
    );

    // §11.2 minimal variants:
    // 1. `OPENQASM 3; int switch;` valid in 3.0, rejected in 3.1.
    assert!(
        qasm3::analyze("v30.qasm", "OPENQASM 3; int switch;")
            .verified()
            .is_some()
    );
    assert!(
        qasm3::analyze("v31.qasm", "OPENQASM 3.1; int switch;")
            .verified()
            .is_none()
    );

    // 2. `include "01"; bit[2] c = "01";` — former passes to resolver, latter is 2-bit literal.
    let mut resolver = qasmkit::common::MemoryIncludeResolver::new();
    resolver.insert("01", "const int[32] k = 1;");
    let inc_out = qasm3::analyze_with_options(
        "inc01.qasm",
        "OPENQASM 3.0;\ninclude \"01\";\nbit[2] c = \"01\";\n",
        &resolver,
        &qasm3::AnalyzeOptions::default(),
    );
    assert!(inc_out.verified().is_some(), "{:?}", inc_out.diagnostics);

    // 3. Non-const runtime int cannot size a qubit register even when initializer is known.
    let non_const_q = qasm3::analyze("nc.qasm", "OPENQASM 3.0; int n = 2; qubit[n] q;");
    assert!(non_const_q.verified().is_none());

    // 4. Scalar bit vs 1-qubit register shape mismatch; indexing q[0] succeeds.
    assert!(
        qasm3::analyze(
            "shape_bad.qasm",
            "OPENQASM 3.0; qubit[1] q; bit b; b = measure q;"
        )
        .verified()
        .is_none()
    );
    assert!(
        qasm3::analyze(
            "shape_ok.qasm",
            "OPENQASM 3.0; qubit[1] q; bit b; b = measure q[0];"
        )
        .verified()
        .is_some()
    );

    // 5. Multibyte UTF-8 identifier, CRLF, and every valid UTF-8 prefix never panic.
    let unicode_crlf = "OPENQASM 3.0;\r\nqubit ψ;\r\nreset ψ;\r\nU(pi, 0, pi) ψ;\r\n";
    let uni = qasm3::analyze("uni.qasm", unicode_crlf);
    assert!(uni.verified().is_some(), "{:?}", uni.diagnostics);
    for (idx, _) in unicode_crlf.char_indices() {
        let prefix = &unicode_crlf[..idx];
        let _ = qasm3::analyze("prefix.qasm", prefix);
    }
}

#[test]
fn qasm2_to_qasm3_preserves_u_gate_convention_amplitudes() {
    // U(0, 2*pi, 0) in Qiskit convention is +I on |0>, while SpecSu2 adds exp(-i*pi) = -I.
    let q2_src = "OPENQASM 2.0;\nqreg q[1];\nU(0, 2*pi, 0) q[0];\n";
    let q2_ver = qasm2::analyze("u2pi.qasm", q2_src).into_verified().unwrap();
    let sim = Simulator::default();

    for (conv, expected_re) in [
        (qasm2::UGateConvention::Qiskit, 1.0),
        (qasm2::UGateConvention::SpecSu2, -1.0),
    ] {
        let mut to_ir_opts = qasm2::ToIrOptions::default();
        to_ir_opts.u_convention = conv;
        let ir2 = qasm2::to_ir(&q2_ver, &to_ir_opts).unwrap();
        let st2 = sim
            .evolve(&sim.compile(&ir2, OutputKind::Statevector).unwrap())
            .unwrap();
        assert_amp(st2.amplitudes()[0], expected_re, 0.0, "qasm2 direct");

        let q3_text = qasm3::from_ir_with_options(
            &ir2,
            &qasm3::LiftOptions {
                input: qasm3::LiftInput::HostPrepared,
                ..Default::default()
            },
        )
        .unwrap();
        let ir3 = lower_zeroed(&q3_text);
        let st3 = sim
            .evolve(&sim.compile(&ir3, OutputKind::Statevector).unwrap())
            .unwrap();
        assert_amp(st3.amplitudes()[0], expected_re, 0.0, "qasm3 lifted");
    }
}

#[test]
fn qasm3_scale_and_budget_monotonicity_regression() {
    // Large static circuit (200 ops) compiles, lowers, and emits cleanly under default budgets.
    let mut big = String::from(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[4] q;\nbit[4] c;\nreset q;\n",
    );
    for i in 0..200 {
        let a = i % 4;
        let b = (i + 1) % 4;
        big.push_str(&format!("h q[{a}];\ncx q[{a}], q[{b}];\n"));
    }
    big.push_str("c = measure q;\n");

    let out = qasm3::analyze("big.qasm", &big);
    let verified = out.verified().expect("large circuit should verify");
    let ir = qasm3::to_ir(verified).expect("large circuit should lower");
    let stats = ir::analyze_stats(&ir, &Default::default()).unwrap();
    assert_eq!(stats.num_qubits, 4);
    assert_eq!(stats.measure_count, 4);

    // Budget monotonicity: lowering with max_ops smaller than required fails with Q3R001,
    // and never panics at 0 or usize::MAX.
    for tight in [0usize, 1, 10] {
        let err = qasm3::to_ir_with_options(
            verified,
            &qasm3::LowerOptions {
                max_ops: tight,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code.as_deref(), Some("Q3R001"));
    }
    let ok_max = qasm3::to_ir_with_options(
        verified,
        &qasm3::LowerOptions {
            max_ops: usize::MAX,
            ..Default::default()
        },
    );
    assert!(ok_max.is_ok());
}
