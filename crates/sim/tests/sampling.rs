use qasmkit_common::{SourceId, Span};
use qasmkit_ir::{
    BarrierTargets, ClbitRef, Control, GateTarget::Standard, IrBuilder, Modifier, Op, QubitId,
    QubitOperand, StandardGate::*,
};
use qasmkit_sim::{OutputKind, RunOptions, SamplingAlgorithm, Simulator};

const S: Span = Span::new(SourceId::new(1), 3, 9);

fn circuit<const N: usize>() -> (IrBuilder, [QubitId; N]) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", N as u32, S).unwrap();
    let q = std::array::from_fn(|i| b.qubit(reg, i as u32, S).unwrap());
    (b, q)
}

fn options() -> RunOptions {
    let mut opts = RunOptions::default();
    opts.shots = 4096;
    opts.seed = 42;
    opts.memory = true;
    opts
}

#[test]
fn bell_ghz_and_partial_measurements_are_joint_and_reproducible() {
    let sim = Simulator::default();
    for (prepared, measured) in [(2, 2), (3, 3), (3, 2)] {
        let (mut b, q) = circuit::<3>();
        let var = b.add_bit_reg("c", measured, S).unwrap();
        b.entry().gate(Standard(H), vec![], &[q[0]], S).unwrap();
        for target in &q[1..prepared] {
            b.entry()
                .gate(Standard(Cx), vec![], &[q[0], *target], S)
                .unwrap();
        }
        for index in 0..measured {
            b.entry()
                .measure(
                    q[prepared - 1 - index as usize],
                    Some(ClbitRef { var, index }),
                    S,
                )
                .unwrap();
        }
        let ir = b.build_verified(&Default::default()).unwrap();
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        let mut opts = options();
        let result = sim.run(&plan, &opts).unwrap();
        assert_eq!(result.metadata.evolutions, 1);
        assert_eq!(result.counts.len(), 2);
        let memory = result.memory.unwrap();
        assert_eq!(memory.len(), opts.shots as usize);
        for expected in [0, (1u64 << measured) - 1] {
            let (key, count) = result
                .counts
                .iter()
                .find(|(k, _)| k.words() == [expected])
                .unwrap();
            assert!(count.abs_diff(2048) <= 193);
            assert_eq!(*count, memory.iter().filter(|k| *k == key).count() as u64);
        }
        assert_eq!(
            result.counts.iter().map(|(_, n)| n).sum::<u64>(),
            opts.shots
        );
        assert_eq!(sim.run(&plan, &opts).unwrap().memory.unwrap(), memory);
        opts.memory = false;
        let compact = sim.run(&plan, &opts).unwrap();
        assert!(compact.memory.is_none());
        assert_eq!(compact.counts, result.counts);
    }
}

#[test]
fn writes_keep_source_order_across_independent_gates_and_barriers() {
    let (mut b, [c, b1, a, d]) = circuit();
    let low = b.add_bit("low", S).unwrap();
    let var = b.add_bit_reg("wide", 66, S).unwrap();
    let high = ClbitRef { var, index: 64 };
    b.entry()
        .gate(Standard(X), vec![], &[a], S)
        .unwrap()
        .measure(a, Some(high), S)
        .unwrap()
        .barrier(BarrierTargets::All, S)
        .unwrap()
        .gate(Standard(X), vec![], &[b1], S)
        .unwrap()
        .measure_var(b1, low, S)
        .unwrap()
        .measure(c, Some(high), S)
        .unwrap()
        .gate(Standard(X), vec![], &[d], S)
        .unwrap()
        .measure(d, Some(ClbitRef { var, index: 63 }), S)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let result = Simulator::default().sample(&ir, &options()).unwrap();
    assert_eq!(result.layout.len(), 2);
    for (r, (id, name, offset, width)) in result
        .layout
        .iter()
        .zip([(low, "low", 0, 1), (var, "wide", 1, 66)])
    {
        assert_eq!(r.var, id);
        assert_eq!(r.name, name);
        assert_eq!((r.offset, r.width), (offset, width));
    }
    assert_eq!(result.counts.len(), 1);
    let (key, n) = &result.counts[0];
    assert_eq!(*n, options().shots);
    assert_eq!(key.words(), &[1, 1]);
    assert_eq!(key.to_string(), format!("001{}1", "0".repeat(63)));
}

#[test]
fn discarded_and_absent_measurements_leave_storage_initialized() {
    for discarded in [false, true] {
        for expected in ["", "000"] {
            let (mut b, [q]) = circuit();
            if !expected.is_empty() {
                b.add_bit_reg("c", 3, S).unwrap();
            }
            b.entry().gate(Standard(X), vec![], &[q], S).unwrap();
            if discarded {
                b.entry().measure(q, None, S).unwrap();
            }
            let ir = b.build_verified(&Default::default()).unwrap();
            let result = Simulator::default().sample(&ir, &options()).unwrap();
            assert_eq!(result.layout.is_empty(), expected.is_empty());
            assert_eq!(result.counts.len(), 1);
            let (key, n) = &result.counts[0];
            assert_eq!(key.to_string(), expected);
            assert_eq!(*n, options().shots);
            assert_eq!(result.memory.unwrap(), vec![key.clone(); *n as usize]);
        }
    }
}

#[test]
fn reuse_after_discard_including_as_control_selects_trajectories() {
    let later = Span::new(SourceId::new(1), 11, 20);
    for case in ["repeat", "target", "cx", "modifier", "reset"] {
        let (mut b, [q, other]) = circuit();
        let out = b.add_bit("out", S).unwrap();
        let mut body = b.entry();
        body.measure(q, None, S).unwrap();
        match case {
            "repeat" => body.measure(q, None, later),
            "target" => body.gate(Standard(X), vec![], &[q], later),
            "cx" => body.gate(Standard(Cx), vec![], &[q, other], later),
            "modifier" => body.push(Op::GateCall {
                target: Standard(X),
                modifiers: vec![Modifier::Controls(vec![Control::negative(
                    QubitOperand::Static(q),
                )])],
                params: vec![],
                targets: vec![QubitOperand::Static(other)],
                span: later,
            }),
            _ => body.reset(other, later),
        }
        .unwrap();
        body.measure_var(if case == "target" { q } else { other }, out, later)
            .unwrap();
        let ir = b.build_verified(&Default::default()).unwrap();
        let result = Simulator::default()
            .sample(&ir, &RunOptions::default())
            .unwrap();
        assert_eq!(
            result.metadata.algorithm,
            SamplingAlgorithm::Trajectory,
            "{case}"
        );
        assert_eq!(result.counts.len(), 1);
        let expected = u64::from(matches!(case, "target" | "modifier"));
        assert_eq!(result.counts[0].0.words(), &[expected], "{case}");
    }
}

#[test]
fn partial_measurement_sums_weights_over_unobserved_qubits() {
    let (mut b, [lo, observed, hi]) = circuit();
    let out = b.add_bit("out", S).unwrap();
    b.entry()
        .gate(Standard(H), vec![], &[lo], S)
        .unwrap()
        .gate(Standard(H), vec![], &[hi], S)
        .unwrap()
        .gate(
            Standard(Ry),
            vec![qasmkit_ir::Param::Float(std::f64::consts::FRAC_PI_3)],
            &[observed],
            S,
        )
        .unwrap()
        .measure_var(observed, out, S)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let result = Simulator::default().sample(&ir, &options()).unwrap();
    let memory = result.memory.unwrap();
    assert_eq!(memory.len(), 4096);
    let ones = memory.iter().filter(|k| k.words() == [1]).count();
    // P(1) = sin²(pi/6) = 1/4. Allow six standard deviations plus one.
    assert!(ones.abs_diff(1024) <= 167, "{ones}");
}

#[test]
fn independent_h_measurements_populate_all_four_outcomes() {
    let (mut b, q) = circuit::<2>();
    let var = b.add_bit_reg("c", 2, S).unwrap();
    for (i, qubit) in q.into_iter().enumerate() {
        b.entry()
            .gate(Standard(H), vec![], &[qubit], S)
            .unwrap()
            .measure(qubit, Some(ClbitRef::new(var, i as u32)), S)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let result = Simulator::default().sample(&ir, &options()).unwrap();
    assert_eq!(result.counts.len(), 4);
    assert_eq!(result.metadata.rng, "philox4x32-10-v1");
    for (_, count) in result.counts {
        assert!(count.abs_diff(1024) <= 167);
    }
}
