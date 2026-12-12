use qasmkit::{common, ir, qasm2};

#[test]
fn old_and_new_integer_paths_share_one_type() {
    let text = "340282366920938463463374607431768211456";
    let from_module: qasm2::bigint::UnsignedInt = text.parse().unwrap();
    let from_frontend: qasm2::UnsignedInt = from_module;
    let shared: common::UnsignedInt = from_frontend;
    assert_eq!(shared.as_str(), text);
    let err: qasm2::ParseUnsignedIntError = "-1".parse::<common::UnsignedInt>().unwrap_err();
    let _: common::ParseUnsignedIntError = err;
    let mut b = ir::IrBuilder::new();
    let span = common::Span::DUMMY;
    let c = b.add_bit_reg("c", 1, span).unwrap();
    let lhs = b.expr(ir::ExprNode::Var(c, span)).unwrap();
    let rhs = b.expr(ir::ExprNode::UnsignedInt(shared, span)).unwrap();
    let test = b
        .expr(ir::ExprNode::Binary {
            op: ir::BinaryOp::Eq,
            lhs,
            rhs,
            span,
        })
        .unwrap();
    let branch = b.add_block(span).unwrap();
    b.entry().if_else(test, branch, None, span).unwrap();
    let checked = b.build_verified(&ir::VerifyOptions::default()).unwrap();
    assert_eq!(checked.capabilities(), ir::IrCapabilities::FORWARD_BRANCH);
    assert_eq!(checked.profile(), ir::IrProfile::DynamicFeedback);
}

#[test]
fn qasm2_ir_round_trip_through_facade() {
    let source = "OPENQASM 2.0; qreg q[2]; CX q[0],q[1];";
    let input = qasm2::analyze("input.qasm", source)
        .into_verified()
        .unwrap();
    let options = qasm2::ToIrOptions::default();
    let circuit: ir::VerifiedIr = input.to_ir(&options).unwrap();
    let output = qasm2::from_ir(&circuit, &qasm2::FromIrOptions::default()).unwrap();
    assert!(!output.has_phase_loss());
    let emitted = qasm2::emit(&output.into_program()).unwrap();
    let reparsed = qasm2::analyze("output.qasm", &emitted)
        .into_verified()
        .unwrap();
    let round_trip = qasm2::to_ir(&reparsed, &options).unwrap();
    assert_eq!(round_trip.num_qubits(), 2);
    assert_eq!(round_trip.block(round_trip.entry()).unwrap().ops.len(), 1);
}
