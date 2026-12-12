use qasmkit_common::Span;
use qasmkit_ir::*;

const SPAN: Span = Span::DUMMY;

fn branch(condition: u32, child: u32) -> Op {
    Op::If {
        condition: ExprId::new(condition),
        then_block: BlockId::new(child),
        else_block: None,
        span: SPAN,
    }
}

// Forward references force traversal from the head to the tail in each pool.
fn chains(n: u32) -> IrProgram {
    let mut p = IrProgram {
        num_qubits: 1,
        ..Default::default()
    };
    for i in 0..n {
        p.blocks.push(Block { ops: vec![] });
        p.blocks[i as usize]
            .ops
            .push(branch(if i == 0 { 0 } else { n + i }, i + 1));
        p.exprs.push(ExprNode::Unary {
            op: UnaryOp::LogicalNot,
            operand: ExprId::new(i + 1),
            span: SPAN,
        });
        let target = if i + 1 == n {
            GateTarget::Standard(StandardGate::X)
        } else {
            GateTarget::User(GateId::new(i + 1))
        };
        p.gates.push(GateDef {
            name: format!("gate{i}"),
            params: vec![],
            qubits: vec!["q".into()],
            kind: GateDefKind::Composite {
                body: vec![GateBodyOp::GateCall {
                    target,
                    modifiers: vec![],
                    params: vec![],
                    targets: vec![GateQubitId::new(0)],
                    span: SPAN,
                }],
            },
            span: SPAN,
        });
    }
    p.exprs.extend((0..n).map(|_| ExprNode::Bool(true, SPAN)));
    p.blocks[n as usize].ops.push(Op::GateCall {
        target: GateTarget::User(GateId::new(0)),
        modifiers: vec![],
        params: vec![],
        targets: vec![QubitOperand::Static(QubitId::new(0))],
        span: SPAN,
    });
    p
}

#[test]
fn deep_chains_fit_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let p = chains(16_384);
            let mut options = VerifyOptions::default();
            options.max_expr_depth = 20_000;
            options.max_block_depth = 20_000;
            options.max_gate_depth = 20_000;
            let verified = p.verify(&options).unwrap();
            assert_eq!(verified.clone().into_program(), p);
            drop(verified);
            drop(p);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn budgets_cover_all_pools_and_gate_body_ops() {
    let p = chains(4);
    let mut exact = VerifyOptions::default();
    exact.max_qubits = 1;
    exact.max_blocks = 5;
    exact.max_ops = 9;
    exact.max_expr_nodes = 8;
    p.verify(&exact).unwrap();
    let limits: [fn(&mut VerifyOptions); 10] = [
        |o| o.max_qubits = 0,
        |o| o.max_blocks = 4,
        |o| o.max_ops = 8,
        |o| o.max_expr_nodes = 7,
        |o| o.max_block_depth = 2,
        |o| o.max_gate_depth = 2,
        |o| o.max_expr_depth = 2,
        |o| o.max_table_entries = 1,
        |o| o.max_operands = 1,
        |o| o.max_work = 0,
    ];
    for limit in limits {
        let mut options = exact;
        limit(&mut options);
        let errors = p.verify(&options).unwrap_err();
        assert!(
            errors.iter().any(|e| e.code == "IR001"),
            "{options:?}: {errors:?}"
        );
    }
}

#[test]
fn diagnostic_cap_never_changes_validity() {
    let mut p = chains(1);
    let mut options = VerifyOptions::default();
    options.max_errors = 0;
    p.verify(&options).unwrap();
    options.max_work = 0;
    assert!(p.verify(&options).unwrap_err().is_empty());
    options.max_work = VerifyOptions::default().max_work;
    for _ in 0..32 {
        p.blocks[0].ops.push(Op::Barrier {
            targets: BarrierTargets::Prefix(2),
            span: SPAN,
        });
    }
    for cap in [0, 1, 3] {
        options.max_errors = cap;
        let errors = p.verify(&options).unwrap_err();
        assert!(errors.len() <= cap);
        assert!(cap == 0 || !errors.is_empty());
    }
}

#[test]
fn malformed_graphs_are_rejected_and_returned_intact() {
    let mut state = 0x7c25_b91du32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    for case in 0..512 {
        let n = next() % 15 + 1;
        let mut p = chains(n);
        // Mix in-range edges (cycles, shared children) with extreme handles.
        let mut edge = || match next() % 8 {
            0 if case % 2 == 0 => u32::MAX,
            1 if case % 2 == 0 => n + 1,
            _ => next() % n,
        };
        for i in 0..n as usize {
            p.blocks[i].ops[0] = branch(edge(), edge());
            p.exprs[i] = ExprNode::Binary {
                op: BinaryOp::LogicalAnd,
                lhs: ExprId::new(edge()),
                rhs: ExprId::new(edge()),
                span: SPAN,
            };
            if let GateDefKind::Composite { body } = &mut p.gates[i].kind {
                body[0] = GateBodyOp::GateCall {
                    target: GateTarget::User(GateId::new(edge())),
                    modifiers: vec![],
                    params: vec![],
                    targets: vec![GateQubitId::new(if case % 2 == 0 { edge() } else { 0 })],
                    span: SPAN,
                };
            }
        }
        // Each gate calls a user gate, so even all-in-range graphs must cycle.
        let mut options = VerifyOptions::default();
        options.max_errors = case % 5;
        let (returned, errors) = p.clone().into_verified(&options).unwrap_err();
        assert_eq!(returned, p, "case {case}");
        assert!(errors.len() <= options.max_errors);
        assert!(options.max_errors == 0 || !errors.is_empty());
    }
}
