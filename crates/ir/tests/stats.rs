use qasmkit_common::{SourceId, Span};
use qasmkit_ir::*;

const S: Span = Span::new(SourceId::ROOT, 10, 15);

fn q(i: u32) -> QubitOperand {
    QubitOperand::Static(QubitId::new(i))
}

fn stats(b: IrBuilder) -> CircuitStats {
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    analyze_stats(&ir, &StatsOptions::default()).unwrap()
}

fn phase(modifiers: Vec<Modifier<QubitOperand>>) -> Op {
    Op::GateCall {
        target: GateTarget::Standard(StandardGate::GPhase),
        modifiers,
        params: vec![Param::Float(0.25)],
        targets: vec![],
        span: S,
    }
}

#[test]
fn bare_phase_has_no_width_or_depth() {
    let mut b = IrBuilder::new();
    b.entry().push(phase(vec![])).unwrap();
    let s = stats(b);
    assert_eq!(s.depth, DepthEstimate::Exact(0));
    assert_eq!(s.total_ops, 1);
    assert_eq!(s.standard_gate_counts, [(StandardGate::GPhase, 1)]);
    assert_eq!(
        s.single_qubit_gates + s.two_qubit_gates + s.multi_qubit_gates,
        0
    );
}

#[test]
fn controlled_phases_synchronize_all_control_groups() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 3, S).unwrap();
    let control = |i| {
        Modifier::Controls(vec![Control {
            qubit: q(i),
            value: i != 0,
        }])
    };
    let mut entry = b.entry();
    entry.push(phase(vec![control(0)])).unwrap();
    entry
        .push(phase(vec![control(1), Modifier::Inv, control(0)]))
        .unwrap();
    entry
        .push(phase(vec![control(1), control(0), control(2)]))
        .unwrap();
    entry.measure(QubitId::new(2), None, S).unwrap();
    let s = stats(b);
    assert_eq!(s.depth, DepthEstimate::Exact(4));
    assert_eq!(
        (s.single_qubit_gates, s.two_qubit_gates, s.multi_qubit_gates),
        (1, 1, 1)
    );
    assert_eq!(s.standard_gate_counts, [(StandardGate::GPhase, 3)]);
}

#[test]
fn barriers_only_synchronize_selected_layers_in_dense_and_sparse_storage() {
    for width in [4, 5000, u32::MAX] {
        let mut b = IrBuilder::new();
        b.add_qreg("q", width, S).unwrap();
        let mut entry = b.entry();
        entry.reset(QubitId::new(0), S).unwrap();
        entry.barrier(BarrierTargets::Prefix(2), S).unwrap();
        entry.measure(QubitId::new(1), None, S).unwrap();
        entry
            .barrier(BarrierTargets::Qubits(vec![q(1), q(2)]), S)
            .unwrap();
        entry.reset(QubitId::new(2), S).unwrap();
        entry.barrier(BarrierTargets::Prefix(0), S).unwrap();
        entry.reset(QubitId::new(3), S).unwrap();
        entry.barrier(BarrierTargets::All, S).unwrap();
        entry.reset(QubitId::new(3), S).unwrap();
        let mut options = VerifyOptions::default();
        options.max_qubits = width;
        let ir = b.build_verified(&options).unwrap();
        let s = analyze_stats(&ir, &StatsOptions::default()).unwrap();
        assert_eq!(s.depth, DepthEstimate::Exact(4));
        assert_eq!((s.reset_count, s.measure_count, s.barrier_count), (4, 1, 4));
    }
}

#[test]
fn user_calls_are_one_layer_and_counts_follow_declaration_order() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, S).unwrap();
    let empty = b
        .define_composite("empty", vec![], vec!["a".into()], vec![], S)
        .unwrap();
    let opaque = b
        .declare_opaque("black_box", vec![], vec!["a".into()], S)
        .unwrap();
    for id in [opaque, empty, opaque] {
        b.entry()
            .gate(GateTarget::User(id), vec![], &[QubitId::new(0)], S)
            .unwrap();
    }
    let s = stats(b);
    assert_eq!(s.depth, DepthEstimate::Exact(3));
    assert_eq!(s.user_gate_counts, [(empty, 1), (opaque, 2)]);
    assert_eq!((s.num_gate_defs, s.num_opaque_defs), (1, 1));
}

#[test]
fn both_branch_bodies_count_once_and_preclude_exact_depth() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, S).unwrap();
    b.add_bit("c", S).unwrap();
    b.add_bit_reg("r", 5, S).unwrap();
    let cond = b.expr(ExprNode::Bool(true, S)).unwrap();
    let left = b.add_block(S).unwrap();
    let right = b.add_block(S).unwrap();
    b.block(left, S).unwrap().reset(QubitId::new(0), S).unwrap();
    b.block(right, S)
        .unwrap()
        .measure(QubitId::new(0), None, S)
        .unwrap();
    b.entry().if_else(cond, left, Some(right), S).unwrap();
    let s = stats(b);
    assert_eq!(s.depth, DepthEstimate::Dynamic);
    assert_eq!((s.num_vars, s.num_clbits, s.num_qregs), (2, 6, 1));
    assert_eq!((s.num_blocks, s.total_ops, s.control_flow_ops), (3, 3, 1));
    assert_eq!((s.reset_count, s.measure_count), (1, 1));
}

fn assert_work_boundary(b: IrBuilder, cost: usize) {
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    let mut options = StatsOptions::default();
    options.max_work = cost;
    analyze_stats(&ir, &options).unwrap();
    options.max_work -= 1;
    assert_eq!(
        analyze_stats(&ir, &options),
        Err(StatsError::ResourceLimit {
            limit: cost - 1,
            span: S
        })
    );
}

#[test]
fn repeated_partial_prefix_scans_are_billed_even_when_layers_are_zero() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 100_001, S).unwrap();
    for span in [Span::DUMMY, S] {
        b.entry()
            .barrier(BarrierTargets::Prefix(100_000), span)
            .unwrap();
    }
    assert_work_boundary(b, 2 + 2 * 100_001);
}

#[test]
fn modifiers_without_qubit_operands_still_consume_work() {
    let mut b = IrBuilder::new();
    b.entry().push(phase(vec![Modifier::Inv; 100])).unwrap();
    assert_work_boundary(b, 102);
}

#[test]
fn eager_layer_initialization_charges_each_slot_before_allocation() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 4096, S).unwrap();
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    let mut options = StatsOptions::default();
    options.max_work = 4096;
    assert_eq!(
        analyze_stats(&ir, &options),
        Err(StatsError::ResourceLimit {
            limit: 4096,
            span: Span::DUMMY,
        })
    );
    options.max_work = 4096 + 2;
    assert_eq!(
        analyze_stats(&ir, &options).unwrap().depth,
        DepthEstimate::Exact(0)
    );
}

#[test]
fn sparse_promotion_charges_initialization_and_copy_at_triggering_operation() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1_000_000, S).unwrap();
    for i in 0..4097 {
        b.entry().reset(QubitId::new(i), Span::DUMMY).unwrap();
    }
    b.entry().reset(QubitId::new(0), S).unwrap();
    assert_work_boundary(b, 2 + 4098 + 1_000_000 + 4097);

    let mut b = IrBuilder::new();
    b.add_qreg("q", 5000, S).unwrap();
    b.entry()
        .reset(QubitId::new(0), Span::DUMMY)
        .unwrap()
        .barrier(BarrierTargets::Prefix(4097), S)
        .unwrap();
    assert_work_boundary(b, 2 + 2 + 4097 + 5000 + 1);
}
