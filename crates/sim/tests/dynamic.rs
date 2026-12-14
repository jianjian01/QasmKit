use qasmkit_common::{SourceId, Span, UnsignedInt};
use qasmkit_ir::{
    BinaryOp, ClbitRef, ExprId, ExprNode, GateTarget::Standard, IrBuilder, QubitId,
    StandardGate::*, VarId,
};
use qasmkit_sim::{OutputKind, RunOptions, SampleResult, SamplingAlgorithm, Simulator};

const S: Span = Span::new(SourceId::new(1), 3, 9);

fn circuit() -> (IrBuilder, QubitId, QubitId) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 2, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    let r = b.qubit(reg, 1, S).unwrap();
    (b, q, r)
}

fn equals(b: &mut IrBuilder, var: VarId, value: &str) -> ExprId {
    let lhs = b.expr(ExprNode::Var(var, S)).unwrap();
    let rhs = b
        .expr(ExprNode::UnsignedInt(
            UnsignedInt::from_decimal_str(value).unwrap(),
            S,
        ))
        .unwrap();
    b.expr(ExprNode::Binary {
        op: BinaryOp::Eq,
        lhs,
        rhs,
        span: S,
    })
    .unwrap()
}

fn run(b: IrBuilder, shots: u64) -> SampleResult {
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let mut opts = RunOptions::default();
    opts.shots = shots;
    opts.seed = 42;
    opts.memory = true;
    let result = sim.run(&plan, &opts).unwrap();
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Trajectory);
    assert_eq!(result.metadata.evolutions, shots as usize);
    assert_eq!(result.memory.as_ref().unwrap().len(), shots as usize);
    assert_eq!(sim.run(&plan, &opts).unwrap(), result);
    opts.memory = false;
    let compact = sim.run(&plan, &opts).unwrap();
    assert!(compact.memory.is_none());
    assert_eq!(compact.counts, result.counts);
    result
}

#[test]
fn discarded_measurement_breaks_interference() {
    let (mut b, q, _) = circuit();
    let out = b.add_bit("out", S).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure(q, None, S)
        .unwrap()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure_var(q, out, S)
        .unwrap();
    let result = run(b, 4096);
    assert_eq!(result.counts.len(), 2);
    for (_, count) in result.counts {
        assert!(count.abs_diff(2048) <= 193);
    }
}

#[test]
fn bell_reset_clears_only_the_target_and_preserves_user_storage() {
    let (mut b, q, r) = circuit();
    let marker = b.add_bit("marker", S).unwrap();
    let target = b.add_bit("target", S).unwrap();
    let partner = b.add_bit("partner", S).unwrap();
    b.entry()
        .gate(Standard(X), vec![], &[q], S)
        .unwrap()
        .measure_var(q, marker, S)
        .unwrap()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q, r], S)
        .unwrap()
        .reset(q, S)
        .unwrap()
        .measure_var(q, target, S)
        .unwrap()
        .measure_var(r, partner, S)
        .unwrap();
    let result = run(b, 4096);
    assert_eq!(result.counts.len(), 2);
    for (key, count) in result.counts {
        assert!(matches!(key.words(), [1] | [5]));
        assert!(count.abs_diff(2048) <= 193);
    }
}

#[test]
fn philox_events_follow_only_executed_operations() {
    let (mut b, q, _) = circuit();
    let first = b.add_bit_reg("first", 1, S).unwrap();
    let last = b.add_bit("last", S).unwrap();
    let cond = equals(&mut b, first, "1");
    let discard = b.add_block(S).unwrap();
    b.block(discard, S).unwrap().measure(q, None, S).unwrap();
    let bit = Some(ClbitRef::new(first, 0));
    b.entry()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure(q, bit, S)
        .unwrap()
        .measure(q, bit, S)
        .unwrap()
        .if_else(cond, discard, None, S)
        .unwrap()
        .reset(q, S)
        .unwrap()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure_var(q, last, S)
        .unwrap();
    // Independent Philox4x32-10 reference, seed 42, stream 0. Take the
    // high bit at event 0, then event 3 (zero) or 4 (one).
    let expected = [
        1, 1, 1, 1, 2, 2, 2, 2, 1, 2, 3, 2, 0, 0, 0, 3, 3, 0, 3, 0, 2, 2, 3, 2, 2, 3, 0, 3, 2, 2,
        1, 0,
    ];
    let result = run(b, 32);
    for (key, value) in result.memory.unwrap().iter().zip(expected) {
        assert_eq!(key.words(), &[value]);
    }
}

#[test]
fn repeated_measurement_after_x_overwrites_the_same_bit() {
    let (mut b, q, _) = circuit();
    let first = b.add_bit("first", S).unwrap();
    let last = b.add_bit("last", S).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure_var(q, first, S)
        .unwrap()
        .measure_var(q, last, S)
        .unwrap()
        .gate(Standard(X), vec![], &[q], S)
        .unwrap()
        .measure_var(q, last, S)
        .unwrap();
    let result = run(b, 4096);
    assert_eq!(result.counts.len(), 2);
    for (key, count) in result.counts {
        assert!(matches!(key.words(), [1] | [2]));
        assert!(count.abs_diff(2048) <= 193);
    }
}

#[test]
fn nested_else_compares_all_register_bits_and_resumes_parent() {
    let (mut b, q, r) = circuit();
    let small = b.add_bit_reg("small", 1, S).unwrap();
    let prefix = b.add_bit("prefix", S).unwrap();
    let wide = b.add_bit_reg("wide", 65, S).unwrap();
    let suffix = b.add_bit("suffix", S).unwrap();
    let out = b.add_bit_reg("out", 4, S).unwrap();
    let overflow = equals(&mut b, small, "2");
    let full = equals(&mut b, wide, "18446744073709551617"); // 2^64 + 1
    let truncated = equals(&mut b, wide, "1");
    let after_write = equals(&mut b, wide, "18446744073709551617");
    let outer = b.add_block(S).unwrap();
    let inner = b.add_block(S).unwrap();
    let good = b.add_block(S).unwrap();
    let target = |i| Some(ClbitRef::new(out, i));
    let wrong: [_; 4] = std::array::from_fn(|_| {
        let block = b.add_block(S).unwrap();
        b.block(block, S).unwrap().measure(q, target(3), S).unwrap();
        block
    });
    b.block(good, S)
        .unwrap()
        .measure(q, target(0), S)
        .unwrap()
        .measure(r, Some(ClbitRef::new(wide, 64)), S)
        .unwrap();
    b.block(inner, S)
        .unwrap()
        .if_else(truncated, wrong[0], Some(good), S)
        .unwrap()
        .measure(q, target(1), S)
        .unwrap();
    b.block(outer, S)
        .unwrap()
        .if_else(full, inner, Some(wrong[1]), S)
        .unwrap()
        .measure(q, target(2), S)
        .unwrap();
    b.entry()
        .gate(Standard(X), vec![], &[q], S)
        .unwrap()
        .measure_var(q, prefix, S)
        .unwrap()
        .measure(q, Some(ClbitRef::new(wide, 0)), S)
        .unwrap()
        .measure(q, Some(ClbitRef::new(wide, 64)), S)
        .unwrap()
        .measure_var(q, suffix, S)
        .unwrap()
        .if_else(overflow, wrong[2], Some(outer), S)
        .unwrap()
        .if_else(after_write, wrong[3], None, S)
        .unwrap();
    let result = run(b, 8);
    assert_eq!(result.counts.len(), 1);
    assert_eq!(result.counts[0].0.words(), &[6, 0x78]);
    assert_eq!(result.counts[0].1, 8);
}

fn wide_measurements() -> IrBuilder {
    let (mut b, q, _) = circuit();
    let out = b.add_bit_reg("out", 131, S).unwrap();
    for i in [0, 63, 64, 65, 127, 128, 130] {
        b.entry()
            .gate(Standard(H), vec![], &[q], S)
            .unwrap()
            .measure(q, Some(ClbitRef::new(out, i)), S)
            .unwrap();
    }
    b
}

#[test]
fn wide_counts_match_memory_in_first_seen_order() {
    let result = run(wide_measurements(), 4096);
    let mut expected = Vec::new();
    for key in result.memory.unwrap() {
        let words = key.words();
        assert_eq!(words.len(), 3);
        assert_eq!(words[0] & !((1 << 63) | 1), 0);
        assert_eq!(words[1] & !((1 << 63) | 3), 0);
        assert_eq!(words[2] & !5, 0);
        if let Some((_, count)) = expected.iter_mut().find(|(k, _)| *k == key) {
            *count += 1;
        } else {
            expected.push((key, 1u64));
        }
    }
    assert_eq!(expected.len(), 128);
    assert_eq!(result.counts, expected);
}

#[test]
fn trajectory_limits_accept_exact_estimates_and_reject_one_less() {
    use qasmkit_sim::SimError;
    let ir = wide_measurements()
        .build_verified(&Default::default())
        .unwrap();
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let mut opts = RunOptions::default();
    opts.shots = 137;
    opts.memory = true;
    let e = sim.estimate_run_resources(&plan, &opts).unwrap();
    assert_eq!(e.algorithm, Some(SamplingAlgorithm::Trajectory));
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
        let tight = Simulator::new(Default::default(), limits);
        assert!(
            matches!(tight.run(&plan, &opts),
            Err(SimError::Limit { resource: actual, .. }) if actual == resource),
            "{resource}"
        );
    }
}

#[test]
fn reset_without_classical_storage_still_runs_each_trajectory() {
    let (mut b, q, _) = circuit();
    b.entry()
        .gate(
            qasmkit_ir::GateTarget::Standard(qasmkit_ir::StandardGate::X),
            vec![],
            &[q],
            S,
        )
        .unwrap();
    b.entry().reset(q, S).unwrap();
    let result = run(b, 9);
    assert!(result.layout.is_empty());
    assert_eq!(result.counts.len(), 1);
    assert_eq!(result.counts[0].1, 9);
    assert_eq!(result.counts[0].0.words(), &[] as &[u64]);
}

#[test]
fn unsupported_condition_reports_its_expression_span() {
    let (mut b, _, _) = circuit();
    let span = Span::new(SourceId::new(1), 20, 24);
    let cond = b.expr(ExprNode::Bool(true, span)).unwrap();
    let body = b.add_block(S).unwrap();
    b.entry().if_else(cond, body, None, S).unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    assert!(matches!(
        Simulator::default().compile(&ir, OutputKind::Samples),
        Err(qasmkit_sim::SimError::Unsupported { span: actual, .. }) if actual == span
    ));
}

#[test]
fn work_charges_the_costlier_arm_and_counts_the_jump() {
    let estimate = |then_count, else_count| {
        let (mut b, q, _) = circuit();
        let c = b.add_bit_reg("c", 1, S).unwrap();
        let cond = equals(&mut b, c, "0");
        let yes = b.add_block(S).unwrap();
        let no = b.add_block(S).unwrap();
        for (block, count) in [(yes, then_count), (no, else_count)] {
            for _ in 0..count {
                b.block(block, S).unwrap().reset(q, S).unwrap();
            }
        }
        b.entry().if_else(cond, yes, Some(no), S).unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        let sim = Simulator::default();
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        sim.estimate_resources(&plan).unwrap().execution_work
    };
    // One reset visits four amplitudes three times, plus one dispatch.
    assert_eq!(estimate(2, 1), estimate(2, 0));
    assert_eq!(estimate(1, 2), estimate(0, 2));
    assert_eq!(estimate(2, 1), estimate(1, 2) + 1);
    assert_eq!(estimate(2, 0), estimate(0, 0) + 26);
}

#[test]
fn snapshot_follows_zero_branches_and_replays_every_event_in_order() {
    use qasmkit_sim::{CompileOptions, Precision, ResourceLimits};
    let (mut b, q, r) = circuit();
    let flag = b.add_bit_reg("flag", 65, S).unwrap();
    let cond = equals(&mut b, flag, "1");
    let yes = b.add_block(S).unwrap();
    let no = b.add_block(S).unwrap();
    b.block(yes, S).unwrap().reset(q, S).unwrap();
    b.block(no, S)
        .unwrap()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .gate(Standard(Cx), vec![], &[q, r], S)
        .unwrap();
    b.entry()
        .if_else(cond, yes, Some(no), S)
        .unwrap()
        .reset(q, S)
        .unwrap()
        .measure(r, Some(ClbitRef::new(flag, 64)), S)
        .unwrap()
        .gate(Standard(H), vec![], &[q], S)
        .unwrap()
        .measure(q, Some(ClbitRef::new(flag, 0)), S)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut run = RunOptions::default();
    run.shots = 4099;
    run.seed = 47;
    run.memory = true;
    for (kind, precision) in [
        (OutputKind::Samples, Precision::Single),
        (OutputKind::Samples, Precision::Double),
        (OutputKind::StabilizerSamples, Precision::Double),
    ] {
        let mut opts = CompileOptions::default();
        opts.precision = precision;
        let mut limits = ResourceLimits::default();
        limits.max_threads = 4;
        let sim = Simulator::new(opts.clone(), limits);
        let base = sim.compile(&ir, kind).unwrap();
        let expected = sim.run(&base, &run).unwrap();
        opts.cache_prefix = true;
        let plan = Simulator::new(opts, limits).compile(&ir, kind).unwrap();
        let e = sim.estimate_run_resources(&plan, &run).unwrap();
        assert_eq!(e.prefix_bytes, e.state_bytes);
        assert!(
            e.execution_work
                < sim
                    .estimate_run_resources(&base, &run)
                    .unwrap()
                    .execution_work
        );
        limits.max_threads = 1;
        limits.max_bytes = e.peak_bytes - e.worker_bytes - e.prefix_bytes;
        let tight = Simulator::new(Default::default(), limits);
        assert_eq!(
            tight
                .estimate_run_resources(&plan, &run)
                .unwrap()
                .prefix_bytes,
            0
        );
        for runner in [sim, tight] {
            let result = runner.run(&plan, &run).unwrap();
            assert_eq!(result.memory, expected.memory);
            assert_eq!(result.counts, expected.counts);
        }
    }
}
