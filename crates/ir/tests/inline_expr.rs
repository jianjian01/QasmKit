use qasmkit_common::{SourceId, Span, UnsignedInt};
use qasmkit_ir::*;

const CALL: Span = Span::new(SourceId::ROOT, 100, 121);
const DEF: Span = Span::new(SourceId::ROOT, 7, 33);

fn halve(mut b: IrBuilder, arg: ExprId) -> VerifiedIr {
    b.add_qreg("q", 1, CALL).unwrap();
    let lhs = b
        .expr(ExprNode::GateParam(GateParamId::new(0), DEF))
        .unwrap();
    let rhs = b.expr(ExprNode::Int(2, DEF)).unwrap();
    let half = b
        .expr(ExprNode::Binary {
            op: BinaryOp::Div,
            lhs,
            rhs,
            span: DEF,
        })
        .unwrap();
    let gate = b
        .define_composite(
            "halve",
            vec!["x".into()],
            vec!["a".into()],
            vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::Rx),
                params: vec![Param::Expr(half)],
                modifiers: vec![],
                targets: vec![GateQubitId::new(0)],
                span: DEF,
            }],
            DEF,
        )
        .unwrap();
    b.entry()
        .push(Op::GateCall {
            target: GateTarget::User(gate),
            params: vec![Param::Expr(arg)],
            modifiers: vec![],
            targets: vec![QubitOperand::Static(QubitId::new(0))],
            span: CALL,
        })
        .unwrap();
    b.build_verified(&VerifyOptions::default()).unwrap()
}

#[test]
fn real_formal_promotes_the_result_of_integer_arithmetic() {
    for (op, expected) in [
        (BinaryOp::Div, 1.5),
        (BinaryOp::Rem, 0.5),
        (BinaryOp::Pow, 24.5),
        (BinaryOp::BitAnd, 1.0),
    ] {
        let mut b = IrBuilder::new();
        let lhs = b.expr(ExprNode::Int(7, CALL)).unwrap();
        let rhs = b.expr(ExprNode::Int(2, CALL)).unwrap();
        let arg = b
            .expr(ExprNode::Binary {
                op,
                lhs,
                rhs,
                span: CALL,
            })
            .unwrap();
        let ir = halve(b, arg);
        let out = inline_gates(&ir, &InlineOptions::default()).unwrap();
        assert_eq!(
            out.program().entry_block().unwrap().ops[0].parameters(),
            &[Param::Float(expected)],
            "{op:?}"
        );
    }
}

#[test]
fn real_mod_uses_euclidean_remainder_during_inlining() {
    let mut b = IrBuilder::new();
    b.add_qreg("q", 1, CALL).unwrap();
    let param = b
        .expr(ExprNode::GateParam(GateParamId::new(0), DEF))
        .unwrap();
    let sin = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Sin,
            args: vec![param],
            span: DEF,
        })
        .unwrap();
    let three = b.expr(ExprNode::Float(3.0, DEF)).unwrap();
    let modulo = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Mod,
            args: vec![sin, three],
            span: DEF,
        })
        .unwrap();
    let gate = b
        .define_composite(
            "modulo",
            vec!["a".into()],
            vec!["x".into()],
            vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::Rx),
                params: vec![Param::Expr(modulo)],
                modifiers: vec![],
                targets: vec![GateQubitId::new(0)],
                span: DEF,
            }],
            DEF,
        )
        .unwrap();
    b.entry()
        .push(Op::GateCall {
            target: GateTarget::User(gate),
            params: vec![Param::Float(-1.0)],
            modifiers: vec![],
            targets: vec![QubitOperand::Static(QubitId::new(0))],
            span: CALL,
        })
        .unwrap();
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    let out = inline_gates(&ir, &InlineOptions::default()).unwrap();
    let Param::Float(value) = out.program().entry_block().unwrap().ops[0].parameters()[0] else {
        panic!("expected a folded real parameter");
    };
    assert!(
        (value - 2.158_529_015_192_103_3).abs() < 1e-15,
        "unexpected parameter {value}"
    );
}

#[test]
fn wide_integer_copy_charges_digits_at_each_transfer() {
    let mut b = IrBuilder::new();
    let wide = UnsignedInt::from_decimal_str(&"9".repeat(4096)).unwrap();
    let bits = b.expr(ExprNode::UnsignedInt(wide, CALL)).unwrap();
    let count = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![bits],
            span: CALL,
        })
        .unwrap();
    let ir = halve(b, count);
    let mut options = InlineOptions::default();
    for limit in [2048, 6144] {
        options.max_work = limit;
        assert!(
            matches!(inline_gates(&ir,&options), Err(InlineError::ResourceLimit{kind:InlineLimitKind::Work,limit:actual,span:CALL,..}) if actual==limit)
        );
    }
    options.max_work = 9000;
    inline_gates(&ir, &options).unwrap();
}

#[test]
fn dynamic_chain_uses_linear_scratch_and_no_redundant_real_conversion() {
    let mut b = IrBuilder::new();
    let reg = b.add_bit_reg("c", 3, CALL).unwrap();
    let bits = b.expr(ExprNode::Var(reg, CALL)).unwrap();
    let mut arg = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![bits],
            span: CALL,
        })
        .unwrap();
    for _ in 0..64 {
        arg = b
            .expr(ExprNode::MathCall {
                func: MathFunc::Sin,
                args: vec![arg],
                span: CALL,
            })
            .unwrap();
    }
    let mut options = InlineOptions::default();
    options.max_generated_exprs = 140;
    let out = inline_gates(&halve(b, arg), &options).unwrap();
    assert_eq!(out.exprs().len(), 68);
}

fn empty_gate(
    mut b: IrBuilder,
    params: Vec<Param>,
    modifiers: Vec<Modifier<QubitOperand>>,
) -> Result<VerifiedIr, Vec<IrError>> {
    b.add_qreg("q", 1, CALL).unwrap();
    let gate = b
        .define_composite(
            "empty",
            (0..params.len()).map(|i| format!("p{i}")).collect(),
            vec!["a".into()],
            vec![],
            DEF,
        )
        .unwrap();
    b.entry()
        .push(Op::GateCall {
            target: GateTarget::User(gate),
            params,
            modifiers,
            targets: vec![QubitOperand::Static(QubitId::new(0))],
            span: CALL,
        })
        .unwrap();
    b.build_verified(&VerifyOptions::default())
}

#[test]
fn unused_arguments_preserve_integer_overflow_until_real_promotion() {
    for (last, safe) in [
        (ExprNode::Int(255, CALL), true),
        (ExprNode::Int(256, CALL), false),
        (ExprNode::Float(256.0, CALL), true),
    ] {
        let mut b = IrBuilder::new();
        let mut lhs = b.expr(ExprNode::Int(i64::MAX - 1023, CALL)).unwrap();
        for term in [
            ExprNode::Int(256, CALL),
            ExprNode::Int(256, CALL),
            ExprNode::Int(256, CALL),
            last,
        ] {
            let rhs = b.expr(term).unwrap();
            lhs = b
                .expr(ExprNode::Binary {
                    op: BinaryOp::Add,
                    lhs,
                    rhs,
                    span: CALL,
                })
                .unwrap();
        }
        let ir = empty_gate(b, vec![Param::Expr(lhs)], vec![]);
        if safe {
            let out = inline_gates(&ir.unwrap(), &InlineOptions::default()).unwrap();
            assert!(out.program().entry_block().unwrap().ops.is_empty());
        } else {
            assert!(
                ir.unwrap_err()
                    .iter()
                    .any(|e| e.code == "IR017" && e.span == CALL)
            );
        }
    }
}

#[test]
fn zero_power_charges_negation_chain_classification() {
    let mut b = IrBuilder::new();
    let reg = b.add_bit_reg("c", 3, CALL).unwrap();
    let bits = b.expr(ExprNode::Var(reg, CALL)).unwrap();
    let mut operand = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![bits],
            span: CALL,
        })
        .unwrap();
    for _ in 0..64 {
        operand = b
            .expr(ExprNode::Unary {
                op: UnaryOp::Neg,
                operand,
                span: CALL,
            })
            .unwrap();
    }
    let ir = empty_gate(
        b,
        vec![],
        vec![
            Modifier::Pow(Param::Float(0.0)),
            Modifier::Pow(Param::Expr(operand)),
        ],
    )
    .unwrap();
    let mut options = InlineOptions::default();
    options.max_work = 180;
    assert!(matches!(
        inline_gates(&ir, &options),
        Err(InlineError::ResourceLimit {
            kind: InlineLimitKind::Work,
            span: CALL,
            ..
        })
    ));
    options.max_work = 220;
    assert!(matches!(
        inline_gates(&ir, &options),
        Err(InlineError::UnsupportedModifier { span: CALL, .. })
    ));
}

#[test]
fn empty_gate_cannot_drop_a_total_dynamic_argument() {
    let mut b = IrBuilder::new();
    let reg = b.add_bit_reg("c", 3, CALL).unwrap();
    let bits = b.expr(ExprNode::Var(reg, CALL)).unwrap();
    let arg = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![bits],
            span: CALL,
        })
        .unwrap();
    let ir = empty_gate(b, vec![Param::Expr(arg)], vec![]).unwrap();
    assert!(matches!(
        inline_gates(&ir, &InlineOptions::default()),
        Err(InlineError::UnsupportedArgument { span: CALL })
    ));
}

#[test]
fn negation_overflow_is_rejected_before_angle_conversion_or_zero_elimination() {
    let neg_span = Span::new(SourceId::ROOT, 103, 107);
    for (exponent, code) in [(false, "IR017"), (true, "IR018")] {
        let mut b = IrBuilder::new();
        let operand = b.expr(ExprNode::Int(i64::MIN, CALL)).unwrap();
        let neg = b
            .expr(ExprNode::Unary {
                op: UnaryOp::Neg,
                operand,
                span: neg_span,
            })
            .unwrap();
        let arg = Param::Expr(neg);
        let result = if exponent {
            empty_gate(
                b,
                vec![],
                vec![Modifier::Pow(Param::Float(0.0)), Modifier::Pow(arg)],
            )
        } else {
            empty_gate(b, vec![arg], vec![])
        };
        assert!(
            result
                .unwrap_err()
                .iter()
                .any(|e| e.code == code && e.span == neg_span)
        );
    }
}
