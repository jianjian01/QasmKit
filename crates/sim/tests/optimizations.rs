use qasmkit_common::{Span, UnsignedInt};
use qasmkit_ir::{
    BarrierTargets, BinaryOp, ClbitRef, Control, ExprNode, GateTarget::Standard, IrBuilder,
    Modifier, Op, Param, QubitId, QubitOperand::Static, StandardGate::*,
};
use qasmkit_sim::{
    CompileOptions, OutputKind, ResourceLimits, RunOptions, SamplingAlgorithm, SimError, Simulator,
};

const SP: Span = Span::DUMMY;

fn circuit<const N: usize>() -> (IrBuilder, [QubitId; N]) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", N as u32, SP).unwrap();
    let q = std::array::from_fn(|i| b.qubit(reg, i as u32, SP).unwrap());
    (b, q)
}

fn optimized() -> Simulator {
    let mut options = CompileOptions::default();
    options.fusion = true;
    options.compress_qubits = true;
    options.split_components = true;
    Simulator::new(options, ResourceLimits::default())
}

fn run_options() -> RunOptions {
    let mut opts = RunOptions::default();
    opts.shots = 4096;
    opts.seed = 42;
    opts.memory = true;
    opts
}

#[test]
fn seeded_fusion_matches_unfused_complex_amplitudes() {
    let defaults = CompileOptions::default();
    assert!(!defaults.fusion && !defaults.compress_qubits && !defaults.split_components);
    let mut seed = 42_u64;
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize
    };
    for _ in 0..16 {
        let (mut b, q) = circuit::<5>();
        for _ in 0..24 {
            let i = draw() % 4;
            for gate in [H, Ry, Rz, Rx] {
                let params = if gate == H {
                    vec![]
                } else {
                    vec![Param::Float((draw() % 6001) as f64 * 0.001 - 3.)]
                };
                b.entry().gate(Standard(gate), params, &[q[i]], SP).unwrap();
            }
            let j = (i + 1 + draw() % 3) % 4;
            b.entry()
                .gate(Standard(Cx), vec![], &[q[i], q[j]], SP)
                .unwrap();
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let baseline = Simulator::default();
        let plain = baseline.compile(&ir, OutputKind::Statevector).unwrap();
        let sim = optimized();
        let fused = sim.compile(&ir, OutputKind::Statevector).unwrap();
        assert_eq!(plain.kernel_count(), 120);
        assert_eq!(fused.gate_count(), 120);
        assert!(fused.kernel_count() < plain.kernel_count());
        assert_eq!(fused.execution_width(), 5);
        let expected = baseline.evolve(&plain).unwrap();
        let actual = sim.evolve(&fused).unwrap();
        assert_eq!(actual.amplitudes().len(), 32);
        let tolerance = 1e-12 + 32. * fused.gate_count() as f64 * f64::EPSILON;
        assert!((actual.norm_squared() - 1.).abs() <= tolerance);
        for (a, b) in actual.amplitudes().iter().zip(expected.amplitudes()) {
            assert!(
                (a.re - b.re).abs() <= tolerance && (a.im - b.im).abs() <= tolerance,
                "{a:?} vs {b:?}"
            );
        }
    }
}

#[test]
fn fusion_stops_at_barriers_measurements_resets_and_control_flow() {
    let (mut b, [q]) = circuit();
    let bit = b.add_bit_reg("bit", 1, SP).unwrap();
    let lhs = b.expr(ExprNode::Var(bit, SP)).unwrap();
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
    let branch = b.add_block(SP).unwrap();
    b.block(branch, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .barrier(BarrierTargets::All, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .measure(q, Some(ClbitRef::new(bit, 0)), SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .reset(q, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .if_else(cond, branch, None, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], SP)
        .unwrap()
        .measure(q, Some(ClbitRef::new(bit, 0)), SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = optimized();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert_eq!(plan.gate_count(), 6);
    assert_eq!(plan.kernel_count(), 6);
    let result = sim.run(&plan, &run_options()).unwrap();
    assert_eq!(result.counts.len(), 1);
    assert_eq!(result.counts[0].0.words(), [0]);
}

#[test]
fn sparse_bell_keeps_high_control() {
    let (mut b, q) = circuit::<100>();
    let a = b.add_bit("a", SP).unwrap();
    let c = b.add_bit("c", SP).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q[99]], SP)
        .unwrap()
        .push(Op::GateCall {
            target: Standard(X),
            modifiers: vec![Modifier::Controls(vec![Control::negative(Static(q[99]))])],
            params: vec![],
            targets: vec![Static(q[0])],
            span: SP,
        })
        .unwrap()
        .measure_var(q[0], a, SP)
        .unwrap()
        .measure_var(q[99], c, SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut options = CompileOptions::default();
    options.compress_qubits = true;
    let sim = Simulator::new(options, Default::default());
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert_eq!(plan.num_qubits(), 100);
    assert_eq!(plan.execution_width(), 2);
    let result = sim.run(&plan, &run_options()).unwrap();
    assert_eq!(result.counts.len(), 2);
    for (key, n) in result.counts {
        assert!(matches!(key.words(), [1] | [2]));
        assert!(n.abs_diff(2048) <= 193);
    }
}

#[test]
fn sparse_feedback_keeps_branch_only_qubit() {
    let (mut b, q) = circuit::<100>();
    let a = b.add_bit_reg("a", 1, SP).unwrap();
    let c = b.add_bit("c", SP).unwrap();
    let lhs = b.expr(ExprNode::Var(a, SP)).unwrap();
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
    let branch = b.add_block(SP).unwrap();
    b.block(branch, SP)
        .unwrap()
        .gate(Standard(X), vec![], &[q[99]], SP)
        .unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q[71]], SP)
        .unwrap()
        .measure(q[71], Some(ClbitRef::new(a, 0)), SP)
        .unwrap()
        .if_else(cond, branch, None, SP)
        .unwrap()
        .measure_var(q[99], c, SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = optimized();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert_eq!(plan.execution_width(), 2);
    let result = sim.run(&plan, &run_options()).unwrap();
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Trajectory);
    assert_eq!(result.counts.len(), 2);
    for (key, n) in result.counts {
        assert!(matches!(key.words(), [0] | [3]));
        assert!(n.abs_diff(2048) <= 193);
    }
}

#[test]
fn independent_h_streams_match_philox_v1_in_either_order() {
    let mut previous = None;
    for order in [[0, 1], [1, 0]] {
        let (mut b, q) = circuit::<2>();
        let bits = [b.add_bit("a", SP).unwrap(), b.add_bit("b", SP).unwrap()];
        for i in order {
            b.entry()
                .gate(Standard(H), vec![], &[q[i]], SP)
                .unwrap()
                .measure_var(q[i], bits[i], SP)
                .unwrap();
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let mut options = CompileOptions::default();
        options.split_components = true;
        let sim = Simulator::new(options, Default::default());
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        assert_eq!(plan.execution_width(), 1);
        let mut opts = run_options();
        let result = sim.run(&plan, &opts).unwrap();
        assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Components);
        let mut counts = [0; 4];
        for (key, n) in &result.counts {
            counts[key.words()[0] as usize] = *n;
        }
        assert_eq!(counts, [1016, 984, 1045, 1051]);
        let memory = result.memory.unwrap();
        assert_eq!(memory[0].words(), [0]);
        if let Some(first) = previous {
            assert_eq!(first, memory);
        }
        previous = Some(memory);
        opts.memory = false;
        assert_eq!(sim.run(&plan, &opts).unwrap().counts, result.counts);
    }
}

#[test]
fn idle_measurement_overwrites_one_even_after_component_partition() {
    let (mut b, q) = circuit::<100>();
    let a = b.add_bit("a", SP).unwrap();
    let c = b.add_bit("c", SP).unwrap();
    b.entry()
        .gate(Standard(X), vec![], &[q[99]], SP)
        .unwrap()
        .measure_var(q[99], a, SP)
        .unwrap()
        .gate(Standard(X), vec![], &[q[98]], SP)
        .unwrap()
        .measure_var(q[98], c, SP)
        .unwrap()
        .measure_var(q[77], a, SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    for split in [true, false] {
        let mut options = CompileOptions::default();
        options.compress_qubits = true;
        options.split_components = split;
        let sim = Simulator::new(options, Default::default());
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        assert_eq!(plan.execution_width(), if split { 1 } else { 2 });
        let result = sim.run(&plan, &run_options()).unwrap();
        assert_eq!(result.counts.len(), 1);
        assert_eq!(result.counts[0].0.words(), [2]);
    }
}

#[test]
fn two_ghz_components_share_shots_and_respect_limits() {
    let (mut b, q) = circuit::<100>();
    let c = b.add_bit_reg("c", 4, SP).unwrap();
    for (i, base) in [0, 85].into_iter().enumerate() {
        b.entry()
            .gate(Standard(H), vec![], &[q[base + 14]], SP)
            .unwrap();
        for j in 0..14 {
            b.entry()
                .gate(Standard(Cx), vec![], &[q[base + 14], q[base + j]], SP)
                .unwrap();
        }
        for (k, j) in [0, 14].into_iter().enumerate() {
            b.entry()
                .measure(q[base + j], Some(ClbitRef::new(c, (i + 2 * k) as u32)), SP)
                .unwrap();
        }
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = optimized();
    assert!(matches!(
        sim.compile(&ir, OutputKind::Statevector),
        Err(SimError::Overflow | SimError::Limit { .. })
    ));
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert_eq!(plan.execution_width(), 15);
    let opts = run_options();
    let e = sim.estimate_run_resources(&plan, &opts).unwrap();
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::Components));
    assert_eq!(e.state_bytes, 16 << 15);
    assert!(e.peak_bytes < 2 << 20);
    let result = sim.run(&plan, &opts).unwrap();
    assert_eq!(result.counts.len(), 4);
    for (key, n) in result.counts {
        assert!(matches!(key.words(), [0] | [5] | [10] | [15]));
        assert!(n.abs_diff(1024) <= 168);
    }
    let mut memory_limit = ResourceLimits::default();
    memory_limit.max_bytes = e.peak_bytes - 1;
    let limited = Simulator::new(Default::default(), memory_limit);
    let small = limited.estimate_run_resources(&plan, &opts).unwrap();
    assert_eq!(small.algorithm, Some(SamplingAlgorithm::ComponentMarginals));
    assert!(small.peak_bytes < e.peak_bytes);
    let projected = limited.run(&plan, &opts).unwrap();
    assert_eq!(projected.counts.len(), 4);
    for (key, n) in projected.counts {
        assert!(matches!(key.words(), [0] | [5] | [10] | [15]));
        assert!(n.abs_diff(1024) <= 168);
    }
    memory_limit.max_bytes = small.peak_bytes - 1;
    let mut work_limit = ResourceLimits::default();
    work_limit.max_execution_work = e.execution_work - 1;
    for limits in [memory_limit, work_limit] {
        let limited = Simulator::new(Default::default(), limits);
        assert!(matches!(
            limited.run(&plan, &opts),
            Err(SimError::Limit { .. })
        ));
    }
}

#[test]
fn late_bridge_unifies_previously_independent_groups() {
    let (mut b, q) = circuit::<100>();
    let c = b.add_bit_reg("out", 5, SP).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q[99]], SP)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q[99], q[12]], SP)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q[67], q[80]], SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q[0]], SP)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q[12], q[67]], SP)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q[67], q[80]], SP)
        .unwrap();
    for (i, target) in [99, 12, 67, 80, 0].into_iter().enumerate() {
        b.entry()
            .measure(q[target], Some(ClbitRef::new(c, i as u32)), SP)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = optimized();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    assert_eq!(plan.execution_width(), 4);
    let result = sim.run(&plan, &run_options()).unwrap();
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Components);
    assert_eq!(result.counts.len(), 4);
    for (key, n) in result.counts {
        assert!(matches!(key.words(), [0] | [15] | [16] | [31]));
        assert!(n.abs_diff(1024) <= 168);
    }
}

#[test]
fn more_components_than_machine_bits_preserve_logical_streams_and_words() {
    let (mut b, q) = circuit::<100>();
    let c = b.add_bit_reg("c", 100, SP).unwrap();
    for (i, &qubit) in q.iter().enumerate() {
        b.entry()
            .gate(Standard(if i < 2 { H } else { X }), vec![], &[qubit], SP)
            .unwrap()
            .measure(qubit, Some(ClbitRef::new(c, i as u32)), SP)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let result = optimized().sample(&ir, &run_options()).unwrap();
    assert_eq!(result.metadata.num_qubits, 100);
    assert_eq!(result.metadata.execution_width, 1);
    assert_eq!(result.metadata.evolutions, 100);
    let mut counts = [0; 4];
    for (key, n) in result.counts {
        assert_eq!(key.words()[0] | 3, u64::MAX);
        assert_eq!(key.words()[1], (1 << 36) - 1);
        counts[(key.words()[0] & 3) as usize] = n;
    }
    assert_eq!(counts, [1016, 984, 1045, 1051]);
}

#[test]
fn fused_sources_are_preserved_across_global_phases_and_barriers() {
    let (mut b, [q]) = circuit();
    let spans = [0, 10, 20, 30].map(|i| Span::new(qasmkit_common::SourceId::new(1), i, i + 2));
    b.entry()
        .gate(Standard(GPhase), vec![Param::Float(0.7)], &[], spans[0])
        .unwrap()
        .gate(Standard(H), vec![], &[q], spans[1])
        .unwrap()
        .barrier(BarrierTargets::All, SP)
        .unwrap()
        .gate(Standard(H), vec![], &[q], spans[2])
        .unwrap()
        .gate(Standard(GPhase), vec![Param::Float(0.3)], &[], spans[3])
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = optimized();
    let plan = sim.compile(&ir, OutputKind::Statevector).unwrap();
    assert_eq!(plan.kernel_spans(0), Some(&spans[..2]));
    assert_eq!(plan.kernel_spans(1), Some(&spans[2..]));
    assert_eq!(plan.kernel_spans(2), None);
    let state = sim.evolve(&plan).unwrap();
    assert!((state.amplitudes()[0].re - 1f64.cos()).abs() < 1e-12);
    assert!((state.amplitudes()[0].im - 1f64.sin()).abs() < 1e-12);
}

#[test]
fn dense_fusion_preserves_target_order_spans_precision_and_cost() {
    for width in 2..=4 {
        let (mut b, q) = circuit::<6>();
        let mut spans = Vec::new();
        let n = 1usize << width;
        for i in 0..(2 * n + 3) {
            let span = Span::new(qasmkit_common::SourceId::new(1), i as u32, i as u32 + 1);
            spans.push(span);
            let a = q[[0, 3, 1][i % (width - 1)]];
            let z = q[5];
            let (gate, params, targets) = match i % 5 {
                0 => (Ryy, vec![Param::Float(0.37)], vec![a, z]),
                1 => (Cx, vec![], vec![z, a]),
                2 => (Cy, vec![], vec![a, z]),
                3 => (Crz, vec![Param::Float(-0.4)], vec![z, a]),
                _ => (Rxx, vec![Param::Float(0.91)], vec![z, a]),
            };
            b.entry()
                .gate(Standard(gate), params, &targets, span)
                .unwrap();
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let sim = optimized();
        let plain = Simulator::default()
            .compile(&ir, OutputKind::Statevector)
            .unwrap();
        let plan = sim.compile(&ir, OutputKind::Statevector).unwrap();
        assert_eq!(plan.kernel_count(), 1);
        assert_eq!(plan.kernel_spans(0), Some(spans.as_slice()));
        let estimate = sim.estimate_resources(&plan).unwrap();
        assert_eq!(estimate.execution_work, 64 * (n as u64 + 2) + 1);
        assert_eq!(
            estimate.plan_bytes,
            sim.estimate_resources(&plain).unwrap().plan_bytes + (n * n * 16) as u64
        );
        let mut options = plan.compile_options().clone();
        options.precision = qasmkit_sim::Precision::Single;
        let single = Simulator::new(options, Default::default())
            .compile(&ir, OutputKind::Statevector)
            .unwrap();
        let expected = sim.evolve(&plain).unwrap();
        let actual = sim.evolve(&plan).unwrap();
        let small = sim.evolve_single(&single).unwrap();
        for ((e, a), s) in expected
            .amplitudes()
            .iter()
            .zip(actual.amplitudes())
            .zip(small.amplitudes())
        {
            assert!((e.re - a.re).abs() + (e.im - a.im).abs() < 1e-12);
            assert!((e.re - s.re as f64).abs() + (e.im - s.im as f64).abs() < 1e-6);
        }
    }
}

#[test]
fn dense_fusion_respects_dynamic_boundaries_and_component_indices() {
    for dynamic in [false, true] {
        let (mut b, q) = circuit::<4>();
        let bit = b.add_bit_reg("out", 2, SP).unwrap();
        for i in 0..2 {
            let a = q[i * 2];
            let z = q[i * 2 + 1];
            b.entry().gate(Standard(X), vec![], &[a], SP).unwrap();
            for _ in 0..9 {
                b.entry().gate(Standard(Cx), vec![], &[a, z], SP).unwrap();
            }
            b.entry()
                .measure(z, Some(ClbitRef::new(bit, i as u32)), SP)
                .unwrap();
            if dynamic {
                b.entry().reset(z, SP).unwrap();
            }
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let sim = optimized();
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        assert_eq!(plan.kernel_count(), 2);
        let mut run = run_options();
        run.shots = 8;
        let result = sim.run(&plan, &run).unwrap();
        assert_eq!(result.counts[0].0.words(), [3]);
        assert_eq!(result.counts[0].1, 8);
    }
}

#[test]
fn wide_popcount_charges_decimal_conversion_before_folding() {
    use qasmkit_ir::MathFunc;
    let (mut b, [q]) = circuit();
    let wide = UnsignedInt::from_decimal_str(&"9".repeat(900)).unwrap();
    let mut id = b.expr(ExprNode::UnsignedInt(wide, SP)).unwrap();
    for func in [MathFunc::Abs, MathFunc::Popcount] {
        id = b
            .expr(ExprNode::MathCall {
                func,
                args: vec![id],
                span: SP,
            })
            .unwrap();
    }
    b.entry()
        .gate(Standard(Rx), vec![Param::Expr(id)], &[q], SP)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    Simulator::default()
        .compile(&ir, OutputKind::Statevector)
        .unwrap();
    let mut options = CompileOptions::default();
    // 100 base-10^9 chunks require 10,000 units in addition to linear copies.
    options.max_work = 10_000;
    assert!(matches!(
        Simulator::new(options, Default::default()).compile(&ir, OutputKind::Statevector),
        Err(SimError::Limit { resource: "compile work", required, .. }) if required > 10_000
    ));
}
