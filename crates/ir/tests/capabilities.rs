use qasmkit_common::{Span, UnsignedInt};
use qasmkit_ir::{IrCapabilities as C, *};

const S: Span = Span::DUMMY;

fn flags(p: &IrProgram) -> C {
    p.verify(&VerifyOptions::default()).unwrap().capabilities()
}

fn q(i: u32) -> QubitOperand {
    QubitOperand::Static(QubitId::new(i))
}

fn measure(i: u32) -> Op {
    Op::Measure {
        qubit: q(i),
        target: None,
        span: S,
    }
}

#[test]
fn only_reachable_gate_definitions_contribute() {
    let mut p = IrProgram {
        num_qubits: 1,
        ..Default::default()
    };
    let gate = |name: &str, kind| GateDef {
        name: name.into(),
        params: vec![],
        qubits: vec!["q".into()],
        kind,
        span: S,
    };
    p.gates.push(gate("black_box", GateDefKind::Opaque));
    p.gates.push(gate(
        "wrapper",
        GateDefKind::Composite {
            body: vec![
                GateBodyOp::GateCall {
                    target: GateTarget::User(GateId::new(0)),
                    modifiers: vec![],
                    params: vec![],
                    targets: vec![GateQubitId::new(0)],
                    span: S,
                },
                GateBodyOp::GateCall {
                    target: GateTarget::Standard(StandardGate::GPhase),
                    modifiers: vec![Modifier::Pow(Param::Float(0.5))],
                    params: vec![Param::Float(0.1)],
                    targets: vec![],
                    span: S,
                },
            ],
        },
    ));
    assert_eq!(flags(&p), C::EMPTY);
    p.blocks[0].ops.push(Op::GateCall {
        target: GateTarget::User(GateId::new(1)),
        modifiers: vec![],
        params: vec![],
        targets: vec![q(0)],
        span: S,
    });
    let caps = flags(&p);
    assert_eq!(
        caps,
        C::USER_GATES | C::OPAQUE_GATES | C::GATE_MODIFIERS | C::GLOBAL_PHASE | C::GENERAL_POWER
    );
    assert_eq!(caps.profile(), IrProfile::FullHybrid);
}

#[test]
fn terminal_measurements_ignore_barriers_but_detect_control_reuse() {
    let mut p = IrProgram {
        num_qubits: 2,
        ..Default::default()
    };
    p.blocks[0].ops = vec![
        measure(0),
        Op::Barrier {
            targets: BarrierTargets::All,
            span: S,
        },
        measure(1),
    ];
    assert_eq!(flags(&p), C::MEASURE);
    assert_eq!(flags(&p).profile(), IrProfile::Static);
    p.blocks[0].ops.push(Op::GateCall {
        target: GateTarget::Standard(StandardGate::GPhase),
        modifiers: vec![
            Modifier::Controls(vec![Control {
                qubit: q(0),
                value: false,
            }]),
            Modifier::Pow(Param::Float(-2.0)),
        ],
        params: vec![Param::Float(1.0)],
        targets: vec![],
        span: S,
    });
    let caps = flags(&p);
    assert!(caps.contains(C::MEASURE | C::MID_CIRCUIT_MEASURE | C::GATE_MODIFIERS));
    assert_eq!(caps.profile(), IrProfile::DynamicFeedback);
}

#[test]
fn register_test_with_nested_measurement_is_feedback() {
    let mut p = IrProgram {
        num_qubits: 1,
        ..Default::default()
    };
    p.vars.push(ClassicalVar {
        name: "c".into(),
        ty: ClassicalType::BitReg(1),
        scope: VarScope::Global,
        io: IoKind::Local,
        is_const: false,
        init: None,
        span: S,
    });
    p.exprs = vec![
        ExprNode::Var(VarId::new(0), S),
        ExprNode::UnsignedInt(UnsignedInt::from_decimal_str("1").unwrap(), S),
        ExprNode::Binary {
            op: BinaryOp::Eq,
            lhs: ExprId::new(0),
            rhs: ExprId::new(1),
            span: S,
        },
    ];
    p.blocks.push(Block {
        ops: vec![measure(0)],
    });
    p.blocks.push(Block::default());
    p.blocks[0].ops.push(Op::If {
        condition: ExprId::new(2),
        then_block: BlockId::new(1),
        else_block: Some(BlockId::new(2)),
        span: S,
    });
    let caps = flags(&p);
    assert_eq!(
        caps,
        C::MEASURE | C::MID_CIRCUIT_MEASURE | C::ELSE_OR_SWITCH
    );
    assert_eq!(caps.profile(), IrProfile::DynamicFeedback);
    if let ExprNode::Binary { lhs, rhs, .. } = &mut p.exprs[2] {
        core::mem::swap(lhs, rhs);
    }
    let reversed = flags(&p);
    assert_eq!(
        reversed,
        C::MEASURE | C::MID_CIRCUIT_MEASURE | C::ELSE_OR_SWITCH
    );
    assert_eq!(reversed.profile(), IrProfile::DynamicFeedback);
    p.exprs[2] = ExprNode::Bool(true, S);
    p.exprs.drain(0..2);
    if let Op::If { condition, .. } = &mut p.blocks[0].ops[0] {
        *condition = ExprId::new(0);
    }
    assert!(flags(&p).contains(C::CLASSICAL_COMPUTE));
    assert_eq!(flags(&p).profile(), IrProfile::FullHybrid);
}

#[test]
fn opaque_calls_do_not_require_composite_support() {
    let mut b = IrBuilder::new();
    let r = b.add_qreg("q", 1, S).unwrap();
    let q = b.qubit(r, 0, S).unwrap();
    let id = b
        .declare_opaque("black_box", vec![], vec!["x".into()], S)
        .unwrap();
    b.entry()
        .gate(GateTarget::User(id), vec![], &[q], S)
        .unwrap();
    assert_eq!(flags(&b.build()), C::OPAQUE_GATES);
}

#[test]
fn power_classification_distinguishes_bounded_negated_and_large_exponents() {
    let with_pow = |power: Param, exprs: Vec<ExprNode>| {
        let mut p = IrProgram {
            num_qubits: 1,
            exprs,
            ..Default::default()
        };
        p.blocks[0].ops.push(Op::GateCall {
            target: GateTarget::Standard(StandardGate::X),
            modifiers: vec![Modifier::Pow(power)],
            params: vec![],
            targets: vec![q(0)],
            span: S,
        });
        p
    };

    // Negated integer literal `-2` and `i64::MIN` stay PureUnitary (bounded integer powers).
    let neg_two = with_pow(
        Param::Expr(ExprId::new(0)),
        vec![
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand: ExprId::new(1),
                span: S,
            },
            ExprNode::Int(2, S),
        ],
    );
    assert_eq!(flags(&neg_two), C::GATE_MODIFIERS);
    assert_eq!(flags(&neg_two).profile(), IrProfile::PureUnitary);

    let min_i64 = with_pow(
        Param::Expr(ExprId::new(0)),
        vec![ExprNode::Int(i64::MIN, S)],
    );
    assert_eq!(flags(&min_i64), C::GATE_MODIFIERS);
    assert_eq!(flags(&min_i64).profile(), IrProfile::PureUnitary);

    // `1e300` exceeds bounded host integers -> GENERAL_POWER / FullHybrid.
    let huge_f64 = with_pow(Param::Float(1e300), vec![]);
    assert_eq!(flags(&huge_f64), C::GATE_MODIFIERS | C::GENERAL_POWER);
    assert_eq!(flags(&huge_f64).profile(), IrProfile::FullHybrid);

    let neg_min = with_pow(
        Param::Expr(ExprId::new(0)),
        vec![
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand: ExprId::new(1),
                span: S,
            },
            ExprNode::Int(i64::MIN, S),
        ],
    );
    let errors = neg_min.validate(&VerifyOptions::default()).unwrap_err();
    assert_eq!(errors[0].code, "IR018");
}

#[test]
fn scalar_bit_allows_zero_initialized_static_measurement_and_bool_expr_init() {
    let mut p = IrProgram {
        num_qubits: 1,
        vars: vec![ClassicalVar {
            name: "b".into(),
            ty: ClassicalType::Bit,
            scope: VarScope::Global,
            io: IoKind::Local,
            is_const: false,
            init: None,
            span: S,
        }],
        ..Default::default()
    };
    p.blocks[0].ops.push(Op::Measure {
        qubit: q(0),
        target: Some(AssignTarget::Var(VarId::new(0))),
        span: S,
    });
    assert_eq!(flags(&p), C::MEASURE);
    assert_eq!(flags(&p).profile(), IrProfile::Static);

    // Explicit boolean-expression initializer is accepted and sets CLASSICAL_COMPUTE.
    p.exprs = vec![
        ExprNode::Unary {
            op: UnaryOp::LogicalNot,
            operand: ExprId::new(1),
            span: S,
        },
        ExprNode::Bool(true, S),
    ];
    p.vars[0].init = Some(ExprId::new(0));
    assert_eq!(flags(&p), C::MEASURE | C::CLASSICAL_COMPUTE);
    assert_eq!(flags(&p).profile(), IrProfile::FullHybrid);

    // Const scalar Bit still requires an initializer (IR024).
    p.vars[0].is_const = true;
    p.vars[0].init = None;
    p.exprs.clear();
    p.blocks[0].ops.clear();
    let errs = p.verify(&VerifyOptions::default()).unwrap_err();
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].code, "IR024");
}

#[test]
fn sparse_and_dense_measurement_sets_track_mid_circuit_reuse() {
    // Dense path (num_qubits = 256): terminal measurements stay Static, reuse triggers DynamicFeedback.
    let mut dense = IrProgram {
        num_qubits: 256,
        ..Default::default()
    };
    dense.blocks[0].ops = vec![measure(0), measure(63), measure(64), measure(255)];
    assert_eq!(flags(&dense), C::MEASURE);
    assert_eq!(flags(&dense).profile(), IrProfile::Static);
    dense.blocks[0].ops.push(Op::Reset {
        qubit: q(64),
        span: S,
    });
    assert!(flags(&dense).contains(C::MID_CIRCUIT_MEASURE | C::RESET));

    // Sparse fallback path (num_qubits = u32::MAX > dense ceiling): O(1) memory and accurate tracking.
    let mut sparse = IrProgram {
        num_qubits: u32::MAX,
        ..Default::default()
    };
    sparse.blocks[0].ops = vec![measure(0), measure(u32::MAX - 1)];
    let mut opts = VerifyOptions::default();
    opts.max_qubits = u32::MAX;
    let caps = sparse.validate(&opts).unwrap();
    assert_eq!(caps, C::MEASURE);
    assert_eq!(caps.profile(), IrProfile::Static);
    sparse.blocks[0].ops.push(measure(u32::MAX - 1));
    let caps = sparse.validate(&opts).unwrap();
    assert_eq!(caps, C::MEASURE | C::MID_CIRCUIT_MEASURE);
    assert_eq!(caps.profile(), IrProfile::DynamicFeedback);
}
