use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, GateTarget::Standard, IrBuilder, Param, StandardGate::*};
use qasmkit_sim::{
    CompileOptions, OutputKind, Precision, ResourceLimits, RunOptions, SamplingAlgorithm, Simulator,
};

const SP: Span = Span::DUMMY;

fn simulator(precision: Precision, threads: usize, bytes: u64) -> Simulator {
    let mut options = CompileOptions::default();
    options.precision = precision;
    options.split_components = true;
    let mut limits = ResourceLimits::default();
    limits.max_threads = threads;
    limits.max_bytes = bytes;
    Simulator::new(options, limits)
}

fn run_options() -> RunOptions {
    let mut run = RunOptions::default();
    run.shots = 1031; // Leave an uneven final batch for two or four workers.
    run.seed = 42;
    run.memory = true;
    run
}

fn check_threads(threads: usize) {
    assert!((1..=2).contains(&threads));
    if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 2) {
        assert_eq!(threads, 2);
    }
}

#[test]
fn low_and_high_targets_match_serial_evolution_in_both_precisions() {
    assert_eq!(CompileOptions::default().precision, Precision::Double);
    assert_eq!(ResourceLimits::default().max_threads, 1);
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 18, SP).unwrap();
    let [lo, mid, a, z, hi] = [0, 9, 14, 16, 17].map(|i| b.qubit(reg, i, SP).unwrap());
    // Populate both halves and multiple disjoint low-bit groups before mixing.
    for target in [mid, hi, lo] {
        b.entry().gate(Standard(H), vec![], &[target], SP).unwrap();
    }
    for (a, z) in [(hi, lo), (lo, hi)] {
        b.entry()
            .gate(Standard(Rz), vec![Param::Float(0.43)], &[a], SP)
            .unwrap()
            .gate(Standard(Cx), vec![], &[mid, z], SP)
            .unwrap()
            .gate(Standard(Rx), vec![Param::Float(-1.23)], &[a], SP)
            .unwrap()
            .gate(Standard(Ry), vec![Param::Float(0.71)], &[z], SP)
            .unwrap();
    }
    b.entry()
        .gate(Standard(Cx), vec![], &[hi, a], SP)
        .unwrap()
        .gate(Standard(Ccx), vec![], &[a, hi, z], SP)
        .unwrap()
        .gate(Standard(Cswap), vec![], &[lo, z, a], SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let serial = Simulator::default();
    let parallel = simulator(Precision::Double, 2, 1 << 28);
    let double = parallel.compile(&ir, OutputKind::Statevector).unwrap();
    let single = simulator(Precision::Single, 4, 1 << 28)
        .compile(&ir, OutputKind::Statevector)
        .unwrap();
    for (plan, precision, size) in [
        (&double, Precision::Double, 16),
        (&single, Precision::Single, 8),
    ] {
        let e = parallel.estimate_resources(plan).unwrap();
        assert_eq!(e.precision, precision);
        assert_eq!(e.state_bytes, size << 18);
        assert_eq!(e.output_bytes, e.state_bytes);
        assert_eq!(e.limits.max_threads, 2);
        check_threads(e.threads);
        let one = serial.estimate_resources(plan).unwrap();
        assert_eq!(one.threads, 1);
        assert_eq!(e.peak_bytes, one.peak_bytes + e.worker_bytes);
        let tight = simulator(precision, 2, one.peak_bytes);
        let fallback = tight.estimate_resources(plan).unwrap();
        fallback.check().unwrap();
        assert_eq!(fallback.threads, 1);
        assert_eq!(fallback.worker_bytes, 0);
    }
    assert!(parallel.evolve(&single).is_err());
    assert!(parallel.evolve_single(&double).is_err());
    assert!(
        simulator(Precision::Single, 0, 1 << 28)
            .evolve_single(&single)
            .is_err()
    );
    let reference = serial.evolve(&double).unwrap();
    let actual = parallel.evolve(&double).unwrap();
    let small = serial.evolve_single(&single).unwrap();
    let threaded = parallel.evolve_single(&single).unwrap();
    assert_eq!(small.amplitudes().len(), 1 << 18);
    assert_eq!(threaded.amplitudes(), small.amplitudes());
    assert_eq!(actual.amplitudes(), reference.amplitudes());
    assert!((threaded.norm_squared() - 1.).abs() < 2e-6);
    for (a, b) in threaded.amplitudes().iter().zip(reference.amplitudes()) {
        assert!((f64::from(a.re) - b.re).abs() < 1e-6);
        assert!((f64::from(a.im) - b.im).abs() < 1e-6);
    }
}

#[test]
fn static_components_preserve_independent_bell_pairs() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 4, SP).unwrap();
    let c = b.add_bit_reg("c", 4, SP).unwrap();
    for i in [0, 2] {
        let a = b.qubit(reg, i, SP).unwrap();
        let z = b.qubit(reg, i + 1, SP).unwrap();
        b.entry()
            .gate(Standard(H), vec![], &[a], SP)
            .unwrap()
            .gate(Standard(Cx), vec![], &[a, z], SP)
            .unwrap()
            .measure(a, Some(ClbitRef::new(c, i)), SP)
            .unwrap()
            .measure(z, Some(ClbitRef::new(c, i + 1)), SP)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = simulator(Precision::Single, 4, 1 << 26);
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let run = run_options();
    let e = sim.estimate_run_resources(&plan, &run).unwrap();
    assert_eq!(e.state_bytes, 4 * 8);
    let result = sim.run(&plan, &run).unwrap();
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Components);
    assert_eq!(result.metadata.precision, Precision::Single);
    assert_eq!(result.metadata.threads, 1);
    assert_eq!(result.counts.len(), 4);
    for (key, count) in result.counts {
        assert!(matches!(key.words(), [0] | [3] | [12] | [15]));
        assert!(count.abs_diff(258) < 70);
    }
}

#[test]
fn wide_trajectories_preserve_shot_order_and_fall_back_at_serial_peak() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 8, SP).unwrap();
    let q = b.qubit(reg, 0, SP).unwrap();
    let r = b.qubit(reg, 7, SP).unwrap();
    let c = b.add_bit_reg("c", 129, SP).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .measure(q, Some(ClbitRef::new(c, 128)), SP)
        .unwrap()
        .reset(q, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[r], SP)
        .unwrap()
        .measure(r, Some(ClbitRef::new(c, 0)), SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let run = run_options();
    for precision in [Precision::Single, Precision::Double] {
        let compiler = simulator(precision, 2, 1 << 28);
        let plan = compiler.compile(&ir, OutputKind::Samples).unwrap();
        let serial = Simulator::default();
        let parallel = simulator(precision, 4, 1 << 28);
        let one = serial.estimate_run_resources(&plan, &run).unwrap();
        let many = parallel.estimate_run_resources(&plan, &run).unwrap();
        assert_eq!(many.limits.max_threads, 2);
        check_threads(many.threads);
        assert_eq!(one.threads, 1);
        assert_eq!(one.worker_bytes, 0);
        assert!(
            many.worker_bytes
                >= (many.threads as u64 - 1) * (one.state_bytes + one.classical_bytes)
        );
        assert_eq!(many.peak_bytes, one.peak_bytes + many.worker_bytes);
        let expected = serial.run(&plan, &run).unwrap();
        let result = parallel.run(&plan, &run).unwrap();
        assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Trajectory);
        assert_eq!(result.metadata.precision, precision);
        assert_eq!(result.metadata.threads, many.threads);
        assert_eq!(result.counts.len(), 4);
        for (key, _) in &result.counts {
            assert!(matches!(key.words(), [0 | 1, 0, 0 | 1]));
        }
        assert_eq!(result.memory.as_ref().unwrap().len(), run.shots as usize);
        assert_eq!(result.memory, expected.memory);
        assert_eq!(result.counts, expected.counts);
        let mut compact = run;
        compact.memory = false;
        let counts = parallel.run(&plan, &compact).unwrap();
        assert!(counts.memory.is_none());
        assert_eq!(counts.counts, expected.counts);
        let tight = simulator(precision, 4, one.peak_bytes);
        assert_eq!(tight.run(&plan, &run).unwrap(), expected);
        let short = simulator(precision, 4, one.peak_bytes - 1);
        assert!(
            short
                .estimate_run_resources(&plan, &run)
                .unwrap()
                .check()
                .is_err()
        );
        assert!(short.run(&plan, &run).is_err());
    }
}

#[test]
fn single_precision_validates_inputs_and_widens_before_squaring() {
    use qasmkit_sim::{Complex32, Statevector, Statevector32};

    let mut limits = ResourceLimits::default();
    limits.max_bytes = 16;
    assert!(Statevector32::zero_with_limits(1, limits).is_ok());
    assert!(Statevector::zero_with_limits(1, limits).is_err());
    for bad in [f32::NAN, f32::INFINITY, 0.25] {
        assert!(Statevector32::from_amplitudes(vec![Complex32::new(bad, 0.)]).is_err());
    }

    let tiny = 1e-25_f32;
    let state =
        Statevector32::from_amplitudes(vec![Complex32::ONE, Complex32::new(0., tiny)]).unwrap();
    assert_eq!(
        state.probability(1).unwrap(),
        f64::from(tiny) * f64::from(tiny)
    );
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let state = Statevector32::from_amplitudes(vec![Complex32::new(h, 0.); 2]).unwrap();
    assert_eq!(state.norm_squared(), 2. * f64::from(h) * f64::from(h));
}

#[test]
fn static_readout_reuses_worker_space_and_preserves_shots() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 17, SP).unwrap();
    let q = b.qubit(reg, 16, SP).unwrap();
    let c = b.add_bit("c", SP).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .gate(Standard(Ry), vec![Param::Float(0.23)], &[q], SP)
        .unwrap()
        .measure_var(q, c, SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut options = CompileOptions::default();
    options.precision = Precision::Single;
    let mut limits = ResourceLimits::default();
    limits.max_threads = 2;
    let sim = Simulator::new(options, limits);
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let run = run_options();
    let serial = Simulator::default();
    let base = serial.estimate_run_resources(&plan, &run).unwrap();
    let tight = simulator(Precision::Double, 2, base.peak_bytes);
    let e = tight.estimate_run_resources(&plan, &run).unwrap();
    assert_eq!(e.peak_bytes, base.peak_bytes);
    check_threads(e.threads);
    let expected = serial.run(&plan, &run).unwrap();
    let actual = tight.run(&plan, &run).unwrap();
    assert_eq!(actual.metadata.precision, Precision::Single);
    assert_eq!(actual.metadata.execution_width, 17);
    assert_eq!(actual.metadata.threads, e.threads);
    assert_eq!(actual.memory, expected.memory);
    assert_eq!(actual.counts, expected.counts);
    assert!(
        simulator(Precision::Single, 0, base.peak_bytes)
            .run(&plan, &run)
            .is_err()
    );
}

#[test]
fn full_state_degrades_to_one_thread_before_rejecting_memory() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 17, SP).unwrap();
    let q = b.qubit(reg, 0, SP).unwrap();
    b.entry().gate(Standard(X), vec![], &[q], SP).unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let plan = simulator(Precision::Single, 4, 1 << 27)
        .compile(&ir, OutputKind::Statevector)
        .unwrap();
    let bytes = Simulator::default()
        .estimate_resources(&plan)
        .unwrap()
        .peak_bytes;
    let tight = simulator(Precision::Single, 4, bytes);
    let e = tight.estimate_resources(&plan).unwrap();
    assert_eq!((e.threads, e.worker_bytes), (1, 0));
    assert_eq!(
        tight.evolve_single(&plan).unwrap().probability(1).unwrap(),
        1.
    );
    assert!(
        simulator(Precision::Single, 4, bytes - 1)
            .evolve_single(&plan)
            .is_err()
    );
}
