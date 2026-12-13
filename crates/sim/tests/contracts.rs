use qasmkit_common::{SourceId, Span};
use qasmkit_ir::{
    BarrierTargets, BinaryOp, Control, ExprNode, GateTarget, InlineError, IrBuilder, IrError,
    Modifier, Op, Param, QubitOperand, StandardGate::*, VerifiedIr, VerifyOptions,
};
use qasmkit_sim::{
    CompileOptions, Complex, OutputKind::Statevector as Full, ResourceLimits, SimError, Simulator,
    Statevector,
};

const S: Span = Span::new(SourceId::new(1), 3, 9);

fn circuit(width: u32) -> VerifiedIr {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", width, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    b.entry()
        .gate(GateTarget::Standard(X), vec![], &[q], S)
        .unwrap()
        .barrier(BarrierTargets::All, S)
        .unwrap();
    b.build_verified(&Default::default()).unwrap()
}
fn simulator(limits: ResourceLimits) -> Simulator {
    Simulator::new(Default::default(), limits)
}

#[test]
fn basis_order_and_invalid_calls_are_atomic() {
    let mut state = Statevector::zero(3).unwrap();
    assert_eq!(state.num_qubits(), 3);
    state.apply(X, &[], &[0]).unwrap();
    state.apply(Cx, &[], &[2, 0]).unwrap();
    assert_eq!(state.probability(1).unwrap(), 1.);
    state.apply(Cx, &[], &[0, 2]).unwrap();
    assert_eq!(state.probability(5).unwrap(), 1.);
    assert!(state.probability(8).is_err());
    let before = state.amplitudes().to_vec();
    for bad in [
        state.apply(Cx, &[], &[0, 0]),
        state.apply(Rz, &[f64::NAN], &[1]),
        state.apply(H, &[], &[usize::MAX]),
        state.apply(U, &[], &[0]),
    ] {
        assert!(bad.is_err());
    }
    assert_eq!(before, state.amplitudes());
    let probs = state.probabilities().unwrap();
    assert_eq!(probs[5], 1.);
    assert_eq!(probs.iter().sum::<f64>(), 1.);
}

#[test]
fn invalid_states_and_widths_fail_without_large_allocations() {
    for data in [
        vec![],
        vec![Complex::ONE; 3],
        vec![Complex::ZERO],
        vec![Complex::ONE; 2],
        vec![Complex::new(f64::NAN, 0.)],
        vec![Complex::new(0., f64::INFINITY)],
    ] {
        assert!(Statevector::from_amplitudes(data).is_err());
    }
    for n in [usize::BITS as usize - 1, usize::BITS as usize, usize::MAX] {
        assert!(matches!(Statevector::zero(n), Err(SimError::Overflow)));
    }
    let mut limits = ResourceLimits::default();
    limits.max_bytes = 16;
    let zero = Statevector::zero_with_limits(0, limits).unwrap();
    assert_eq!(zero.amplitudes(), &[Complex::ONE]);
    assert!(zero.probabilities().is_err());
    assert!(Statevector::zero_with_limits(1, limits).is_err());
    assert!(Simulator::default().compile(&circuit(128), Full).is_err());
}

#[test]
fn cross_instance_limits_and_exact_peak() {
    let sim = Simulator::default();
    let plan = sim.compile(&circuit(3), Full).unwrap();
    assert_eq!(plan.spans(), &[S]);
    assert_eq!(plan.num_qubits(), 3);
    assert_eq!(plan.estimated_ir_bytes(), 0);
    let e = sim.estimate_resources(&plan).unwrap();
    assert_eq!((e.state_bytes, e.execution_work), (128, 25));
    assert_eq!(e.peak_bytes, e.state_bytes + e.plan_bytes);
    let mut exact = e.limits;
    exact.max_bytes = e.peak_bytes;
    exact.max_output_bytes = e.state_bytes;
    exact.max_execution_work = e.execution_work;
    assert_eq!(
        simulator(exact)
            .evolve(&plan)
            .unwrap()
            .probability(1)
            .unwrap(),
        1.
    );
    for field in 0..3 {
        let mut tighter = exact;
        match field {
            0 => tighter.max_bytes -= 1,
            1 => tighter.max_output_bytes -= 1,
            _ => tighter.max_execution_work -= 1,
        }
        let other = simulator(tighter);
        let constrained = other.compile(&circuit(3), Full).unwrap();
        for (executor, p) in [(&sim, &constrained), (&other, &plan)] {
            let estimate = executor.estimate_resources(p).unwrap();
            assert_eq!(estimate.limits, tighter);
            assert!(estimate.check().is_err());
            assert!(matches!(executor.evolve(p), Err(SimError::Limit { .. })));
        }
    }
}

#[test]
fn compile_budgets_and_oversized_execution() {
    let mut opts = CompileOptions::default();
    opts.max_work = 0;
    let ir = circuit(2);
    assert!(
        Simulator::new(opts, Default::default())
            .compile(&ir, Full)
            .is_err()
    );
    let mut opts = CompileOptions::default();
    opts.max_instructions = 0;
    assert!(
        Simulator::new(opts, Default::default())
            .compile(&ir, Full)
            .is_err()
    );
    let mut limits = ResourceLimits::default();
    limits.max_bytes = 1;
    assert!(simulator(limits).compile(&ir, Full).is_err());
    let sim = Simulator::default();
    let p = sim.compile(&circuit(25), Full).unwrap();
    assert!(matches!(sim.evolve(&p), Err(SimError::Limit { .. })));
}

#[test]
fn zero_width_phase_and_integer_arithmetic() {
    let mut b = IrBuilder::new();
    let lhs = b.expr(ExprNode::Int(3, S)).unwrap();
    let rhs = b.expr(ExprNode::Int(2, S)).unwrap();
    let id = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(GateTarget::Standard(GPhase), vec![Param::Expr(id)], &[], S)
        .unwrap();
    let sim = Simulator::default();
    let plan = sim
        .compile(&b.build_verified(&Default::default()).unwrap(), Full)
        .unwrap();
    let state = sim.evolve(&plan).unwrap();
    assert_eq!(state.amplitudes(), &[Complex::new(1f64.cos(), 1f64.sin())]);
}

#[test]
fn inspection_only_nonfinite_input_never_executes() {
    let mut verify = VerifyOptions::default();
    verify.allow_non_finite_const = true;
    for expr in [false, true] {
        let mut b = IrBuilder::new();
        let angle = if expr {
            Param::Expr(b.expr(ExprNode::Float(f64::INFINITY, S)).unwrap())
        } else {
            Param::Float(f64::INFINITY)
        };
        b.entry()
            .gate(GateTarget::Standard(GPhase), vec![angle], &[], S)
            .unwrap();
        let ir = b.build_verified(&verify).unwrap();
        assert!(Simulator::default().compile(&ir, Full).is_err());
    }
}

#[test]
fn inline_diagnostics_are_lossless() {
    for errors in [
        vec![],
        vec![
            IrError::new("IR017", S, "first"),
            IrError::new("IR018", Span::DUMMY, "second"),
        ],
    ] {
        let inline = InlineError::Verification(errors);
        let expected = inline.to_diagnostics();
        let err = SimError::from(inline);
        assert_eq!(err.to_diagnostics(), expected);
        assert!(std::error::Error::source(&err).is_some());
    }
}

#[test]
fn controlled_phase_with_negative_power_stays_relative() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    b.entry()
        .gate(GateTarget::Standard(H), vec![], &[q], S)
        .unwrap()
        .push(Op::GateCall {
            target: GateTarget::Standard(GPhase),
            modifiers: vec![
                Modifier::Controls(vec![Control::negative(QubitOperand::Static(q))]),
                Modifier::Pow(Param::Float(-2.)),
            ],
            params: vec![Param::Float(0.25)],
            targets: vec![],
            span: S,
        })
        .unwrap();
    let sim = Simulator::default();
    let plan = sim
        .compile(&b.build_verified(&Default::default()).unwrap(), Full)
        .unwrap();
    assert!(plan.estimated_ir_bytes() > 0);
    let h = std::f64::consts::FRAC_1_SQRT_2;
    for _ in 0..2 {
        let state = sim.evolve(&plan).unwrap();
        let a = state.amplitudes();
        assert!((a[0].re - h * 0.5f64.cos()).abs() < 1e-12);
        assert!((a[0].im + h * 0.5f64.sin()).abs() < 1e-12);
        assert!((a[1].re - h).abs() < 1e-12 && a[1].im.abs() < 1e-12);
    }
}

#[test]
fn inline_expansion_is_capped_before_building_the_plan() {
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(r, 0, S).unwrap();
    b.entry()
        .push(Op::GateCall {
            target: GateTarget::Standard(X),
            modifiers: vec![Modifier::Pow(Param::Float(1024.))],
            targets: vec![QubitOperand::Static(q)],
            params: vec![],
            span: S,
        })
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut limits = ResourceLimits::default();
    limits.max_bytes = 4096;
    let err = simulator(limits).compile(&ir, Full).unwrap_err();
    assert!(
        matches!(err, SimError::Inline(InlineError::ResourceLimit { .. })),
        "{err}"
    );
    assert!(Simulator::default().compile(&ir, Full).is_ok());
}

#[test]
fn direct_gate_charges_dispatch_before_mutating() {
    let mut limits = ResourceLimits::default();
    limits.max_execution_work = 2;
    let mut state = Statevector::zero_with_limits(1, limits).unwrap();
    assert!(matches!(
        state.apply(H, &[], &[0]),
        Err(SimError::Limit { required: 3, .. })
    ));
    assert_eq!(state.amplitudes(), &[Complex::ONE, Complex::ZERO]);
}

#[test]
fn reachable_opaque_gate_preserves_inline_error() {
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(r, 0, S).unwrap();
    let gate = b
        .declare_opaque("unknown", vec![], vec!["a".into()], S)
        .unwrap();
    b.entry()
        .gate(GateTarget::User(gate), vec![], &[q], S)
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let err = Simulator::default().compile(&ir, Full).unwrap_err();
    assert!(matches!(
        err,
        SimError::Inline(InlineError::UnsupportedBasis { span: S, .. })
    ));
}

#[test]
fn simulator_errors_preserve_codes_and_source_locations() {
    use qasmkit_common::Diagnostic;
    let reason = "unsupported gate";
    let err = SimError::Unsupported { reason, span: S };
    assert_eq!(
        err.to_diagnostics(),
        [Diagnostic::error(reason)
            .with_code("SIM001")
            .with_primary_label(S, reason)]
    );
    let expr = IrError::new("IR017", S, "invalid expression");
    let expected = expr.to_diagnostic();
    assert_eq!(SimError::Expression(expr).to_diagnostics(), [expected]);
    for err in [
        SimError::Invalid("invalid state"),
        SimError::Overflow,
        SimError::Allocation,
        SimError::Limit {
            resource: "shots",
            required: 2,
            limit: 1,
        },
        SimError::Norm {
            squared: 2.,
            tolerance: 1e-9,
        },
    ] {
        assert_eq!(
            err.to_diagnostics(),
            [Diagnostic::error(err.to_string()).with_code("SIM002")]
        );
    }
}

#[test]
fn hardware_bindings_leave_logical_order_unchanged() {
    let mut program = circuit(2).into_program();
    program.hardware_qubits = vec![Some(42), Some(0)];
    let ir = program.into_verified(&Default::default()).unwrap();
    assert!(
        ir.capabilities()
            .contains(qasmkit_ir::IrCapabilities::HARDWARE_QUBITS)
    );
    let sim = Simulator::default();
    let state = sim.evolve(&sim.compile(&ir, Full).unwrap()).unwrap();
    assert_eq!(state.probabilities().unwrap(), [0., 1., 0., 0.]);
}

#[test]
fn empty_circuit_samples_and_rebinds() {
    use qasmkit_sim::OutputKind::{Samples, StabilizerSamples};
    let ir = IrBuilder::new()
        .build_verified(&Default::default())
        .unwrap();
    let sim = Simulator::default();
    for kind in [Samples, StabilizerSamples] {
        let plan = sim.compile(&ir, kind).unwrap();
        let result = sim.run(&plan, &Default::default()).unwrap();
        assert_eq!(result.counts.len(), 1);
        assert_eq!(result.counts[0].0.width(), 0);
        assert_eq!(result.counts[0].1, 1);
        assert_eq!(result.metadata.execution_width, 0);
    }
    let mut sweep = sim.compile_parameterized(&ir, Full).unwrap();
    let state = sim.evolve(sweep.bind(&[]).unwrap()).unwrap();
    assert_eq!(state.amplitudes(), &[Complex::new(1., 0.)]);
}

#[test]
fn stabilizer_executes_clifford_modifiers() {
    use qasmkit_ir::{ClbitRef, StandardGate::S as Phase};
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 4, S).unwrap();
    let out = b.add_bit_reg("out", 3, S).unwrap();
    let control = b.qubit(reg, 3, S).unwrap();
    b.entry()
        .gate(GateTarget::Standard(X), vec![], &[control], S)
        .unwrap();
    // Each modified gate, together with the optional Sdg, acts as Z between two H gates.
    for (i, (gate, modifier)) in [
        (Phase, Modifier::Inv),
        (Phase, Modifier::Pow(Param::Float(2.))),
        (
            Z,
            Modifier::Controls(vec![Control::positive(QubitOperand::Static(control))]),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let q = b.qubit(reg, i as u32, S).unwrap();
        b.entry()
            .gate(GateTarget::Standard(H), vec![], &[q], S)
            .unwrap()
            .push(Op::GateCall {
                target: GateTarget::Standard(gate),
                modifiers: vec![modifier],
                params: vec![],
                targets: vec![QubitOperand::Static(q)],
                span: S,
            })
            .unwrap();
        if i == 0 {
            b.entry()
                .gate(GateTarget::Standard(Sdg), vec![], &[q], S)
                .unwrap();
        }
        b.entry()
            .gate(GateTarget::Standard(H), vec![], &[q], S)
            .unwrap()
            .measure(q, Some(ClbitRef::new(out, i as u32)), S)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let sim = Simulator::default();
    let plan = sim
        .compile(&ir, qasmkit_sim::OutputKind::StabilizerSamples)
        .unwrap();
    let mut run = qasmkit_sim::RunOptions::default();
    run.shots = 64;
    let result = sim.run(&plan, &run).unwrap();
    assert_eq!(result.counts[0].0.to_string(), "111");
    assert_eq!(result.counts[0].1, run.shots);
}
