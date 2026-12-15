use std::f64::consts::{FRAC_PI_2, PI};

use qasmkit_wasm::core::frontend::{
    AnalyzeOptions, ConvertOptions, EmitOptionsData, LowerOptions, analyze, normalize,
    qasm2_to_qasm3, qasm3_to_qasm2,
};
use qasmkit_wasm::core::ir::{
    CircuitBuilder, InlineBasisKind, InlineOptionsData, ModifierData, ToQasm2Options,
    ToQasm3Options,
};
use qasmkit_wasm::core::sim::{
    OutputKindValue, PauliKind, PauliTermInput, SampleAlgorithmRequest, SimResourceLimits,
    SimRunOptions, Simulator, Statevector, Statevector32,
};
use qasmkit_wasm::core::{ErrorPhase, InputLimits, VersionKind};

#[test]
fn emit_normalize_and_cross_dialect_conversion() {
    let messy_q2 = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh   q[0];\ncx q[0],q[1];\n";
    let norm = normalize(
        messy_q2,
        &AnalyzeOptions::default(),
        &EmitOptionsData::default(),
    )
    .expect("normalize qasm2");
    assert!(norm.contains("OPENQASM 2.0;"));
    assert!(norm.contains("include \"qelib1.inc\";"));
    assert!(norm.contains("cx q[0], q[1];"));

    let mut res = analyze(messy_q2, &AnalyzeOptions::default()).expect("analyze qasm2");
    let prog = res.take_program().expect("program");
    let emitted = prog.emit(&EmitOptionsData::default()).expect("emit qasm2");
    assert!(emitted.starts_with("OPENQASM 2.0;"));

    let q3_src = qasm2_to_qasm3(messy_q2, &ConvertOptions::default()).expect("qasm2->qasm3");
    assert!(q3_src.starts_with("OPENQASM 3.0;"));
    assert!(q3_src.contains("qubit[2] q;"));

    let q2_roundtrip = qasm3_to_qasm2(&q3_src, &ConvertOptions::default()).expect("qasm3->qasm2");
    assert!(q2_roundtrip.starts_with("OPENQASM 2.0;"));
    assert!(q2_roundtrip.contains("qreg q[2];"));
}

#[test]
fn inline_gates_and_circuit_builder_with_modifiers() {
    let src = r#"
OPENQASM 2.0;
include "qelib1.inc";
gate bell a, b { h a; cx a, b; }
qreg q[2];
bell q[0], q[1];
"#;
    let mut res = analyze(src, &AnalyzeOptions::default()).unwrap();
    let prog = res.take_program().unwrap();
    let circuit = prog.to_ir(&LowerOptions::default()).unwrap();
    assert_eq!(circuit.stats(None).unwrap().num_gate_defs, 1);

    let inlined = circuit
        .inline_gates(&InlineOptionsData {
            basis: InlineBasisKind::UniversalUCx,
            ..Default::default()
        })
        .unwrap();
    let stats = inlined.stats(None).unwrap();
    assert_eq!(stats.num_gate_defs, 0);
    assert!(stats.two_qubit_gates >= 1);

    // Programmatic CircuitBuilder with modifiers and sourceless diagnostics
    let mut b = CircuitBuilder::new();
    let qreg = b.add_qreg("q", 2).unwrap();
    let q0 = b.qubit(qreg, 0).unwrap();
    let q1 = b.qubit(qreg, 1).unwrap();
    let c = b.add_bit_reg("c", 2).unwrap();
    b.gate("h", &[], &[q0], &[]).unwrap();
    b.gate("x", &[], &[q1], &[ModifierData::Ctrl(vec![q0])])
        .unwrap();
    b.barrier(Some(&[q0, q1])).unwrap();
    b.measure(q0, Some(c), Some(0)).unwrap();
    b.measure(q1, Some(c), Some(1)).unwrap();

    let built = b.build(None).unwrap();
    assert_eq!(built.num_qubits(), 2);
    assert_eq!(built.num_clbits(), 2);

    // Calling build a second time fails cleanly
    let err = b.build(None).err().expect("second build must fail");
    assert_eq!(err.phase, ErrorPhase::InvalidInput);

    // Lifting built circuit to QASM3 & QASM2
    let q3_text = built
        .to_qasm3(&ToQasm3Options {
            version: Some(VersionKind::Qasm31),
            input: Some(qasmkit_wasm::core::ir::LiftInputKind::ResetToZero),
            ..Default::default()
        })
        .unwrap();
    assert!(q3_text.starts_with("OPENQASM 3.1;"));

    // Lifting directly to QASM2 rejects gate_modifiers with sourceless diagnostic degradation
    let lift_err = built
        .to_qasm2(&ToQasm2Options::default())
        .expect_err("modifiers cannot lift directly to QASM2");
    assert_eq!(lift_err.phase, ErrorPhase::Lift);
    assert_eq!(lift_err.diagnostics[0].code.as_deref(), Some("LQ2101"));
    assert!(lift_err.rendered.contains("LQ2101"));

    // After decomposing modifiers via inline_gates(UniversalUCx), lifting to QASM2 succeeds
    let decomposed = built
        .inline_gates(&InlineOptionsData {
            basis: InlineBasisKind::UniversalUCx,
            ..Default::default()
        })
        .unwrap();
    let q2_text = decomposed.to_qasm2(&ToQasm2Options::default()).unwrap();
    assert!(q2_text.starts_with("OPENQASM 2.0;"));

    // Sampling built Bell circuit yields only 00 and 11
    let sim = Simulator::new(None, None).unwrap();
    let sample = sim
        .sample(
            &built,
            SimRunOptions {
                shots: 256,
                seed: 7,
                memory: false,
            },
            SampleAlgorithmRequest::Auto,
        )
        .unwrap();
    assert!(
        sample
            .counts
            .iter()
            .all(|(bits, _)| bits == "00" || bits == "11")
    );
}

#[test]
fn simulator_estimates_batch_and_parameterized_sweep() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[1] q;
ry(0.0) q[0];
"#;
    let mut res = analyze(src, &AnalyzeOptions::default()).unwrap();
    let prog = res.take_program().unwrap();
    let circuit = prog
        .to_ir(&LowerOptions {
            allow_uninitialized: Some(true),
            ..Default::default()
        })
        .unwrap();

    let sim = Simulator::new(None, None).unwrap();
    let plan = sim.compile(&circuit, OutputKindValue::Statevector).unwrap();
    let est = sim.estimate_resources(&plan).unwrap();
    assert!(est.within_limits);
    assert_eq!(est.state_bytes, 32);

    // Batch expectation on two circuits: |0> and |1>
    let mut b1 = CircuitBuilder::new();
    let r1 = b1.add_qreg("q", 1).unwrap();
    let q0 = b1.qubit(r1, 0).unwrap();
    b1.gate("x", &[], &[q0], &[]).unwrap();
    let c1 = b1.build(None).unwrap();
    let plan_one = sim.compile(&c1, OutputKindValue::Statevector).unwrap();
    let z0 = [PauliTermInput {
        coeff: 1.0,
        ops: vec![(0, PauliKind::Z)],
    }];
    let batch = sim.expectation_batch(&[&plan, &plan_one], &z0).unwrap();
    assert!((batch[0] - 1.0).abs() < 1e-12);
    assert!((batch[1] + 1.0).abs() < 1e-12);

    // Parameterized plan & sweep
    let mut pplan = sim
        .compile_parameterized(&circuit, OutputKindValue::Statevector)
        .unwrap();
    assert_eq!(pplan.num_parameters(), 1);
    let swept = sim
        .sweep_expectation(&mut pplan, &[0.0, FRAC_PI_2, PI], &z0)
        .unwrap();
    assert_eq!(swept.len(), 3);
    assert!((swept[0] - 1.0).abs() < 1e-12);
    assert!(swept[1].abs() < 1e-12);
    assert!((swept[2] + 1.0).abs() < 1e-12);
}

#[test]
fn statevector_double_and_single_precision_with_budgets() {
    let mut sv = Statevector::zero(2, None).unwrap();
    sv.apply("h", &[], &[0]).unwrap();
    sv.apply("cx", &[], &[0, 1]).unwrap();
    let zz = [PauliTermInput {
        coeff: 1.0,
        ops: vec![(0, PauliKind::Z), (1, PauliKind::Z)],
    }];
    assert!((sv.expectation(&zz).unwrap() - 1.0).abs() < 1e-12);

    let amps = sv.amplitudes_interleaved().unwrap();
    assert_eq!(amps.len(), 8);
    let mut dst_amps = vec![0.0f64; 8];
    assert_eq!(sv.write_amplitudes_into(&mut dst_amps).unwrap(), 8);
    assert_eq!(amps, dst_amps);

    let mut dst_probs = vec![0.0f64; 4];
    assert_eq!(sv.write_probabilities_into(&mut dst_probs).unwrap(), 4);
    assert!((dst_probs[0] - 0.5).abs() < 1e-12);
    assert!((dst_probs[3] - 0.5).abs() < 1e-12);

    // Threshold out of [0, 1) must fail cleanly
    let bad = sv.measure(0, 1.0).expect_err("threshold 1.0 must fail");
    assert_eq!(bad.phase, ErrorPhase::InvalidInput);

    // Sampling without mutating state
    let samples = sv
        .sample(
            &[0, 1],
            SimRunOptions {
                shots: 64,
                seed: 123,
                memory: true,
            },
        )
        .unwrap();
    assert_eq!(samples.memory.as_ref().unwrap().len(), 64);

    // Projective collapse
    let outcome = sv.measure(0, 0.0).unwrap();
    assert!(!outcome);
    assert!((sv.probability(0).unwrap() - 1.0).abs() < 1e-12);

    // Single precision & output budget enforcement
    let tight = SimResourceLimits {
        max_output_bytes: Some(16),
        ..Default::default()
    };
    let mut sv32 = Statevector32::zero(1, Some(&tight)).unwrap();
    sv32.apply("h", &[], &[0]).unwrap();
    assert_eq!(sv32.amplitudes_interleaved().unwrap().len(), 4);

    // 2 qubits f32 needs 32 bytes for amplitudes -> exceeds 16 byte output limit
    let sv32_fail = Statevector32::zero(2, Some(&tight)).err().unwrap();
    assert_eq!(sv32_fail.phase, ErrorPhase::Budget);
}

#[test]
fn review_regressions_version_conflict_diag_cap_phases_and_budgets() {
    // P0-3: QASM3 explicit version conflicting with source header must fail
    let conflict = analyze(
        "OPENQASM 3.1;\nqubit[1] q;\n",
        &AnalyzeOptions {
            version: Some(VersionKind::Qasm30),
            ..Default::default()
        },
    )
    .err()
    .expect("header conflict must fail");
    assert_eq!(conflict.phase, ErrorPhase::InvalidInput);

    // P0-3: QASM3 header 3.1 detected accurately
    let res31 = analyze("OPENQASM 3.1;\nqubit[1] q;\n", &AnalyzeOptions::default()).unwrap();
    assert_eq!(res31.version(), Some(VersionKind::Qasm31));
    assert!(res31.ok());

    // P0-4: QASM3 max_diagnostics must honor configured limits above 100 and below 100
    let mut many_errors = String::from("OPENQASM 3.1;\nqubit[1] q;\n");
    for _ in 0..150 {
        many_errors.push_str("bogus_gate q[0];\n");
    }
    let res_high = analyze(
        &many_errors,
        &AnalyzeOptions {
            limits: qasmkit_wasm::core::InputLimits {
                max_diagnostics: 200,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!res_high.ok());
    assert_eq!(res_high.diagnostics().len(), 150);
    assert!(!res_high.diagnostics_truncated());

    let res_low = analyze(
        &many_errors,
        &AnalyzeOptions {
            limits: qasmkit_wasm::core::InputLimits {
                max_diagnostics: 10,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(res_low.diagnostics().len(), 10);
    assert!(res_low.diagnostics_truncated());

    // P1-5: qasm2_to_qasm3 distinguishes parse vs semantic phase
    let parse_err = qasm2_to_qasm3("OPENQASM 2.0;\nqreg q[2]\n", &ConvertOptions::default())
        .err()
        .unwrap();
    assert_eq!(parse_err.phase, ErrorPhase::Parse);

    let sem_err = qasm2_to_qasm3(
        "OPENQASM 2.0;\nqreg q[1];\nunknown_gate q[0];\n",
        &ConvertOptions::default(),
    )
    .err()
    .unwrap();
    assert_eq!(sem_err.phase, ErrorPhase::Semantic);

    // P1-5 & P1-6: QASM2 to_ir honors max_ops/max_work and maps budget errors to Budget phase
    let mut res2 = analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh q[0];\ncx q[0], q[1];\n",
        &AnalyzeOptions::default(),
    )
    .unwrap();
    let prog2 = res2.take_program().unwrap();
    let q2_budget = prog2
        .to_ir(&LowerOptions {
            max_work: Some(1),
            ..Default::default()
        })
        .err()
        .expect("QASM2 max_work=1 must fail");
    assert_eq!(q2_budget.phase, ErrorPhase::Budget);

    let q2_uninit = prog2
        .to_ir(&LowerOptions {
            allow_uninitialized: Some(false),
            ..Default::default()
        })
        .err()
        .expect("QASM2 allow_uninitialized=false must fail");
    assert_eq!(q2_uninit.phase, ErrorPhase::InvalidInput);

    // P1-5: QASM3 to_ir, to_qasm2, to_qasm3 budget errors map to Budget phase
    let circuit = prog2.to_ir(&LowerOptions::default()).unwrap();
    let lift2_budget = circuit
        .to_qasm2(&ToQasm2Options {
            max_work: Some(1),
            ..Default::default()
        })
        .err()
        .unwrap();
    assert_eq!(lift2_budget.phase, ErrorPhase::Budget);

    let lift3_budget = circuit
        .to_qasm3(&ToQasm3Options {
            max_work: Some(1),
            ..Default::default()
        })
        .err()
        .unwrap();
    assert_eq!(lift3_budget.phase, ErrorPhase::Budget);

    let mut res3 = analyze(
        "OPENQASM 3.1;\ninclude \"stdgates.inc\";\nqubit[2] q;\nreset q;\nh q[0];\ncx q[0], q[1];\n",
        &AnalyzeOptions::default(),
    )
    .unwrap();
    let prog3 = res3.take_program().unwrap();
    let q3_budget = prog3
        .to_ir(&LowerOptions {
            max_work: Some(1),
            ..Default::default()
        })
        .err()
        .unwrap();
    assert_eq!(q3_budget.phase, ErrorPhase::Budget);

    // P1-7: normalize rejects unsupported include-expansion EmitOptions
    let norm_err = normalize(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[1] q;\nh q[0];\n",
        &AnalyzeOptions::default(),
        &EmitOptionsData {
            preserve_stdlib_include: Some(false),
            ..Default::default()
        },
    )
    .expect_err("normalize must reject preserve_stdlib_include=false");
    assert_eq!(norm_err.phase, ErrorPhase::InvalidInput);

    // P1-9: sweep_expectation enforces cumulative execution work budget
    let mut param_res = analyze(
        "OPENQASM 3.1;\ninclude \"stdgates.inc\";\nqubit[1] q;\nry(0.5) q[0];\n",
        &AnalyzeOptions::default(),
    )
    .unwrap();
    let param_circ = param_res
        .take_program()
        .unwrap()
        .to_ir(&LowerOptions {
            allow_uninitialized: Some(true),
            ..Default::default()
        })
        .unwrap();
    let tight_sim = Simulator::new(
        None,
        Some(&SimResourceLimits {
            max_execution_work: Some(16),
            ..Default::default()
        }),
    )
    .unwrap();
    let mut pplan = tight_sim
        .compile_parameterized(&param_circ, OutputKindValue::Statevector)
        .unwrap();
    let z0 = [PauliTermInput {
        coeff: 1.0,
        ops: vec![(0, PauliKind::Z)],
    }];
    // Single expectation succeeds, but 100-set sweep exceeds cumulative work budget (16)
    assert!(tight_sim.expectation_parameterized(&pplan, &z0).is_ok());
    let sweep_err = tight_sim
        .sweep_expectation(&mut pplan, &vec![0.1; 100], &z0)
        .expect_err("cumulative sweep work must exceed budget");
    assert_eq!(sweep_err.phase, ErrorPhase::Budget);
}

#[test]
fn qasm2_normalize_enforces_diagnostic_limit_and_convert_preserves_phase() {
    // QASM 2 normalize bounds parser diagnostics instead of collecting unbounded errors.
    let mut bad_q2 = String::from("OPENQASM 2.0;\n");
    for _ in 0..500 {
        bad_q2.push_str("@@@ ;\n");
    }

    let capped = normalize(
        &bad_q2,
        &AnalyzeOptions {
            limits: InputLimits {
                max_diagnostics: 2,
                ..Default::default()
            },
            ..Default::default()
        },
        &EmitOptionsData::default(),
    )
    .expect_err("invalid QASM 2 must fail normalize");
    assert_eq!(capped.phase, ErrorPhase::Parse);
    assert_eq!(capped.diagnostics.len(), 2);
    assert!(capped.diagnostics_truncated);

    let zero_cap = normalize(
        &bad_q2,
        &AnalyzeOptions {
            limits: InputLimits {
                max_diagnostics: 0,
                ..Default::default()
            },
            ..Default::default()
        },
        &EmitOptionsData::default(),
    )
    .expect_err("invalid QASM 2 must fail normalize even with max_diagnostics=0");
    assert_eq!(zero_cap.phase, ErrorPhase::Parse);
    assert!(zero_cap.diagnostics.is_empty());
    assert!(zero_cap.diagnostics_truncated);

    // Cross-version conversion classifies error phase before diagnostic truncation.
    let q2_parse_err = qasm2_to_qasm3(
        "OPENQASM 2.0;\nqreg q[;\n",
        &ConvertOptions {
            analyze: AnalyzeOptions {
                limits: InputLimits {
                    max_diagnostics: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect_err("QASM 2 syntax error must fail qasm2_to_qasm3");
    assert_eq!(q2_parse_err.phase, ErrorPhase::Parse);
    assert!(q2_parse_err.diagnostics.is_empty());
    assert!(q2_parse_err.diagnostics_truncated);

    let q3_parse_err = qasm3_to_qasm2(
        "OPENQASM 3.0;\nqubit[ q;\n",
        &ConvertOptions {
            analyze: AnalyzeOptions {
                limits: InputLimits {
                    max_diagnostics: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect_err("QASM 3 syntax error must fail qasm3_to_qasm2");
    assert_eq!(q3_parse_err.phase, ErrorPhase::Parse);
    assert!(q3_parse_err.diagnostics.is_empty());
    assert!(q3_parse_err.diagnostics_truncated);

    let q2_sem_err = qasm2_to_qasm3(
        "OPENQASM 2.0;\nqreg q[1];\nh q[5];\n",
        &ConvertOptions {
            analyze: AnalyzeOptions {
                limits: InputLimits {
                    max_diagnostics: 0,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .expect_err("QASM 2 semantic error must fail qasm2_to_qasm3");
    assert_eq!(q2_sem_err.phase, ErrorPhase::Semantic);
    assert!(q2_sem_err.diagnostics.is_empty());
    assert!(q2_sem_err.diagnostics_truncated);
}
