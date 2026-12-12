use qasmkit_common::{SourceId, Span};
use qasmkit_ir::*;

const S: Span = Span::new(SourceId::SYNTHETIC, 11, 15);

#[test]
fn register_bounds_and_overflow_preserve_builder_state() {
    let mut b = IrBuilder::new();
    let empty = b.add_qreg("empty", 0, S).unwrap();
    assert_eq!(b.qubit(empty, 0, S).unwrap_err().code, "IR005");
    let first = b.add_qreg("first", u32::MAX - 1, S).unwrap();
    let err = b.add_qreg("overflow", 2, S).unwrap_err();
    assert_eq!((err.code, err.span), ("IR001", S));
    let last = b.add_qreg("last", 1, S).unwrap();
    assert_eq!(last.index(), 2);
    assert_eq!(b.qubit(last, 0, S).unwrap(), QubitId::new(u32::MAX - 1));
    assert!(b.qubit(first, u32::MAX - 1, S).is_err());
    assert!(b.qubit(QubitRegId::new(3), 0, S).is_err());
    assert_eq!(b.build().num_qubits, u32::MAX);
}

#[test]
fn gate_body_and_condition_share_the_program_expression_pool() -> Result<(), IrError> {
    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 1, S)?;
    let bit = b.qubit(q, 0, S)?;
    let var = b.add_bit_reg("c", 1, S)?;
    b.add_bit_reg("zero", 0, S)?;
    let angle = b.expr(ExprNode::GateParam(GateParamId::new(0), S))?;
    let gate = b.define_gate(GateDef {
        name: "rotate".into(),
        params: vec!["theta".into()],
        qubits: vec!["a".into()],
        kind: GateDefKind::Composite {
            body: vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::Rx),
                modifiers: vec![],
                params: vec![Param::Expr(angle)],
                targets: vec![GateQubitId::new(0)],
                span: S,
            }],
        },
        span: S,
    })?;
    let branch = b.add_block(S)?;
    b.block(branch, S)?.reset(bit, S)?;
    let mut entry = b.entry();
    let cond = entry.expr(ExprNode::Bool(true, S))?;
    assert_ne!(cond, angle);
    entry
        .gate(GateTarget::User(gate), vec![Param::Float(0.5)], &[bit], S)?
        .barrier(BarrierTargets::All, S)?
        .measure(bit, Some(ClbitRef { var, index: 0 }), S)?
        .if_else(cond, branch, None, S)?;
    b.build_verified(&VerifyOptions::default()).unwrap();
    Ok(())
}

#[test]
fn invalid_block_access_fails_immediately_but_raw_operands_are_verified_later() {
    let mut b = IrBuilder::new();
    let err = b.block(BlockId::new(1), S).unwrap_err();
    assert_eq!((err.code, err.span), ("IR005", S));
    b.entry().reset(QubitId::new(0), S).unwrap();
    let errors = b.build_verified(&VerifyOptions::default()).unwrap_err();
    assert!(errors.iter().any(|e| e.code == "IR005" && e.span == S));
}
