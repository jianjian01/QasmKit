use qasmkit_common::{SourceId, Span, UnsignedInt};
use qasmkit_ir::*;

const S: Span = Span::new(SourceId::ROOT, 17, 22);

fn condition(nodes: Vec<ExprNode>) -> IrProgram {
    let mut b = IrBuilder::new();
    b.add_bit_reg("c", 1, S).unwrap();
    let then_block = b.add_block(S).unwrap();
    b.entry()
        .if_else(ExprId::new(0), then_block, None, S)
        .unwrap();
    let mut p = b.build();
    p.exprs = nodes;
    p
}

fn check_error(p: &IrProgram, code: &str) {
    let errors = p.verify(&VerifyOptions::default()).unwrap_err();
    assert!(
        errors.iter().any(|e| e.code == code && e.span == S),
        "{errors:?}"
    );
}

#[test]
fn wide_comparison_and_literal_initialization_have_distinct_width_rules() {
    let wide = UnsignedInt::from_decimal_str("340282366920938463463374607431768211456").unwrap();
    let mut p = condition(vec![
        ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs: ExprId::new(1),
            rhs: ExprId::new(2),
            span: S,
        },
        ExprNode::Var(VarId::new(0), S),
        ExprNode::UnsignedInt(wide.clone(), S),
    ]);
    p.verify(&VerifyOptions::default()).unwrap();
    p.vars[0].init = Some(ExprId::new(3));
    p.exprs.push(ExprNode::UnsignedInt(wide, S));
    check_error(&p, "IR014");
    p.vars[0].ty = ClassicalType::BitReg(129);
    p.verify(&VerifyOptions::default()).unwrap();
}

#[test]
fn initializer_scope_and_scalar_literal() {
    let mut p = condition(vec![ExprNode::Bool(true, S), ExprNode::Bool(false, S)]);
    p.vars[0].ty = ClassicalType::Bit;
    p.vars[0].init = Some(ExprId::new(1));
    p.verify(&VerifyOptions::default()).unwrap();
    p.exprs[1] = ExprNode::Var(VarId::new(0), S);
    check_error(&p, "IR009");
}

#[test]
fn malformed_trees_report_the_edge_or_node_span() {
    let root = ExprId::new(0);
    for (node, code) in [
        (
            ExprNode::Unary {
                op: UnaryOp::LogicalNot,
                operand: root,
                span: S,
            },
            "IR007",
        ),
        (
            ExprNode::Unary {
                op: UnaryOp::LogicalNot,
                operand: ExprId::new(8),
                span: S,
            },
            "IR005",
        ),
        (ExprNode::GateParam(GateParamId::new(0), S), "IR009"),
        (
            ExprNode::MathCall {
                func: MathFunc::Mod,
                args: vec![],
                span: S,
            },
            "IR022",
        ),
        (ExprNode::Float(f64::NAN, S), "IR017"),
        (ExprNode::Int(1, S), "IR014"),
    ] {
        check_error(&condition(vec![node]), code);
    }
    let child = ExprId::new(1);
    check_error(
        &condition(vec![
            ExprNode::Binary {
                op: BinaryOp::LogicalAnd,
                lhs: child,
                rhs: child,
                span: S,
            },
            ExprNode::Bool(false, S),
        ]),
        "IR007",
    );
}

#[test]
fn depth_counts_root_and_math_arguments() {
    let mut p = condition(vec![
        ExprNode::Binary {
            op: BinaryOp::Gt,
            lhs: ExprId::new(1),
            rhs: ExprId::new(2),
            span: S,
        },
        ExprNode::MathCall {
            func: MathFunc::Popcount,
            args: vec![ExprId::new(3)],
            span: S,
        },
        ExprNode::Int(0, S),
        ExprNode::Var(VarId::new(0), S),
    ]);
    let mut options = VerifyOptions::default();
    options.max_expr_depth = 3;
    p.verify(&options).unwrap();
    options.max_expr_depth = 2;
    assert!(
        p.verify(&options)
            .unwrap_err()
            .iter()
            .any(|e| e.code == "IR001")
    );
    p.exprs[3] = ExprNode::Float(1.0, S);
    check_error(&p, "IR022");
}

#[test]
fn invalid_left_child_still_marks_valid_siblings_owned_without_fake_ir007() {
    // Binary(LogicalAnd, invalid_handle, valid_bool) must report only IR005, never IR007 or IR014.
    let p = condition(vec![
        ExprNode::Binary {
            op: BinaryOp::LogicalAnd,
            lhs: ExprId::new(99),
            rhs: ExprId::new(1),
            span: S,
        },
        ExprNode::Bool(true, S),
    ]);
    let errors = p.verify(&VerifyOptions::default()).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "IR005");

    // Multi-argument MathCall (3 args) exercises the unbounded operand stack and
    // marks all 3 children owned even when arity fails with IR022.
    let mut b = IrBuilder::new();
    let q = b.add_qreg("q", 1, S).unwrap();
    let bit = b.qubit(q, 0, S).unwrap();
    let a0 = b.expr(ExprNode::Float(1.0, S)).unwrap();
    let a1 = b.expr(ExprNode::Float(2.0, S)).unwrap();
    let a2 = b.expr(ExprNode::Float(3.0, S)).unwrap();
    let call = b
        .expr(ExprNode::MathCall {
            func: MathFunc::Mod,
            args: vec![a0, a1, a2],
            span: S,
        })
        .unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::Rx),
            vec![Param::Expr(call)],
            &[bit],
            S,
        )
        .unwrap();
    let errors = b.build().verify(&VerifyOptions::default()).unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].code, "IR022");
}

#[test]
fn nonfinite_constant_real_expressions_and_unsigned_integer_boundaries() {
    let huge = UnsignedInt::from_decimal_str(&format!("1{}", "0".repeat(500))).unwrap();

    // 1. Top-level closed real non-finite expressions are rejected unless allowed.
    let gphase_expr = |nodes: Vec<ExprNode>| {
        let mut p = IrProgram {
            exprs: nodes,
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
    };
    let div_zero = vec![
        ExprNode::Binary {
            op: BinaryOp::Div,
            lhs: ExprId::new(1),
            rhs: ExprId::new(2),
            span: S,
        },
        ExprNode::Float(1.0, S),
        ExprNode::Float(0.0, S),
    ];
    let sqrt_neg = vec![
        ExprNode::MathCall {
            func: MathFunc::Sqrt,
            args: vec![ExprId::new(1)],
            span: S,
        },
        ExprNode::Float(-1.0, S),
    ];
    for nodes in [
        div_zero.clone(),
        sqrt_neg,
        vec![ExprNode::UnsignedInt(huge.clone(), S)],
    ] {
        let p = gphase_expr(nodes);
        check_error(&p, "IR017");
        let mut opts = VerifyOptions::default();
        opts.allow_non_finite_const = true;
        p.verify(&opts).unwrap();
    }

    // 2. Closed real non-finite expressions inside GateDef bodies remain deferred.
    let mut deferred = IrProgram {
        exprs: div_zero,
        ..Default::default()
    };
    deferred.gates.push(GateDef {
        name: "deferred".into(),
        params: vec![],
        qubits: vec!["q".into()],
        kind: GateDefKind::Composite {
            body: vec![GateBodyOp::GateCall {
                target: GateTarget::Standard(StandardGate::GPhase),
                modifiers: vec![],
                params: vec![Param::Expr(ExprId::new(0))],
                targets: vec![],
                span: S,
            }],
        },
        span: S,
    });
    deferred.verify(&VerifyOptions::default()).unwrap();

    // 3. Exact UnsignedInt(10^500) as a gate power is valid (classified as LargeInteger),
    //    whereas promoting it to Real overflows f64 and fails with IR018.
    let pow_expr = |nodes: Vec<ExprNode>| {
        let mut p = IrProgram {
            num_qubits: 1,
            exprs: nodes,
            ..Default::default()
        };
        p.blocks[0].ops.push(Op::GateCall {
            target: GateTarget::Standard(StandardGate::X),
            modifiers: vec![Modifier::Pow(Param::Expr(ExprId::new(0)))],
            params: vec![],
            targets: vec![QubitOperand::Static(QubitId::new(0))],
            span: S,
        });
        p
    };
    let huge_pow = pow_expr(vec![ExprNode::UnsignedInt(huge.clone(), S)]);
    let verified = huge_pow.verify(&VerifyOptions::default()).unwrap();
    assert!(
        verified
            .capabilities()
            .contains(IrCapabilities::GENERAL_POWER)
    );
    assert_eq!(verified.profile(), IrProfile::FullHybrid);

    let huge_real_pow = pow_expr(vec![
        ExprNode::Binary {
            op: BinaryOp::Add,
            lhs: ExprId::new(1),
            rhs: ExprId::new(2),
            span: S,
        },
        ExprNode::UnsignedInt(huge.clone(), S),
        ExprNode::Float(0.0, S),
    ]);
    check_error(&huge_real_pow, "IR018");

    // 4. Undefined arbitrary-width UInt / scalar Bit operations are rejected with IR014.
    let bad_exprs = [
        // -UInt
        vec![
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand: ExprId::new(1),
                span: S,
            },
            ExprNode::UnsignedInt(UnsignedInt::from(1u32), S),
        ],
        // ~UInt
        vec![
            ExprNode::Unary {
                op: UnaryOp::BitNot,
                operand: ExprId::new(1),
                span: S,
            },
            ExprNode::UnsignedInt(UnsignedInt::from(1u32), S),
        ],
        // Int + UInt
        vec![
            ExprNode::Binary {
                op: BinaryOp::Add,
                lhs: ExprId::new(1),
                rhs: ExprId::new(2),
                span: S,
            },
            ExprNode::Int(1, S),
            ExprNode::UnsignedInt(UnsignedInt::from(1u32), S),
        ],
        // UInt << 1
        vec![
            ExprNode::Binary {
                op: BinaryOp::Shl,
                lhs: ExprId::new(1),
                rhs: ExprId::new(2),
                span: S,
            },
            ExprNode::UnsignedInt(UnsignedInt::from(1u32), S),
            ExprNode::Int(1, S),
        ],
    ];
    for nodes in bad_exprs {
        check_error(&gphase_expr(nodes), "IR014");
    }

    // Scalar Bit << 1 is rejected while BitReg(2) << 1 is allowed.
    let mut bit_shift = condition(vec![
        ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs: ExprId::new(1),
            rhs: ExprId::new(4),
            span: S,
        },
        ExprNode::Binary {
            op: BinaryOp::Shl,
            lhs: ExprId::new(2),
            rhs: ExprId::new(3),
            span: S,
        },
        ExprNode::Var(VarId::new(0), S),
        ExprNode::Int(1, S),
        ExprNode::Var(VarId::new(0), S),
    ]);
    bit_shift.vars[0].ty = ClassicalType::BitReg(2);
    bit_shift.verify(&VerifyOptions::default()).unwrap();
    bit_shift.vars[0].ty = ClassicalType::Bit;
    check_error(&bit_shift, "IR014");
}
