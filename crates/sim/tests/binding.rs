use qasmkit_common::Span;
use qasmkit_ir::{
    BinaryOp, BlockId, ExprId, ExprNode, GateBodyOp, GateParamId, GateQubitId, GateTarget,
    IrBuilder, Modifier, Param, StandardGate, VerifiedIr,
};
use qasmkit_sim::{
    CompileOptions,
    OutputKind::Statevector,
    ParameterSlot::{self, Expression, Gate},
    ResourceLimits, SimError, Simulator,
};
use std::f64::consts::PI;

const S: Span = Span::DUMMY;

fn rotations() -> (VerifiedIr, ParameterSlot, ParameterSlot) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    let leaf = b.expr(ExprNode::Float(0., S)).unwrap();
    let two = b.expr(ExprNode::Float(2., S)).unwrap();
    let product = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Mul,
            lhs: leaf,
            rhs: two,
            span: S,
        })
        .unwrap();
    for param in [Param::Float(PI), Param::Expr(product)] {
        b.entry()
            .gate(GateTarget::Standard(StandardGate::Ry), vec![param], &[q], S)
            .unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let gate = Gate {
        block: ir.entry(),
        operation: 0,
        parameter: 0,
    };
    (ir, gate, Expression(leaf))
}

#[test]
fn partial_bindings_rebuild_fused_gates_and_preserve_existing_plans() {
    let (ir, gate, leaf) = rotations();
    let mut options = CompileOptions::default();
    options.fusion = true;
    let sim = Simulator::new(options, Default::default());
    let original = sim.compile_bound(&ir, Statevector, &[]).unwrap();
    for (bindings, expected) in [
        (vec![(leaf, PI / 2.)], 0.),
        (vec![(leaf, PI / 2.), (gate, 0.)], 1.),
        (vec![(gate, 0.)], 0.),
    ] {
        let plan = sim.compile_bound(&ir, Statevector, &bindings).unwrap();
        assert_eq!(plan.kernel_count(), 1);
        assert!((sim.evolve(&plan).unwrap().probability(1).unwrap() - expected).abs() < 1e-12);
    }
    assert_eq!(ir, rotations().0);
    assert!((sim.evolve(&original).unwrap().probability(1).unwrap() - 1.).abs() < 1e-12);
}

#[test]
fn binding_precedes_composite_expansion_and_inverse() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    let arg = b.expr(ExprNode::GateParam(GateParamId::new(0), S)).unwrap();
    let id = b
        .define_composite(
            "turn",
            vec!["a".into()],
            vec!["t".into()],
            vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::Ry),
                modifiers: vec![Modifier::Inv],
                params: vec![Param::Expr(arg)],
                targets: vec![GateQubitId::new(0)],
                span: S,
            }],
            S,
        )
        .unwrap();
    b.entry()
        .gate(GateTarget::User(id), vec![Param::Float(0.)], &[q], S)
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Ry),
            vec![Param::Float(PI / 2.)],
            &[q],
            S,
        )
        .unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let slot = Gate {
        block: ir.entry(),
        operation: 0,
        parameter: 0,
    };
    let sim = Simulator::default();
    let plan = sim
        .compile_bound(&ir, Statevector, &[(slot, PI / 2.)])
        .unwrap();
    assert!(sim.evolve(&plan).unwrap().probability(1).unwrap() < 1e-12);
}

#[test]
fn rejects_invalid_slots_values_duplicates_and_insufficient_budget() {
    let (ir, gate, leaf) = rotations();
    let sim = Simulator::default();
    for bindings in [
        vec![(gate, 1.), (leaf, 2.), (gate, 3.)],
        vec![(gate, f64::NAN)],
        vec![(leaf, f64::INFINITY)],
        vec![(Expression(ExprId::new(2)), 1.)],
        vec![(Expression(ExprId::new(u32::MAX)), 1.)],
        vec![(
            Gate {
                block: ir.entry(),
                operation: 1,
                parameter: 0,
            },
            1.,
        )],
        vec![(
            Gate {
                block: BlockId::new(u32::MAX),
                operation: 0,
                parameter: 0,
            },
            1.,
        )],
    ] {
        assert!(matches!(
            sim.compile_bound(&ir, Statevector, &bindings),
            Err(SimError::Invalid(_))
        ));
    }
    let mut limits = ResourceLimits::default();
    limits.max_bytes = 64;
    let limited = Simulator::new(Default::default(), limits);
    assert!(matches!(
        limited.compile_bound(&ir, Statevector, &[(leaf, 1.)]),
        Err(SimError::Limit {
            resource: "compile bytes",
            ..
        })
    ));
}

#[test]
fn bound_amplitudes_and_observables_match_unfused_double() {
    use qasmkit_sim::{Pauli, PauliTerm, Precision, Statevector as Reference};
    let (ir, gate, leaf) = rotations();
    let terms = [
        PauliTerm::new(0.75, vec![(0, Pauli::X)]),
        PauliTerm::new(-1.25, vec![(0, Pauli::Z)]),
    ];
    for (a, b) in [(0.13, -0.72), (-PI, 0.), (PI / 3., PI / 5.)] {
        let mut state = Reference::zero(1).unwrap();
        for angle in [a, 2. * b] {
            state.apply(StandardGate::Ry, &[angle], &[0]).unwrap();
        }
        let expected = 0.75 * (a + 2. * b).sin() - 1.25 * (a + 2. * b).cos();
        for (precision, tol) in [(Precision::Single, 1e-6), (Precision::Double, 1e-12)] {
            let mut opts = CompileOptions::default();
            opts.fusion = true;
            opts.precision = precision;
            let sim = Simulator::new(opts, Default::default());
            let plan = sim
                .compile_bound(&ir, Statevector, &[(gate, a), (leaf, b)])
                .unwrap();
            let actual = sim.expectation(&plan, &terms).unwrap();
            assert!((actual - expected).abs() < tol);
            assert!((actual - state.expectation(&terms).unwrap()).abs() < tol);
            if precision == Precision::Double {
                for (x, y) in sim
                    .evolve(&plan)
                    .unwrap()
                    .amplitudes()
                    .iter()
                    .zip(state.amplitudes())
                {
                    assert!((x.re - y.re).abs() < tol && (x.im - y.im).abs() < tol);
                }
            }
        }
    }
}

#[test]
fn reusable_bindings_are_atomic_and_omissions_restore_defaults() {
    let (ir, gate, leaf) = rotations();
    let mut opts = CompileOptions::default();
    opts.fusion = true;
    let sim = Simulator::new(opts, Default::default());
    let mut sweep = sim.compile_parameterized(&ir, Statevector).unwrap();
    let ptr = sweep.plan().spans().as_ptr();
    for values in [
        vec![(leaf, 0.21), (gate, -0.6)],
        vec![(leaf, 0.72)],
        vec![],
        vec![(gate, 0.)],
    ] {
        let expected = sim.compile_bound(&ir, Statevector, &values).unwrap();
        let bound = sweep.bind(&values).unwrap();
        assert_eq!(bound.spans().as_ptr(), ptr);
        for (a, b) in sim
            .evolve(&expected)
            .unwrap()
            .amplitudes()
            .iter()
            .zip(sim.evolve(bound).unwrap().amplitudes())
        {
            assert!((a.re - b.re).abs() < 1e-12 && (a.im - b.im).abs() < 1e-12);
        }
    }
    for invalid in [
        vec![(gate, PI), (leaf, f64::MAX)],
        vec![(gate, f64::NAN)],
        vec![(gate, PI), (gate, PI)],
        vec![(Expression(ExprId::new(2)), 1.)],
    ] {
        assert!(sweep.bind(&invalid).is_err());
        assert_eq!(
            sim.evolve(sweep.plan()).unwrap().probability(0).unwrap(),
            1.
        );
    }
    assert!(
        sim.compile_parameterized(&ir, qasmkit_sim::OutputKind::StabilizerSamples)
            .is_err()
    );
}

#[test]
fn static_sampling_reuses_compressed_targets_and_fused_neighbors() {
    use qasmkit_sim::{OutputKind::Samples, RunOptions};
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 40, S).unwrap();
    let q = b.qubit(reg, 39, S).unwrap();
    let c = b.add_bit("c", S).unwrap();
    for g in [
        StandardGate::H,
        StandardGate::H,
        StandardGate::Ry,
        StandardGate::X,
        StandardGate::X,
    ] {
        b.entry()
            .gate(
                GateTarget::Standard(g),
                vec![Param::Float(0.); g.num_params()],
                &[q],
                S,
            )
            .unwrap();
    }
    b.entry().measure_var(q, c, S).unwrap();
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut opts = CompileOptions::default();
    opts.fusion = true;
    opts.compress_qubits = true;
    let sim = Simulator::new(opts, Default::default());
    let mut sweep = sim.compile_parameterized(&ir, Samples).unwrap();
    assert_eq!(sweep.plan().kernel_count(), 3);
    let slot = Gate {
        block: ir.entry(),
        operation: 2,
        parameter: 0,
    };
    let mut run = RunOptions::default();
    run.memory = true;
    for theta in [PI, 0.37, 0.] {
        let bindings = [(slot, theta)];
        let reference = sim.compile_bound(&ir, Samples, &bindings).unwrap();
        let actual = sim.run(sweep.bind(&bindings).unwrap(), &run).unwrap();
        assert_eq!(actual.memory, sim.run(&reference, &run).unwrap().memory);
    }
}

#[test]
fn empty_bindings_reverify_nonfinite_literals() {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(reg, 0, S).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Ry),
            vec![Param::Float(0.)],
            &[q],
            S,
        )
        .unwrap();
    b.define_composite(
        "unused",
        vec![],
        vec!["t".into()],
        vec![GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::Ry),
            modifiers: vec![],
            params: vec![Param::Float(f64::NAN)],
            targets: vec![GateQubitId::new(0)],
            span: S,
        }],
        S,
    )
    .unwrap();
    let mut opts = qasmkit_ir::VerifyOptions::default();
    opts.allow_non_finite_const = true;
    let ir = b.build_verified(&opts).unwrap();
    let gate = Gate {
        block: ir.entry(),
        operation: 0,
        parameter: 0,
    };
    let sim = Simulator::default();
    sim.compile(&ir, Statevector).unwrap();
    for bindings in [vec![], vec![(gate, 0.)]] {
        assert!(matches!(
            sim.compile_bound(&ir, Statevector, &bindings),
            Err(SimError::Inline(qasmkit_ir::InlineError::Verification(_)))
        ));
    }
}

#[test]
fn split_fused_sweep_restores_each_components_parameters() {
    use qasmkit_sim::{OutputKind::Samples, RunOptions};
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 40, S).unwrap();
    let mut leaves = Vec::new();
    for (i, name) in [(3, "a"), (39, "b")] {
        let q = b.qubit(reg, i, S).unwrap();
        let c = b.add_bit(name, S).unwrap();
        for g in [StandardGate::H, StandardGate::H] {
            b.entry()
                .gate(GateTarget::Standard(g), vec![], &[q], S)
                .unwrap();
        }
        let leaf = b.expr(ExprNode::Float(0., S)).unwrap();
        leaves.push(leaf);
        for param in [Param::Float(0.), Param::Expr(leaf)] {
            b.entry()
                .gate(GateTarget::Standard(StandardGate::Ry), vec![param], &[q], S)
                .unwrap();
        }
        b.entry().measure_var(q, c, S).unwrap();
    }
    let ir = b.build_verified(&Default::default()).unwrap();
    let mut opts = CompileOptions::default();
    opts.fusion = true;
    opts.split_components = true;
    let sim = Simulator::new(opts, Default::default());
    let mut sweep = sim.compile_parameterized(&ir, Samples).unwrap();
    assert_eq!(sweep.plan().execution_width(), 1);
    assert_eq!(sweep.plan().kernel_count(), 6);
    let slot = |operation| Gate {
        block: ir.entry(),
        operation,
        parameter: 0,
    };
    let mut run = RunOptions::default();
    run.memory = true;
    for bindings in [
        vec![(slot(2), PI)],
        vec![(slot(7), PI)],
        vec![(Expression(leaves[1]), PI)],
        vec![(Expression(leaves[1]), PI), (slot(2), PI)],
        vec![],
    ] {
        let expected = sim.compile_bound(&ir, Samples, &bindings).unwrap();
        let actual = sweep.bind(&bindings).unwrap();
        assert_eq!(
            sim.run(actual, &run).unwrap().memory,
            sim.run(&expected, &run).unwrap().memory
        );
    }
}
