use qasmkit_common::{SourceId, Span, UnsignedInt};
use qasmkit_ir::{
    BinaryOp, ClbitRef, Control, ExprNode, GateTarget::Standard, IrBuilder, Modifier, Op, Param,
    QubitId, QubitOperand::Static, StandardGate::*, VerifiedIr,
};
use qasmkit_sim::{OutputKind, RunOptions, SamplingAlgorithm, SimError, Simulator, Statevector};
use std::f64::consts::FRAC_PI_2;

const SP: Span = Span::new(SourceId::new(1), 3, 9);
const KIND: OutputKind = OutputKind::StabilizerSamples;

fn circuit<const N: usize>() -> (IrBuilder, [QubitId; N]) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", N as u32, SP).unwrap();
    let q = std::array::from_fn(|i| b.qubit(reg, i as u32, SP).unwrap());
    (b, q)
}

fn options(shots: u64) -> RunOptions {
    let mut opts = RunOptions::default();
    opts.shots = shots;
    opts.seed = 42;
    opts.memory = true;
    opts
}

#[test]
fn mixed_clifford_circuits_match_double_precision_joint_probabilities() {
    let sim = Simulator::default();
    let mut seed = 173u64;
    let mut next = |n| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize % n
    };
    let gates = [
        H, S, Sdg, X, Y, Z, Sx, Sxdg, Rx, Ry, Rz, Cx, Cy, Cz, Swap, Rxx, Ryy, Rzz,
    ];
    for case in 0..16 {
        let (mut b, q) = circuit::<4>();
        let out = b.add_bit_reg("out", 4, SP).unwrap();
        let mut state = Statevector::zero(4).unwrap();
        for _ in 0..32 {
            let gate = gates[next(gates.len())];
            let a = next(4);
            let targets = &[a, (a + 1 + next(3)) % 4][..gate.num_qubits()];
            let angles = &[if next(2) == 0 { FRAC_PI_2 } else { -FRAC_PI_2 }][..gate.num_params()];
            state.apply(gate, angles, targets).unwrap();
            b.entry()
                .gate(
                    Standard(gate),
                    angles.iter().copied().map(Param::Float).collect(),
                    &targets.iter().map(|&i| q[i]).collect::<Vec<_>>(),
                    SP,
                )
                .unwrap();
        }
        for (i, bit) in q.into_iter().enumerate() {
            b.entry()
                .measure(bit, Some(ClbitRef::new(out, i as u32)), SP)
                .unwrap();
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let plan = sim.compile(&ir, KIND).unwrap();
        let opts = options(1024);
        let result = sim.run(&plan, &opts).unwrap();
        let joint = joint_simulator();
        let actual = joint
            .run(&joint.compile(&ir, KIND).unwrap(), &opts)
            .unwrap();
        assert_eq!(
            actual.metadata.algorithm,
            SamplingAlgorithm::StabilizerJoint
        );
        assert_eq!(actual.memory, result.memory);
        assert_eq!(actual.counts, result.counts);
        let mut observed = [0; 16];
        for (key, count) in result.counts {
            observed[key.words()[0] as usize] = count;
        }
        for (index, p) in state.probabilities().unwrap().into_iter().enumerate() {
            let count = observed[index] as f64;
            let mean = p * opts.shots as f64;
            assert!(
                (count - mean).abs() <= 6. * (mean * (1. - p).max(0.)).sqrt() + 1e-8,
                "case {case}, {index:04b}: {count} vs {mean}"
            );
        }
    }
}

fn ghz() -> VerifiedIr {
    let (mut b, q) = circuit::<67>();
    let out = b.add_bit_reg("out", 67, SP).unwrap();
    b.entry().gate(Standard(H), vec![], &[q[66]], SP).unwrap();
    for &target in &q[..66] {
        b.entry()
            .gate(Standard(Cx), vec![], &[q[66], target], SP)
            .unwrap();
    }
    for (i, bit) in q.into_iter().enumerate() {
        b.entry()
            .measure(bit, Some(ClbitRef::new(out, i as u32)), SP)
            .unwrap();
    }
    b.build_verified(&Default::default()).unwrap()
}

#[test]
fn wide_ghz_keeps_exact_correlations_and_reproducible_records() {
    let sim = Simulator::default();
    let plan = sim.compile(&ghz(), KIND).unwrap();
    assert!(sim.evolve(&plan).is_err());
    let mut opts = options(256);
    let result = sim.run(&plan, &opts).unwrap();
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Stabilizer);
    assert_eq!(result.metadata.evolutions, opts.shots as usize);
    assert_eq!(result, sim.run(&plan, &opts).unwrap());
    let records = result.memory.unwrap();
    assert_eq!(records.len(), opts.shots as usize);
    assert_eq!(result.layout[0].width, 67);
    assert_eq!(result.counts.len(), 2);
    for (key, count) in &result.counts {
        assert!(matches!(key.words(), [0, 0] | [u64::MAX, 7]));
        assert!(count.abs_diff(128) <= 48);
        assert_eq!(
            *count as usize,
            records.iter().filter(|k| *k == key).count()
        );
    }
    opts.memory = false;
    let compact = sim.run(&plan, &opts).unwrap();
    assert!(compact.memory.is_none());
    assert_eq!(compact.counts, result.counts);
}

#[test]
fn entangled_reset_and_classical_feedback_preserve_prior_writes() {
    let (mut b, [a, partner, target]) = circuit();
    let flag = b.add_bit_reg("flag", 1, SP).unwrap();
    let reset = b.add_bit("reset", SP).unwrap();
    let output = b.add_bit("output", SP).unwrap();
    let lhs = b.expr(ExprNode::Var(flag, SP)).unwrap();
    let rhs = b
        .expr(ExprNode::UnsignedInt(
            UnsignedInt::from_decimal_str("1").unwrap(),
            SP,
        ))
        .unwrap();
    let cond = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs,
            rhs,
            span: SP,
        })
        .unwrap();
    let then = b.add_block(SP).unwrap();
    b.block(then, SP)
        .unwrap()
        .gate(Standard(X), vec![], &[target], SP)
        .unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[a], SP)
        .unwrap()
        .gate(Standard(Cx), vec![], &[a, partner], SP)
        .unwrap()
        .reset(a, SP)
        .unwrap()
        .measure_var(a, reset, SP)
        .unwrap()
        .measure(partner, Some(ClbitRef::new(flag, 0)), SP)
        .unwrap()
        .if_else(cond, then, None, SP)
        .unwrap()
        .measure_var(target, output, SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = Simulator::default();
    let plan = sim.compile(&ir, KIND).unwrap();
    let joint = joint_simulator();
    assert_eq!(
        joint
            .estimate_run_resources(&joint.compile(&ir, KIND).unwrap(), &options(1024))
            .unwrap()
            .algorithm,
        Some(SamplingAlgorithm::Stabilizer)
    );
    let result = sim.run(&plan, &options(1024)).unwrap();
    assert_eq!(result.counts.len(), 2);
    for (key, count) in result.counts {
        assert!(matches!(key.words(), [0] | [5]));
        assert!(count.abs_diff(512) <= 96);
    }
}

#[test]
fn rejected_gates_keep_the_original_call_span() {
    let sim = Simulator::default();
    let bad = Span::new(SourceId::new(1), 12, 34);
    for (gate, params, controlled) in [
        (T, vec![], false),
        (Rx, vec![Param::Float(FRAC_PI_2.next_up())], false),
        (Cp, vec![Param::Float(FRAC_PI_2)], false),
        (H, vec![], true),
    ] {
        let (mut b, [a, z]) = circuit();
        b.entry()
            .push(Op::GateCall {
                target: Standard(gate),
                modifiers: if controlled {
                    vec![Modifier::Controls(vec![Control::negative(Static(z))])]
                } else {
                    vec![]
                },
                params,
                targets: [Static(a), Static(z)][..gate.num_qubits()].to_vec(),
                span: bad,
            })
            .unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        assert!(
            matches!(sim.compile(&ir, KIND), Err(SimError::Unsupported {span, ..}) if span == bad),
            "{gate:?}"
        );
        sim.compile(&ir, OutputKind::Samples).unwrap();
    }
}

#[test]
fn run_checks_tableau_and_result_budgets_before_execution() {
    let sim = Simulator::default();
    let plan = sim.compile(&ghz(), KIND).unwrap();
    let opts = options(17);
    let e = sim.estimate_run_resources(&plan, &opts).unwrap();
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::Stabilizer));
    assert_eq!(e.threads, 1);
    assert!(e.state_bytes > 0 && e.state_bytes < 1 << 20);
    assert!(e.memory_bytes > 0);
    let mut exact = e.limits;
    exact.max_bytes = e.peak_bytes;
    exact.max_output_bytes = e.output_bytes;
    exact.max_execution_work = e.execution_work;
    exact.max_shots = opts.shots;
    Simulator::new(Default::default(), exact)
        .run(&plan, &opts)
        .unwrap();
    for resource in ["peak bytes", "output bytes", "execution work", "shots"] {
        let mut limits = exact;
        match resource {
            "peak bytes" => limits.max_bytes -= 1,
            "output bytes" => limits.max_output_bytes -= 1,
            "execution work" => limits.max_execution_work -= 1,
            _ => limits.max_shots -= 1,
        }
        let limited = Simulator::new(Default::default(), limits);
        assert!(
            matches!(limited.run(&plan, &opts), Err(SimError::Limit {resource: found, ..}) if found == resource),
            "{resource}"
        );
    }
}

fn joint_simulator() -> Simulator {
    let mut opts = qasmkit_sim::CompileOptions::default();
    opts.stabilizer_joint = true;
    Simulator::new(opts, Default::default())
}

#[test]
fn joint_preserves_event_order_and_falls_back_under_memory_pressure() {
    let (mut b, q) = circuit::<66>();
    let out = b.add_bit_reg("out", 66, SP).unwrap();
    for i in [0, 1, 65] {
        b.entry().gate(Standard(H), vec![], &[q[i]], SP).unwrap();
    }
    b.entry()
        .gate(Standard(Cx), vec![], &[q[0], q[64]], SP)
        .unwrap();
    for (i, bit) in [
        (0, None),
        (64, Some(64)),
        (1, Some(0)),
        (0, Some(1)),
        (65, Some(0)),
        (1, Some(65)),
    ] {
        b.entry()
            .measure(q[i], bit.map(|i| ClbitRef::new(out, i)), SP)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = joint_simulator();
    let plan = sim.compile(&ir, KIND).unwrap();
    let run = options(128);
    let e = sim.estimate_run_resources(&plan, &run).unwrap();
    assert!(e.measurement_bytes > 0);
    let mut limits = e.limits;
    limits.max_bytes = e.peak_bytes - 1;
    let fallback = Simulator::new(Default::default(), limits)
        .run(&plan, &run)
        .unwrap();
    assert_eq!(fallback.metadata.algorithm, SamplingAlgorithm::Stabilizer);
    limits.max_bytes += 1;
    limits.max_execution_work = e.execution_work;
    let actual = Simulator::new(Default::default(), limits)
        .run(&plan, &run)
        .unwrap();
    assert_eq!(
        actual.metadata.algorithm,
        SamplingAlgorithm::StabilizerJoint
    );
    assert_eq!(actual.metadata.evolutions, 1);
    assert_eq!(actual.memory, fallback.memory);
    assert_eq!(actual.counts, fallback.counts);
}
