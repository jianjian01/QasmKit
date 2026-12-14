use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, IrBuilder};
use qasmkit_sim::{
    CompileOptions, Pauli, PauliTerm, Precision, ResourceLimits, RunOptions, Simulator,
};

#[test]
fn one_shot_statevector_expectation_and_sampling_helpers() {
    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 2, Span::DUMMY).unwrap();
    let q0 = b.qubit(q, 0, Span::DUMMY).unwrap();
    let q1 = b.qubit(q, 1, Span::DUMMY).unwrap();
    b.entry().h(q0).unwrap().cx(q0, q1).unwrap();
    let unitary_ir = b.build_verified_default().unwrap();

    let sim = Simulator::default();
    let sv = sim.statevector(&unitary_ir).unwrap();
    assert!((sv.probability(0).unwrap() - 0.5).abs() < 1e-12);
    assert!((sv.probability(3).unwrap() - 0.5).abs() < 1e-12);

    let sim32 = Simulator::new(
        CompileOptions::fast().with_precision(Precision::Single),
        ResourceLimits::default().with_max_threads(2),
    );
    let sv32 = sim32.statevector_single(&unitary_ir).unwrap();
    assert!((sv32.probability(0).unwrap() - 0.5).abs() < 1e-6);

    let zz: PauliTerm = "Z0 Z1".parse().unwrap();
    let z0 = PauliTerm::single(0, Pauli::Z);
    assert!((sim.expectation_ir(&unitary_ir, &[zz]).unwrap() - 1.0).abs() < 1e-12);
    assert!(sim.expectation_ir(&unitary_ir, &[z0]).unwrap().abs() < 1e-12);

    let weighted: PauliTerm = "-0.5 X0 Y1".parse().unwrap();
    assert_eq!(weighted.coefficient, -0.5);
    assert_eq!(weighted.factors, vec![(0, Pauli::X), (1, Pauli::Y)]);
    assert!("".parse::<PauliTerm>().is_err());
    assert!("Q0".parse::<PauliTerm>().is_err());
    assert!("Z".parse::<PauliTerm>().is_err());

    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 2, Span::DUMMY).unwrap();
    let q0 = b.qubit(q, 0, Span::DUMMY).unwrap();
    let q1 = b.qubit(q, 1, Span::DUMMY).unwrap();
    let c = b.add_bit_reg("c", 2, Span::DUMMY).unwrap();
    b.entry()
        .h(q0)
        .unwrap()
        .cx(q0, q1)
        .unwrap()
        .measure_to(q0, ClbitRef::new(c, 0))
        .unwrap()
        .measure_to(q1, ClbitRef::new(c, 1))
        .unwrap();
    let bell_ir = b.build_verified_default().unwrap();

    let run = RunOptions::new(256).with_seed(42);
    let stab = sim.sample_stabilizer(&bell_ir, &run).unwrap();
    assert_eq!(stab.total_shots(), 256);
    assert!(stab.most_probable().is_some());
    assert_eq!(stab.counts_by_bitstring().len(), 2);

    let auto = sim.sample_auto(&bell_ir, &run).unwrap();
    assert_eq!(auto.total_shots(), 256);

    // Non-Clifford circuit falls back to statevector sampling in sample_auto.
    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 1, Span::DUMMY).unwrap();
    let q0 = b.qubit(q, 0, Span::DUMMY).unwrap();
    let c = b.add_bit_reg("c", 1, Span::DUMMY).unwrap();
    b.entry()
        .ry(0.7, q0)
        .unwrap()
        .measure_to(q0, ClbitRef::new(c, 0))
        .unwrap();
    let non_clifford = b.build_verified_default().unwrap();
    let auto_nc = sim.sample_auto(&non_clifford, &run).unwrap();
    assert_eq!(auto_nc.total_shots(), 256);
}
