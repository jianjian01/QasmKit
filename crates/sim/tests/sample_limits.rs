use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, GateTarget, IrBuilder, StandardGate, VerifiedIr};
use qasmkit_sim::{
    OutputKind, ResourceLimits, RunOptions, SamplingAlgorithm, SimError, Simulator, Statevector,
};
fn circuit(measurements: u32) -> VerifiedIr {
    let mut b = IrBuilder::new();
    let s = Span::DUMMY;
    let reg = b.add_qreg("q", 8, s).unwrap();
    let var = b.add_bit_reg("out", 70, s).unwrap();
    for i in 0..8 {
        let q = b.qubit(reg, i, s).unwrap();
        b.entry()
            .gate(GateTarget::Standard(StandardGate::H), vec![], &[q], s)
            .unwrap();
        if i < measurements {
            b.entry()
                .measure(q, Some(ClbitRef::new(var, i + 62)), s)
                .unwrap();
        }
    }
    b.build_verified(&Default::default()).unwrap()
}
fn simulator(limits: ResourceLimits) -> Simulator {
    Simulator::new(Default::default(), limits)
}
fn options(shots: u64) -> RunOptions {
    let mut opts = RunOptions::default();
    opts.shots = shots;
    opts.memory = true;
    opts.seed = 42;
    opts
}
#[test]
fn bounded_batches_restore_memory_order_and_charge_every_scan() {
    let sim = Simulator::default();
    let plan = sim.compile(&circuit(8), OutputKind::Samples).unwrap();
    let run = options(137);
    let e = sim.estimate_run_resources(&plan, &run).unwrap();
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::FullCdf));
    let expected = sim.run(&plan, &run).unwrap();
    let base = e.peak_bytes - e.measurement_bytes;
    let stride = (size_of::<(f64, usize)>() + size_of::<usize>()) as u64;
    let mut limits = e.limits;
    let mut work = 0;
    for batch_size in [17, 3, 1] {
        limits.max_bytes = base + stride * batch_size as u64;
        let small = simulator(limits);
        let estimate = small.estimate_run_resources(&plan, &run).unwrap();
        assert_eq!(
            estimate.algorithm,
            Some(SamplingAlgorithm::Sorted { batch_size })
        );
        assert_eq!(estimate.peak_bytes, limits.max_bytes);
        assert!(estimate.execution_work > work);
        work = estimate.execution_work;
        let result = small.run(&plan, &run).unwrap();
        assert_eq!(result.metadata.evolutions, 1);
        assert_eq!(result.metadata.algorithm, estimate.algorithm.unwrap());
        assert_eq!(result.memory, expected.memory);
        assert_eq!(result.counts, expected.counts);
    }
    limits.max_execution_work = work;
    simulator(limits).run(&plan, &run).unwrap();
    limits.max_execution_work -= 1;
    assert!(matches!(
        simulator(limits).run(&plan, &run),
        Err(SimError::Limit {
            resource: "execution work",
            ..
        })
    ));
    limits.max_bytes -= 1;
    assert!(matches!(
        simulator(limits).run(&plan, &run),
        Err(SimError::Limit {
            resource: "peak bytes",
            ..
        })
    ));
}

#[test]
fn limits_intersect_and_state_is_not_a_classical_output() {
    let ir = circuit(2);
    let mut run = options(17);
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let e = sim.estimate_run_resources(&plan, &run).unwrap();
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::MarginalCdf));
    assert_eq!(e.measurement_bytes, 32);
    assert!(e.output_bytes < e.state_bytes);
    assert_eq!(
        e.output_bytes,
        e.layout_bytes + e.counts_bytes + e.memory_bytes
    );
    assert_eq!(
        e.peak_bytes,
        e.plan_bytes + e.output_bytes + e.state_bytes + e.measurement_bytes + e.index_bytes
    );
    let mut limits = e.limits;
    limits.max_shots = run.shots;
    limits.max_output_bytes = e.output_bytes;
    limits.max_bytes = e.peak_bytes;
    limits.max_execution_work = e.execution_work;
    let tight = simulator(limits);
    let other = tight.compile(&ir, OutputKind::Samples).unwrap();
    for (executor, p) in [(&tight, &plan), (&sim, &other)] {
        assert_eq!(
            executor.estimate_run_resources(p, &run).unwrap().limits,
            limits
        );
        executor.run(p, &run).unwrap();
        assert!(matches!(
            executor.run(p, &options(18)),
            Err(SimError::Limit {
                resource: "shots",
                ..
            })
        ));
    }
    limits.max_output_bytes -= 1;
    assert!(matches!(
        simulator(limits).run(&plan, &run),
        Err(SimError::Limit {
            resource: "output bytes",
            ..
        })
    ));
    run.memory = false;
    let compact = simulator(limits)
        .estimate_run_resources(&plan, &run)
        .unwrap();
    assert_eq!(compact.memory_bytes, 0);
    assert_eq!(compact.output_bytes, e.output_bytes - e.memory_bytes);
    simulator(limits).run(&plan, &run).unwrap();
}

#[test]
fn request_types_constant_outputs_and_overflow() {
    let sim = Simulator::default();
    let ir = circuit(0);
    let full = sim.compile(&ir, OutputKind::Statevector).unwrap();
    let samples = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert!(sim.run(&full, &options(1)).is_err());
    assert!(sim.evolve(&samples).is_err());
    assert!(sim.run(&samples, &options(0)).is_err());
    assert!(sim.run(&samples, &options(u64::MAX)).is_err());
    let e = sim.estimate_resources(&samples).unwrap();
    assert_eq!(e.shots, 1);
    assert_eq!(e.state_bytes, 0);
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::Constant));
    assert_eq!(
        sim.run(&samples, &options(42)).unwrap().metadata.evolutions,
        0
    );
    let mut limits = e.limits;
    limits.max_shots = 0;
    simulator(limits).evolve(&full).unwrap();
    assert!(simulator(limits).run(&samples, &options(1)).is_err());
}

#[test]
fn direct_sample_is_ordered_non_destructive_and_checked() {
    let mut state = Statevector::zero(3).unwrap();
    state.apply(StandardGate::X, &[], &[2]).unwrap();
    let run = options(37);
    for (qubits, expected) in [(&[2, 0][..], "01"), (&[0, 2], "10"), (&[], "")] {
        let r = state.sample(qubits, &run).unwrap();
        assert_eq!(r.counts.len(), 1);
        assert_eq!(r.counts[0].0.to_string(), expected);
        assert_eq!(r.counts[0].1, 37);
        assert_eq!(r.metadata.evolutions, 0);
        assert!(r.layout.is_empty());
    }
    assert!(state.sample(&[0, 0], &run).is_err());
    assert!(state.sample(&[usize::MAX], &run).is_err());
    assert!(state.sample(&[2], &options(0)).is_err());
    assert_eq!(state.probability(4).unwrap(), 1.);
}

#[test]
fn constant_output_does_not_charge_unexecuted_gates() {
    let mut b = IrBuilder::new();
    let s = Span::DUMMY;
    let reg = b.add_qreg("q", usize::BITS - 6, s).unwrap();
    let q = b.qubit(reg, 0, s).unwrap();
    for _ in 0..64 {
        b.entry()
            .gate(GateTarget::Standard(StandardGate::X), vec![], &[q], s)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let r = Simulator::default().sample(&ir, &options(2)).unwrap();
    assert_eq!(r.metadata.evolutions, 0);
    assert_eq!(r.counts[0].1, 2);
}

#[test]
fn tight_work_ceiling_can_balance_two_sorted_scans() {
    let sim = Simulator::default();
    let plan = sim.compile(&circuit(8), OutputKind::Samples).unwrap();
    let run = options(100);
    let e = sim.estimate_run_resources(&plan, &run).unwrap();
    let mut limits = e.limits;
    let stride = (size_of::<(f64, usize)>() + size_of::<usize>()) as u64;
    limits.max_bytes = e.peak_bytes - e.measurement_bytes + 80 * stride;
    let max = simulator(limits)
        .estimate_run_resources(&plan, &run)
        .unwrap();
    assert_eq!(
        max.algorithm,
        Some(SamplingAlgorithm::Sorted { batch_size: 80 })
    );
    limits.max_execution_work = max.execution_work - 60;
    let result = simulator(limits).run(&plan, &run).unwrap();
    assert_eq!(result.memory, sim.run(&plan, &run).unwrap().memory);
}
