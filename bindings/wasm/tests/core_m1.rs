//! Host-side integration tests for `qasmkit_wasm::core` (M1 vertical slice).

use qasmkit_wasm::core::frontend::{
    AnalyzeMode, AnalyzeOptions, LowerOptions, analyze, detect_version,
};
use qasmkit_wasm::core::ir::{DepthEstimateData, IrProfileKind};
use qasmkit_wasm::core::sim::{
    OutputKindValue, PauliKind, PauliTermInput, SampleAlgorithmRequest, SimResourceLimits,
    SimRunOptions, Simulator,
};
use qasmkit_wasm::core::{ErrorPhase, InputLimits, VersionKind};

#[test]
fn detect_version_skips_bom_and_comments() {
    assert_eq!(
        detect_version("\u{feff}// lead\n/* block */ OPENQASM 2.0;\nqreg q[1];"),
        Some(VersionKind::Qasm20)
    );
    assert_eq!(detect_version("OPENQASM 3;"), Some(VersionKind::Qasm30));
    assert_eq!(detect_version("OPENQASM 3.1;"), Some(VersionKind::Qasm31));
    assert_eq!(detect_version("qreg q[1];"), None);
}

#[test]
fn qasm2_bell_state_end_to_end() {
    let source = concat!(
        "OPENQASM 2.0;\n",
        "include \"qelib1.inc\";\n",
        "qreg q[2];\n",
        "creg c[2];\n",
        "h q[0];\n",
        "cx q[0], q[1];\n",
        "measure q[0] -> c[0];\n",
        "measure q[1] -> c[1];\n",
    );
    let mut analysis = analyze(source, &AnalyzeOptions::default()).unwrap();
    assert!(analysis.ok());
    assert_eq!(analysis.version(), Some(VersionKind::Qasm20));
    assert!(analysis.diagnostics().is_empty());
    assert!(!analysis.diagnostics_truncated());

    let program = analysis.take_program().expect("verified program");
    assert!(analysis.take_program().is_none());
    let circuit = program.to_ir(&LowerOptions::default()).unwrap();

    assert_eq!(circuit.num_qubits(), 2);
    assert_eq!(circuit.num_clbits(), 2);
    assert_eq!(circuit.profile(), IrProfileKind::Static);
    assert_eq!(circuit.requirements(), vec!["measure"]);
    assert_eq!(circuit.qregs().len(), 1);
    assert_eq!(circuit.physical_qubit(0).unwrap(), None);
    assert!(circuit.physical_qubit(2).is_err());

    let stats = circuit.stats(None).unwrap();
    assert_eq!(stats.num_qubits, 2);
    assert_eq!(stats.num_clbits, 2);
    assert_eq!(stats.depth, DepthEstimateData::Exact(3));
    assert_eq!(stats.measure_count, 2);
    assert_eq!(stats.single_qubit_gates, 1);
    assert_eq!(stats.two_qubit_gates, 1);

    let sim = Simulator::new(None, None).unwrap();
    let sample = sim
        .sample(
            &circuit,
            SimRunOptions {
                shots: 256,
                seed: 42,
                memory: true,
            },
            SampleAlgorithmRequest::Auto,
        )
        .unwrap();
    assert_eq!(sample.layout.len(), 1);
    assert_eq!(sample.layout[0].name, "c");
    assert_eq!(sample.layout[0].width, 2);
    assert_eq!(sample.metadata.shots, 256);
    assert_eq!(sample.metadata.seed, 42);
    assert_eq!(sample.memory.as_ref().map(Vec::len), Some(256));
    let total: u64 = sample.counts.iter().map(|(_, c)| *c).sum();
    assert_eq!(total, 256);
    for (bits, _) in &sample.counts {
        assert!(
            bits == "00" || bits == "11",
            "unexpected Bell outcome {bits}"
        );
    }

    // Reproducibility with same seed
    let sample2 = sim
        .sample(
            &circuit,
            SimRunOptions {
                shots: 256,
                seed: 42,
                memory: false,
            },
            SampleAlgorithmRequest::Auto,
        )
        .unwrap();
    assert_eq!(sample.counts, sample2.counts);

    // Statevector expectation <Z0 Z1> = +1.0 for Bell state |Phi+>
    let sv_source = concat!(
        "OPENQASM 2.0;\n",
        "include \"qelib1.inc\";\n",
        "qreg q[2];\n",
        "h q[0];\n",
        "cx q[0], q[1];\n",
    );
    let mut sv_analysis = analyze(sv_source, &AnalyzeOptions::default()).unwrap();
    let sv_circuit = sv_analysis
        .take_program()
        .unwrap()
        .to_ir(&LowerOptions::default())
        .unwrap();
    let plan = sim
        .compile(&sv_circuit, OutputKindValue::Statevector)
        .unwrap();
    assert_eq!(plan.output_kind(), OutputKindValue::Statevector);
    assert_eq!(plan.num_qubits(), 2);
    assert_eq!(plan.num_clbits(), 0);
    let zz = sim
        .expectation(
            &plan,
            &[PauliTermInput {
                coeff: 1.0,
                ops: vec![(0, PauliKind::Z), (1, PauliKind::Z)],
            }],
        )
        .unwrap();
    assert!((zz - 1.0).abs() < 1e-12, "expected <ZZ>=1.0, got {zz}");
}

#[test]
fn qasm3_bell_with_allow_uninitialized_and_expectation() {
    let source = concat!(
        "OPENQASM 3.1;\n",
        "include \"stdgates.inc\";\n",
        "qubit[2] q;\n",
        "h q[0];\n",
        "cx q[0], q[1];\n",
    );
    let mut analysis = analyze(source, &AnalyzeOptions::default()).unwrap();
    assert!(analysis.ok());
    let program = analysis.take_program().unwrap();

    // Default lowering rejects uninitialized qubits with Q3C002
    let err = program.to_ir(&LowerOptions::default()).err().unwrap();
    assert_eq!(err.phase, ErrorPhase::Lower);
    assert_eq!(err.diagnostics[0].code.as_deref(), Some("Q3C002"));
    assert!(!err.rendered.is_empty());

    // Opting into allow_uninitialized succeeds
    let circuit = program
        .to_ir(&LowerOptions {
            allow_uninitialized: Some(true),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(circuit.profile(), IrProfileKind::PureUnitary);

    let sim = Simulator::new(None, None).unwrap();
    let plan = sim.compile(&circuit, OutputKindValue::Statevector).unwrap();
    let xx = sim
        .expectation(
            &plan,
            &[PauliTermInput {
                coeff: 1.0,
                ops: vec![(0, PauliKind::X), (1, PauliKind::X)],
            }],
        )
        .unwrap();
    assert!((xx - 1.0).abs() < 1e-12);
}

#[test]
fn utf16_diagnostics_and_virtual_includes_and_budgets() {
    // UTF-16 diagnostic position after emoji line
    let bad = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n// 😀 comment\nqreg q[1];\nh q[5];\n";
    let res = analyze(bad, &AnalyzeOptions::default()).unwrap();
    assert!(!res.ok());
    assert_eq!(res.diagnostics()[0].code.as_deref(), Some("Q2S007"));
    let span = res.diagnostics()[0].labels[0]
        .span
        .as_ref()
        .expect("resolved span");
    assert_eq!(span.start_utf16.line, 4);
    assert!(res.render_diagnostics(true).contains("Q2S007"));

    // Virtual include + source_id cycle detection
    let opts = AnalyzeOptions {
        version: Some(VersionKind::Qasm20),
        filename: Some("editor-buffer".to_string()),
        source_id: Some("dir/main.qasm".to_string()),
        mode: AnalyzeMode::Strict,
        includes: vec![(
            "dir/defs.inc".to_string(),
            "gate myx a { U(pi, 0, pi) a; }\n".to_string(),
        )],
        limits: InputLimits::default(),
    };
    let inc_src = "OPENQASM 2.0;\ninclude \"defs.inc\";\nqreg q[1];\ncreg c[1];\nmyx q[0];\nmeasure q[0] -> c[0];\n";
    let mut inc_res = analyze(inc_src, &opts).unwrap();
    assert!(inc_res.ok());
    let circuit = inc_res
        .take_program()
        .unwrap()
        .to_ir(&LowerOptions::default())
        .unwrap();
    let sim = Simulator::new(None, None).unwrap();
    let sample = sim
        .sample(
            &circuit,
            SimRunOptions {
                shots: 32,
                seed: 7,
                memory: false,
            },
            SampleAlgorithmRequest::Statevector,
        )
        .unwrap();
    assert_eq!(sample.counts, vec![("1".to_string(), 32)]);

    // Input byte budget enforcement
    let tight = AnalyzeOptions {
        limits: InputLimits {
            max_bytes: 8,
            ..Default::default()
        },
        ..Default::default()
    };
    let err = analyze("OPENQASM 2.0;\nqreg q[1];\n", &tight)
        .err()
        .unwrap();
    assert_eq!(err.phase, ErrorPhase::Budget);

    // Simulator budget enforcement
    let tiny_sim = Simulator::new(
        None,
        Some(&SimResourceLimits {
            max_shots: Some(10),
            ..Default::default()
        }),
    )
    .unwrap();
    let sim_err = tiny_sim
        .sample(
            &circuit,
            SimRunOptions {
                shots: 11,
                seed: 0,
                memory: false,
            },
            SampleAlgorithmRequest::Auto,
        )
        .unwrap_err();
    assert_eq!(sim_err.phase, ErrorPhase::Budget);
}
