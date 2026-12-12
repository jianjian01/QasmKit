use qasmkit_common::{SourceId, Span, UnsignedInt};
use qasmkit_ir::*;

const AT: Span = Span::new(SourceId::ROOT, 12, 17);
const S: Span = Span::DUMMY;

fn binary(op: BinaryOp) -> ExprNode {
    ExprNode::Binary {
        op,
        lhs: ExprId::new(1),
        rhs: ExprId::new(2),
        span: AT,
    }
}

fn call(func: MathFunc) -> ExprNode {
    ExprNode::MathCall {
        func,
        args: vec![ExprId::new(1)],
        span: AT,
    }
}

fn angle(exprs: Vec<ExprNode>) -> IrProgram {
    let mut p = IrProgram {
        exprs,
        ..Default::default()
    };
    p.blocks[0].ops.push(Op::GateCall {
        target: GateTarget::Standard(StandardGate::GPhase),
        modifiers: vec![],
        params: vec![Param::Expr(ExprId::new(0))],
        targets: vec![],
        span: S,
    });
    p
}

#[test]
fn integer_errors_are_reported_at_the_operator_even_in_inspection_mode() {
    use BinaryOp::*;
    for (op, a, b) in [
        (Div, 1, 0),
        (Rem, 1, 0),
        (Div, i64::MIN, -1),
        (Rem, i64::MIN, -1),
        (Add, i64::MAX, 1),
        (Sub, i64::MIN, 1),
        (Mul, i64::MIN, 2),
        (Pow, 2, 63),
        (Pow, 2, -1),
        (Shr, 1, 64),
    ] {
        let p = angle(vec![binary(op), ExprNode::Int(a, S), ExprNode::Int(b, S)]);
        for allow in [false, true] {
            let mut opts = VerifyOptions::default();
            opts.allow_non_finite_const = allow;
            let errors = p.validate(&opts).unwrap_err();
            assert_eq!((errors[0].code, errors[0].span), ("IR017", AT));
        }
    }
}

#[test]
fn wide_unsigned_abs_is_checked_when_promoted_to_an_angle() {
    let huge = UnsignedInt::from_decimal_str(&"9".repeat(500)).unwrap();
    let p = angle(vec![call(MathFunc::Abs), ExprNode::UnsignedInt(huge, S)]);
    let errors = p.validate(&VerifyOptions::default()).unwrap_err();
    assert_eq!((errors[0].code, errors[0].span), ("IR017", AT));
    let mut opts = VerifyOptions::default();
    opts.allow_non_finite_const = true;
    p.validate(&opts).unwrap();
}

#[test]
fn arithmetic_preserves_integer_identity_before_promotion() {
    let a = ExprNode::Int((1 << 53) + 1, S);
    let b = ExprNode::Int(1 << 53, S);
    let diff = binary(BinaryOp::Sub)
        .fold_numeric(&[Some(&a), Some(&b)])
        .unwrap()
        .unwrap();
    assert_eq!(diff, ExprNode::Int(1, AT));
    let div = binary(BinaryOp::Div);
    let two = ExprNode::Int(2, S);
    assert_eq!(
        div.fold_numeric(&[Some(&diff), Some(&two)]).unwrap(),
        Some(ExprNode::Int(0, AT))
    );
    assert_eq!(
        div.fold_numeric(&[Some(&diff), Some(&ExprNode::Float(2., S))])
            .unwrap(),
        Some(ExprNode::Float(0.5, AT))
    );
    assert_eq!(div.fold_numeric(&[None, Some(&two)]).unwrap(), None);
    assert!(div.fold_numeric(&[Some(&two)]).is_err());
}

#[test]
fn wide_arithmetic_fails_closed_and_popcount_is_exact() {
    let x = ExprNode::UnsignedInt(
        "340282366920938463463374607431768211457".parse().unwrap(),
        S,
    );
    assert_eq!(
        call(MathFunc::Popcount).fold_numeric(&[Some(&x)]).unwrap(),
        Some(ExprNode::Int(2, AT))
    );
    let one = ExprNode::UnsignedInt(1u64.into(), S);
    assert!(
        binary(BinaryOp::Add)
            .fold_numeric(&[Some(&x), Some(&one)])
            .is_err()
    );
    let zero = ExprNode::UnsignedInt(0u64.into(), S);
    assert!(
        binary(BinaryOp::Div)
            .fold_numeric(&[Some(&one), Some(&zero)])
            .is_err()
    );
}

#[test]
fn finite_outer_result_cannot_mask_nonfinite_inner_result() {
    let mut div = binary(BinaryOp::Div);
    if let ExprNode::Binary { lhs, rhs, .. } = &mut div {
        *lhs = ExprId::new(2);
        *rhs = ExprId::new(3);
    }
    let p = angle(vec![
        call(MathFunc::ArcTan),
        div,
        ExprNode::Float(1., S),
        ExprNode::Float(0., S),
    ]);
    assert_eq!(
        p.validate(&VerifyOptions::default()).unwrap_err()[0].code,
        "IR017"
    );
}

#[test]
fn wide_popcount_charges_conversion_work_through_abs() {
    let wide = UnsignedInt::from_decimal_str(&"9".repeat(1000)).unwrap();
    let p = angle(vec![
        call(MathFunc::Popcount),
        ExprNode::MathCall {
            func: MathFunc::Abs,
            args: vec![ExprId::new(2)],
            span: S,
        },
        ExprNode::UnsignedInt(wide, S),
    ]);
    let mut opts = VerifyOptions::default();
    opts.max_work = 2000;
    let errors = p.validate(&opts).unwrap_err();
    assert_eq!((errors[0].code, errors[0].span), ("IR001", AT));
    p.validate(&VerifyOptions::default()).unwrap();
}

#[test]
fn condition_arithmetic_respects_short_circuit_and_checks_skipped_types() {
    for (op, left, skipped) in [
        (BinaryOp::LogicalAnd, false, true),
        (BinaryOp::LogicalAnd, true, false),
        (BinaryOp::LogicalOr, false, false),
        (BinaryOp::LogicalOr, true, true),
    ] {
        let mut p = IrProgram {
            exprs: vec![
                binary(BinaryOp::Div),
                ExprNode::Int(1, S),
                ExprNode::Int(0, S),
                ExprNode::Int(0, S),
                ExprNode::Binary {
                    op: BinaryOp::Eq,
                    lhs: ExprId::new(0),
                    rhs: ExprId::new(3),
                    span: S,
                },
                ExprNode::Bool(left, S),
                ExprNode::Binary {
                    op,
                    lhs: ExprId::new(5),
                    rhs: ExprId::new(4),
                    span: S,
                },
            ],
            ..Default::default()
        };
        p.blocks.push(Block::default());
        p.blocks[0].ops.push(Op::If {
            condition: ExprId::new(6),
            then_block: BlockId::new(1),
            else_block: None,
            span: S,
        });
        let result = p.validate(&VerifyOptions::default());
        if skipped {
            result.unwrap();
            p.exprs[1] = ExprNode::Bool(false, S);
            assert!(p.validate(&VerifyOptions::default()).is_err());
        } else {
            let errors = result.unwrap_err();
            assert_eq!((errors[0].code, errors[0].span), ("IR017", AT));
        }
    }
}

#[test]
fn bit_initializer_reports_integer_division_by_zero_at_operator() {
    let mut bit = ClassicalVar::bit("flag", S);
    bit.init = Some(ExprId::new(4));
    let mut p = IrProgram {
        vars: vec![bit],
        exprs: vec![
            binary(BinaryOp::Div),
            ExprNode::Int(1, S),
            ExprNode::Int(0, S),
            ExprNode::Int(1, S),
            ExprNode::Binary {
                op: BinaryOp::Eq,
                lhs: ExprId::new(0),
                rhs: ExprId::new(3),
                span: S,
            },
        ],
        ..Default::default()
    };
    let errors = p.validate(&VerifyOptions::default()).unwrap_err();
    assert_eq!((errors[0].code, errors[0].span), ("IR017", AT));
    p.exprs[2] = ExprNode::Int(1, S);
    p.validate(&VerifyOptions::default()).unwrap();
}
