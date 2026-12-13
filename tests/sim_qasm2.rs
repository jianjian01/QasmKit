use qasmkit::common::NoopIncludeResolver;
use qasmkit::qasm2::{
    self, AnalyzeOptions, Qelib1, StdlibRecognition, ToIrOptions, UGateConvention,
};
use qasmkit_sim::{CompileOptions, OutputKind, ParameterSlot, Pauli, PauliTerm, Simulator};
use std::f64::consts::{FRAC_1_SQRT_2, PI};

#[test]
fn qelib_bell_pair_preserves_euler_phase_with_and_without_recognition() {
    let source = r#"OPENQASM 2.0;
        include "qelib1.inc";
        qreg q[3];
        h q[2];
        cx q[2],q[0];
        rz(pi/3) q[0];"#;
    let simulator = Simulator::default();
    for library in [Qelib1::Spec, Qelib1::QiskitLegacy] {
        let input = qasm2::analyze_with_options(
            "bell.qasm",
            source,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict().with_qelib1(library),
        )
        .into_verified()
        .unwrap();
        // h and rz are U(pi/2,0,pi) and U(0,0,pi/3) in both libraries.
        for (convention, phase) in [
            (UGateConvention::Qiskit, 0.),
            (UGateConvention::SpecSu2, -2. * PI / 3.),
        ] {
            for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1] {
                let mut options = ToIrOptions::default();
                options.u_convention = convention;
                options.recognize_stdlib = recognition;
                let ir = input.to_ir(&options).unwrap();
                let plan = simulator.compile(&ir, OutputKind::Statevector).unwrap();
                let state = simulator.evolve(&plan).unwrap();
                assert_eq!(state.amplitudes().len(), 8);
                for (index, actual) in state.amplitudes().iter().enumerate() {
                    let scale = if matches!(index, 0 | 5) {
                        FRAC_1_SQRT_2
                    } else {
                        0.
                    };
                    let angle = if index == 5 { phase + PI / 3. } else { phase };
                    assert!(
                        (actual.re - scale * angle.cos()).abs() <= 1e-12
                            && (actual.im - scale * angle.sin()).abs() <= 1e-12,
                        "{library:?} {convention:?} {recognition:?} index {index}: {actual:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn user_gate_named_h_keeps_its_body() {
    let input = qasm2::analyze(
        "custom.qasm",
        "OPENQASM 2.0; gate h a { U(pi,0,0) a; } qreg q[1]; h q[0];",
    )
    .into_verified()
    .unwrap();
    let mut options = ToIrOptions::default();
    options.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    let ir = input.to_ir(&options).unwrap();
    let simulator = Simulator::default();
    let plan = simulator.compile(&ir, OutputKind::Statevector).unwrap();
    let state = simulator.evolve(&plan).unwrap();
    let [a, b] = state.amplitudes() else {
        panic!("expected one qubit")
    };
    assert!(a.re.hypot(a.im) <= 1e-12);
    assert!((b.re - 1.).hypot(b.im) <= 1e-12);
}

#[test]
fn samples_inlined_user_gate_with_classical_feedback() {
    let source = "OPENQASM 2.0;
        gate flip a { U(pi,0,pi) a; }
        gate pair a,b { flip a; CX a,b; }
        qreg q[3]; qreg idle[1]; creg c[3];
        pair q[2],q[0];
        measure q -> c;";
    let sim = Simulator::default();
    let lower = |src: &str| {
        qasm2::analyze("pair.qasm", src)
            .into_verified()
            .unwrap()
            .to_ir(&ToIrOptions::default())
            .unwrap()
    };
    let pair = lower(source);
    let result = sim.sample(&pair, &Default::default()).unwrap();
    for compress in [false, true] {
        for split in [false, true] {
            let mut opts = CompileOptions::default();
            opts.compress_qubits = compress;
            opts.split_components = split;
            let stabilizer = Simulator::new(opts, Default::default());
            let plan = stabilizer
                .compile(&pair, OutputKind::StabilizerSamples)
                .unwrap();
            assert_eq!(plan.execution_width(), if compress { 3 } else { 4 });
            assert_eq!(
                stabilizer.run(&plan, &Default::default()).unwrap().counts,
                result.counts
            );
        }
    }
    assert_eq!(result.counts.len(), 1);
    assert_eq!(result.counts[0].0.to_string(), "101");
    assert_eq!(result.counts[0].1, 1);
    assert!(result.memory.is_none());

    let feedback = format!("{source} if(c==5) flip q[1]; measure q[1] -> c[1];");
    let ir = lower(&feedback);
    let result = sim.sample(&ir, &Default::default()).unwrap();
    assert_eq!(result.counts.len(), 1);
    assert_eq!(result.counts[0].0.to_string(), "111");
    assert_eq!(
        result.metadata.algorithm,
        qasmkit_sim::SamplingAlgorithm::Trajectory
    );
    assert!(matches!(
        sim.compile(&ir, OutputKind::Statevector),
        Err(qasmkit_sim::SimError::Unsupported { .. })
    ));
}

#[test]
fn zero_width_condition_is_independent_of_register_offset() {
    let sim = Simulator::default();
    for registers in ["creg c[0]; creg out[2];", "creg out[2]; creg c[0];"] {
        let source = format!(
            "OPENQASM 2.0; qreg q[2]; {registers}
            if(c==0) U(pi,0,pi) q[0];
            if(c==1) U(pi,0,pi) q[1];
            measure q -> out;"
        );
        let ir = qasm2::analyze("empty.qasm", &source)
            .into_verified()
            .unwrap()
            .to_ir(&ToIrOptions::default())
            .unwrap();
        for kind in [OutputKind::Samples, OutputKind::StabilizerSamples] {
            let plan = sim.compile(&ir, kind).unwrap();
            let result = sim.run(&plan, &Default::default()).unwrap();
            assert_eq!(result.counts[0].0.to_string(), "01");
        }
    }
}

#[test]
fn lowered_rotation_can_be_rebound_for_expectation() {
    let ir = qasm2::analyze("rotation.qasm", "OPENQASM 2.0; qreg q[1]; U(0,0,0) q[0];")
        .into_verified()
        .unwrap()
        .to_ir(&Default::default())
        .unwrap();
    let sim = Simulator::default();
    let mut sweep = sim
        .compile_parameterized(&ir, OutputKind::Statevector)
        .unwrap();
    let slot = ParameterSlot::Gate {
        block: ir.entry(),
        operation: 0,
        parameter: 0,
    };
    let terms = [PauliTerm::new(1., vec![(0, Pauli::Z)])];
    for (theta, expected) in [(PI, -1.), (PI / 2., 0.), (0., 1.)] {
        let plan = sweep.bind(&[(slot, theta)]).unwrap();
        assert!((sim.expectation(plan, &terms).unwrap() - expected).abs() < 1e-12);
    }
}
