use qasmkit_common::Span;
use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
use qasmkit_sim::{
    CompileOptions, Complex, Complex32, OutputKind, Pauli, PauliTerm, Precision, ResourceLimits,
    SimError, Simulator, Statevector, Statevector32,
};

fn matrix(op: Pauli) -> [[Complex; 2]; 2] {
    let z = Complex::ZERO;
    let o = Complex::ONE;
    match op {
        Pauli::I => [[o, z], [z, o]],
        Pauli::X => [[z, o], [o, z]],
        Pauli::Y => [[z, Complex::new(0., -1.)], [Complex::new(0., 1.), z]],
        Pauli::Z => [[o, z], [z, Complex::new(-1., 0.)]],
    }
}

#[test]
fn all_three_qubit_products_match_dense_tensor_product() {
    let mut data: Vec<_> = (0..8)
        .map(|i| Complex::new((i as f64).cos(), (i * i) as f64 - 10.))
        .collect();
    let norm = data.iter().map(|a| a.norm_squared()).sum::<f64>().sqrt();
    for a in &mut data {
        a.re /= norm;
        a.im /= norm;
    }
    let state = Statevector::from_amplitudes(data.clone()).unwrap();
    let ops = [Pauli::I, Pauli::X, Pauli::Y, Pauli::Z];
    for id in 0usize..64 {
        let factors: Vec<_> = (0..3)
            .rev()
            .map(|q| (q, ops[(id >> (2 * q)) & 3]))
            .collect();
        let mut expected = Complex::ZERO;
        for (r, a) in data.iter().enumerate() {
            for (c, b) in data.iter().enumerate() {
                let mut element = Complex::ONE;
                for &(q, op) in &factors {
                    element = element * matrix(op)[(r >> q) & 1][(c >> q) & 1];
                }
                expected = expected + Complex::new(a.re, -a.im) * element * *b;
            }
        }
        let result = state
            .expectation(&[PauliTerm::new(-0.75, factors)])
            .unwrap();
        assert!((result + 0.75 * expected.re).abs() < 1e-14, "{id}");
    }
    assert_eq!(state.amplitudes(), data);
}

#[test]
fn single_precision_widens_before_products() {
    let x = std::f32::consts::FRAC_1_SQRT_2;
    let state =
        Statevector32::from_amplitudes(vec![Complex32::new(x, 0.), Complex32::new(0., x)]).unwrap();
    assert_eq!(
        state
            .expectation(&[PauliTerm::new(1., vec![(0, Pauli::Y)])])
            .unwrap(),
        2. * f64::from(x).powi(2)
    );
}

#[test]
fn invalid_terms_and_empty_products() {
    let state = Statevector::zero(1).unwrap();
    for term in [
        PauliTerm::new(0., vec![(usize::MAX, Pauli::X)]),
        PauliTerm::new(1., vec![(0, Pauli::I), (0, Pauli::Z)]),
        PauliTerm::new(f64::NAN, vec![]),
        PauliTerm::new(f64::INFINITY, vec![]),
    ] {
        assert!(matches!(
            state.expectation(&[term]),
            Err(SimError::Invalid(_))
        ));
    }
    let empty = Statevector::zero(0).unwrap();
    assert_eq!(empty.expectation(&[]).unwrap(), 0.);
    assert_eq!(
        empty.expectation(&[PauliTerm::new(-2., vec![])]).unwrap(),
        -2.
    );
    assert!(matches!(
        empty.expectation(&vec![PauliTerm::new(f64::MAX, vec![]); 2]),
        Err(SimError::Overflow)
    ));
}

#[test]
fn plan_precision_and_combined_limits() {
    let mut b = IrBuilder::new();
    let s = Span::DUMMY;
    let reg = b.add_qreg("q", 2, s).unwrap();
    let q = b.qubit(reg, 1, s).unwrap();
    b.entry()
        .gate(GateTarget::Standard(StandardGate::H), vec![], &[q], s)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let terms = [
        PauliTerm::new(2., vec![(1, Pauli::X)]),
        PauliTerm::new(-0.25, vec![(0, Pauli::Z)]),
    ];
    for precision in [Precision::Single, Precision::Double] {
        let mut options = CompileOptions::default();
        options.precision = precision;
        let compiler = Simulator::new(options, Default::default());
        let plan = compiler.compile(&ir, OutputKind::Statevector).unwrap();
        let estimate = compiler
            .estimate_expectation_resources(&plan, &terms)
            .unwrap();
        assert_eq!(estimate.output_bytes, 8);
        let mut limits = ResourceLimits::default();
        limits.max_output_bytes = 8;
        limits.max_execution_work = estimate.execution_work;
        let run = |limits| Simulator::new(Default::default(), limits).expectation(&plan, &terms);
        assert!((run(limits).unwrap() - 1.75).abs() < 1e-6);
        limits.max_execution_work -= 1;
        assert!(matches!(
            run(limits),
            Err(SimError::Limit {
                resource: "execution work",
                ..
            })
        ));
        limits.max_execution_work += 1;
        limits.max_output_bytes -= 1;
        assert!(matches!(
            run(limits),
            Err(SimError::Limit {
                resource: "output bytes",
                ..
            })
        ));
        let samples = compiler.compile(&ir, OutputKind::Samples).unwrap();
        assert!(matches!(
            compiler.expectation(&samples, &terms),
            Err(SimError::Invalid(_))
        ));
    }
}

#[test]
fn direct_state_charges_each_term() {
    let mut limits = ResourceLimits::default();
    limits.max_execution_work = 5;
    let state = Statevector::zero_with_limits(1, limits).unwrap();
    let terms = vec![PauliTerm::new(1., vec![(0, Pauli::Z)]); 2];
    assert_eq!(state.expectation(&terms[..1]).unwrap(), 1.);
    assert!(matches!(
        state.expectation(&terms),
        Err(SimError::Limit {
            resource: "execution work",
            required: 6,
            ..
        })
    ));
}

#[test]
fn batch_preserves_order_and_enforces_combined_limits() {
    let mut limits = ResourceLimits::default();
    limits.max_threads = 4;
    let sim = Simulator::new(Default::default(), limits);
    let plan = |gate| {
        let mut b = IrBuilder::new();
        let s = Span::DUMMY;
        let reg = b.add_qreg("q", 2, s).unwrap();
        let q = b.qubit(reg, 0, s).unwrap();
        b.entry()
            .gate(GateTarget::Standard(gate), vec![], &[q], s)
            .unwrap();
        sim.compile(
            &b.build_verified(&Default::default()).unwrap(),
            OutputKind::Statevector,
        )
        .unwrap()
    };
    let x = plan(StandardGate::X);
    let z = plan(StandardGate::Z);
    let terms = [PauliTerm::new(1., vec![(0, Pauli::Z)])];
    let plans = [&x, &z, &z, &x];
    let expected = vec![-1., 1., 1., -1.];
    assert_eq!(sim.expectation_batch(&plans, &terms).unwrap(), expected);
    assert!(sim.expectation_batch(&[], &terms).unwrap().is_empty());
    let mut work = 0;
    let mut peak = 0;
    for p in plans {
        let e = sim.estimate_expectation_resources(p, &terms).unwrap();
        work += e.execution_work;
        peak = peak.max(e.peak_bytes);
    }
    limits.max_bytes = peak + 32;
    limits.max_output_bytes = 32;
    limits.max_execution_work = work;
    let run = |limits| Simulator::new(Default::default(), limits).expectation_batch(&plans, &terms);
    assert_eq!(run(limits).unwrap(), expected);
    limits.max_bytes -= 1;
    assert!(matches!(
        run(limits),
        Err(SimError::Limit {
            resource: "peak bytes",
            ..
        })
    ));
    limits.max_bytes += 1;
    limits.max_output_bytes -= 1;
    assert!(matches!(
        run(limits),
        Err(SimError::Limit {
            resource: "output bytes",
            ..
        })
    ));
    limits.max_output_bytes += 1;
    limits.max_execution_work -= 1;
    assert!(matches!(
        run(limits),
        Err(SimError::Limit {
            resource: "execution work",
            ..
        })
    ));
}

#[test]
fn reduction_without_gates_honors_both_thread_limits() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 17, Span::DUMMY).unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let terms = [PauliTerm::new(-1., vec![(16, Pauli::Z)])];
    let mut limits = ResourceLimits::default();
    limits.max_threads = 4;
    let parallel = Simulator::new(Default::default(), limits);
    let serial = Simulator::default();
    let plan = parallel.compile(&ir, OutputKind::Statevector).unwrap();
    let capped = serial.compile(&ir, OutputKind::Statevector).unwrap();
    let estimate = parallel
        .estimate_expectation_resources(&plan, &terms)
        .unwrap();
    assert_eq!(
        estimate.threads,
        if cfg!(target_family = "wasm") {
            1
        } else {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(2)
        }
    );
    assert_eq!(estimate.worker_bytes, 0);
    for (sim, plan) in [(&serial, &plan), (&parallel, &capped)] {
        assert_eq!(
            sim.estimate_expectation_resources(plan, &terms)
                .unwrap()
                .threads,
            1
        );
    }
    assert_eq!(parallel.expectation(&plan, &terms).unwrap(), -1.);
    assert!(matches!(
        parallel.expectation_batch(&[&plan], &[PauliTerm::new(1., vec![(17, Pauli::Z)])]),
        Err(SimError::Invalid(_))
    ));
}

#[test]
fn empty_batch_validates_limits_and_term_structure() {
    let sim = Simulator::default();
    for term in [
        PauliTerm::new(f64::NAN, vec![]),
        PauliTerm::new(f64::INFINITY, vec![]),
        PauliTerm::new(1., vec![(1, Pauli::I), (1, Pauli::Z)]),
        PauliTerm::new(1., vec![(usize::MAX, Pauli::X)]),
    ] {
        assert!(matches!(
            sim.expectation_batch(&[], &[term]),
            Err(SimError::Invalid(_))
        ));
    }
    let mut limits = ResourceLimits::default();
    limits.max_threads = 0;
    let sim = Simulator::new(Default::default(), limits);
    assert!(matches!(
        sim.expectation_batch(&[], &[]),
        Err(SimError::Limit {
            resource: "threads",
            ..
        })
    ));
}

#[test]
fn batch_uses_each_plans_precision() {
    let mut b = IrBuilder::new();
    let s = Span::DUMMY;
    let reg = b.add_qreg("q", 1, s).unwrap();
    let q = b.qubit(reg, 0, s).unwrap();
    b.entry()
        .gate(GateTarget::Standard(StandardGate::H), vec![], &[q], s)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut limits = ResourceLimits::default();
    limits.max_threads = 4;
    let sim = Simulator::new(Default::default(), limits);
    let compile = |precision| {
        let mut options = CompileOptions::default();
        options.precision = precision;
        Simulator::new(options, limits)
            .compile(&ir, OutputKind::Statevector)
            .unwrap()
    };
    let single = compile(Precision::Single);
    let double = compile(Precision::Double);
    let terms = [PauliTerm::new(1., vec![(0, Pauli::X)])];
    let x = sim.expectation(&single, &terms).unwrap();
    let y = sim.expectation(&double, &terms).unwrap();
    assert_ne!(x, y);
    assert_eq!(
        sim.expectation_batch(&[&double, &single, &double], &terms)
            .unwrap(),
        [y, x, y]
    );
}

#[test]
fn batch_checks_aggregate_work_before_terms_and_uses_narrowest_width() {
    let sim = Simulator::default();
    let make = |width| {
        let mut b = IrBuilder::new();
        b.add_qreg("q", width, Span::DUMMY).unwrap();
        sim.compile(
            &b.build_verified(&Default::default()).unwrap(),
            OutputKind::Statevector,
        )
        .unwrap()
    };
    let (a, b) = (make(2), make(1));
    let terms = [PauliTerm::new(1., vec![(1, Pauli::X)])];
    let mut limits = ResourceLimits::default();
    limits.max_execution_work = 1;
    let tight = Simulator::new(Default::default(), limits);
    for plans in [[&a, &b], [&b, &a]] {
        assert!(matches!(
            tight.expectation_batch(&plans, &terms),
            Err(SimError::Limit {
                resource: "execution work",
                ..
            })
        ));
        assert!(matches!(
            sim.expectation_batch(&plans, &terms),
            Err(SimError::Invalid(_))
        ));
    }
}
