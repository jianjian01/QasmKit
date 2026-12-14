//! Project the recovered OpenQASM 2 AST in source order.
use super::Tree;
use qasmkit_qasm2::ast::{
    Argument, BinaryOp, CxGateOp, Expr, GateCallOp, GateOp, Ident, IntLiteral, MathFunc, Program,
    QOp, Stmt, UGateOp, UnaryOp,
};

pub(super) fn project(tree: &mut Tree, program: &Program) -> Result<(), String> {
    if let Some(header) = &program.version {
        tree.add(
            0,
            "header",
            "VersionHeader",
            Some(header.span),
            Some(&header.raw),
        )?;
    }
    for stmt in &program.statements {
        let kind = match stmt {
            Stmt::Include { .. } => "Include",
            Stmt::QReg { .. } => "QReg",
            Stmt::CReg { .. } => "CReg",
            Stmt::Gate(_) => "Gate",
            Stmt::Opaque(_) => "Opaque",
            Stmt::If { .. } => "If",
            Stmt::Barrier { .. } => "Barrier",
            Stmt::Empty(_) => "Empty",
            Stmt::Error(_) => "Error",
            Stmt::QOp(op) => {
                operation(tree, 0, "statement", op)?;
                continue;
            }
        };
        let value = match stmt {
            Stmt::Include { path, .. } => Some(path.as_str()),
            _ => None,
        };
        let id = tree.add(0, "statement", kind, Some(stmt.span()), value)?;
        match stmt {
            Stmt::Include {
                path, path_span, ..
            } => {
                tree.add(id, "path", "String", Some(*path_span), Some(path))?;
            }
            Stmt::QReg { name, size, .. } | Stmt::CReg { name, size, .. } => {
                ident(tree, id, "name", name)?;
                integer(tree, id, "size", size)?;
            }
            Stmt::Gate(gate) => {
                signature(
                    tree,
                    id,
                    &gate.name,
                    gate.has_param_parens,
                    &gate.params,
                    &gate.qubits,
                )?;
                for op in &gate.body {
                    match op {
                        GateOp::UGate(op) => u_gate(tree, id, "body", op)?,
                        GateOp::CxGate(op) => cx_gate(tree, id, "body", op)?,
                        GateOp::GateCall(op) => call(tree, id, "body", op)?,
                        GateOp::Barrier { qubits, span } => {
                            let barrier = tree.add(id, "body", "Barrier", Some(*span), None)?;
                            for qubit in qubits {
                                ident(tree, barrier, "operand", qubit)?;
                            }
                        }
                        GateOp::Error(span) => {
                            tree.add(id, "body", "Error", Some(*span), None)?;
                        }
                    }
                }
            }
            Stmt::Opaque(gate) => {
                signature(
                    tree,
                    id,
                    &gate.name,
                    gate.has_param_parens,
                    &gate.params,
                    &gate.qubits,
                )?;
            }
            Stmt::If { condition, op, .. } => {
                let guard = tree.add(
                    id,
                    "condition",
                    "IfCondition",
                    Some(condition.span),
                    Some("=="),
                )?;
                ident(tree, guard, "register", &condition.register)?;
                integer(tree, guard, "value", &condition.value)?;
                operation(tree, id, "body", op)?;
            }
            Stmt::Barrier { qubits, .. } => {
                for qubit in qubits {
                    argument(tree, id, "operand", qubit)?;
                }
            }
            Stmt::Empty(_) | Stmt::Error(_) | Stmt::QOp(_) => {}
        }
    }
    Ok(())
}

fn ident(tree: &mut Tree, parent: usize, role: &'static str, name: &Ident) -> Result<(), String> {
    tree.add(parent, role, "Ident", Some(name.span), Some(&name.name))?;
    Ok(())
}

fn integer(
    tree: &mut Tree,
    parent: usize,
    role: &'static str,
    lit: &IntLiteral,
) -> Result<(), String> {
    tree.add(parent, role, "Int", Some(lit.span), Some(&lit.raw))?;
    Ok(())
}

fn callee(tree: &mut Tree, id: usize, name: &Ident, parens: bool) -> Result<(), String> {
    ident(tree, id, "name", name)?;
    tree.add(
        id,
        "has_param_parens",
        "Bool",
        None,
        Some(if parens { "true" } else { "false" }),
    )?;
    Ok(())
}

fn signature(
    tree: &mut Tree,
    id: usize,
    name: &Ident,
    parens: bool,
    params: &[Ident],
    qubits: &[Ident],
) -> Result<(), String> {
    callee(tree, id, name, parens)?;
    for param in params {
        ident(tree, id, "param", param)?;
    }
    for qubit in qubits {
        ident(tree, id, "qubit", qubit)?;
    }
    Ok(())
}

fn argument(
    tree: &mut Tree,
    parent: usize,
    role: &'static str,
    arg: &Argument,
) -> Result<(), String> {
    let kind = match arg {
        Argument::Register { .. } => "Register",
        Argument::Indexed { .. } => "Indexed",
    };
    let id = tree.add(parent, role, kind, Some(arg.span()), None)?;
    ident(tree, id, "name", arg.name())?;
    if let Argument::Indexed { index, .. } = arg {
        integer(tree, id, "index", index)?;
    }
    Ok(())
}

fn operation(tree: &mut Tree, parent: usize, role: &'static str, op: &QOp) -> Result<(), String> {
    match op {
        QOp::UGate(op) => u_gate(tree, parent, role, op)?,
        QOp::CxGate(op) => cx_gate(tree, parent, role, op)?,
        QOp::GateCall(op) => call(tree, parent, role, op)?,
        QOp::Measure { qubit, clbit, span } => {
            let id = tree.add(parent, role, "Measure", Some(*span), None)?;
            argument(tree, id, "qubit", qubit)?;
            argument(tree, id, "clbit", clbit)?;
        }
        QOp::Reset { target, span } => {
            let id = tree.add(parent, role, "Reset", Some(*span), None)?;
            argument(tree, id, "target", target)?;
        }
        QOp::Error(span) => {
            tree.add(parent, role, "Error", Some(*span), None)?;
        }
    }
    Ok(())
}

fn u_gate(tree: &mut Tree, parent: usize, role: &'static str, op: &UGateOp) -> Result<(), String> {
    let id = tree.add(parent, role, "UGate", Some(op.span), None)?;
    for arg in &op.params {
        expression(tree, id, arg)?;
    }
    argument(tree, id, "target", &op.target)
}

fn cx_gate(
    tree: &mut Tree,
    parent: usize,
    role: &'static str,
    op: &CxGateOp,
) -> Result<(), String> {
    let id = tree.add(parent, role, "CxGate", Some(op.span), None)?;
    argument(tree, id, "control", &op.control)?;
    argument(tree, id, "target", &op.target)
}

fn call(tree: &mut Tree, parent: usize, role: &'static str, op: &GateCallOp) -> Result<(), String> {
    let id = tree.add(parent, role, "Call", Some(op.span), None)?;
    callee(tree, id, &op.name, op.has_param_parens)?;
    for arg in &op.params {
        expression(tree, id, arg)?;
    }
    for operand in &op.qubits {
        argument(tree, id, "operand", operand)?;
    }
    Ok(())
}

fn expression(tree: &mut Tree, parent: usize, expr: &Expr) -> Result<(), String> {
    // Left-associative chains can be much deeper than parser recursion.
    let mut stack = Vec::new();
    stack.try_reserve(1).map_err(|err| err.to_string())?;
    stack.push((parent, "arg", expr));
    while let Some((parent, role, expr)) = stack.pop() {
        let span = Some(expr.span());
        match expr {
            Expr::Real(lit) => {
                tree.add(parent, role, "Real", span, Some(&lit.raw))?;
            }
            Expr::Int(lit) => integer(tree, parent, role, lit)?,
            Expr::Pi(_) => {
                tree.add(parent, role, "Pi", span, Some("pi"))?;
            }
            Expr::Ident(name) => ident(tree, parent, role, name)?,
            Expr::Unary { op, operand, .. } => {
                let symbol = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Pos => "+",
                };
                let id = tree.add(parent, role, "Unary", span, Some(symbol))?;
                stack.push((id, "operand", operand));
            }
            Expr::Binary { op, lhs, rhs, .. } => {
                let symbol = match op {
                    BinaryOp::Add => "+",
                    BinaryOp::Sub => "-",
                    BinaryOp::Mul => "*",
                    BinaryOp::Div => "/",
                    BinaryOp::Pow => "^",
                };
                let id = tree.add(parent, role, "Binary", span, Some(symbol))?;
                stack.try_reserve(2).map_err(|err| err.to_string())?;
                stack.push((id, "right", rhs));
                stack.push((id, "left", lhs));
            }
            Expr::MathCall { func, arg, .. } => {
                let name = match func {
                    MathFunc::Sin => "sin",
                    MathFunc::Cos => "cos",
                    MathFunc::Tan => "tan",
                    MathFunc::Exp => "exp",
                    MathFunc::Ln => "ln",
                    MathFunc::Sqrt => "sqrt",
                };
                let id = tree.add(parent, role, "MathCall", span, Some(name))?;
                stack.push((id, "arg", arg));
            }
            Expr::Group { expr, .. } => {
                let id = tree.add(parent, role, "Group", span, None)?;
                stack.push((id, "expr", expr));
            }
            Expr::Error(_) => {
                tree.add(parent, role, "Error", span, None)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_gate_body_and_guard_in_source_order() {
        let parsed = qasmkit_qasm2::parse(
            "OPENQASM 2.0; gate g(t) a,b { U(-sin(t/pi),0,1.0) a; CX a,b; barrier a,b; }
             qreg q[2]; creg c[2]; if(c==1) g(pi) q[1],q[0]; measure q -> c;",
        );
        assert!(!parsed.has_errors(), "{:?}", parsed.diagnostics);
        let mut tree = Tree::default();
        project(&mut tree, &parsed.program).unwrap();
        let children = |id: usize| {
            tree.nodes[id]
                .children
                .iter()
                .map(|&i| {
                    let node = &tree.nodes[i];
                    (node.role, node.kind, node.value.as_deref())
                })
                .collect::<Vec<_>>()
        };
        let find = |kind: &str| tree.nodes.iter().position(|n| n.kind == kind).unwrap();
        assert_eq!(
            children(find("Gate")),
            [
                ("name", "Ident", Some("g")),
                ("has_param_parens", "Bool", Some("true")),
                ("param", "Ident", Some("t")),
                ("qubit", "Ident", Some("a")),
                ("qubit", "Ident", Some("b")),
                ("body", "UGate", None),
                ("body", "CxGate", None),
                ("body", "Barrier", None),
            ]
        );
        assert_eq!(
            children(find("Binary")),
            [("left", "Ident", Some("t")), ("right", "Pi", Some("pi"))]
        );
        assert_eq!(
            children(find("If")),
            [
                ("condition", "IfCondition", Some("==")),
                ("body", "Call", None)
            ]
        );
        assert_eq!(
            children(find("Call")),
            [
                ("name", "Ident", Some("g")),
                ("has_param_parens", "Bool", Some("true")),
                ("arg", "Pi", Some("pi")),
                ("operand", "Indexed", None),
                ("operand", "Indexed", None),
            ]
        );
    }

    #[test]
    fn preserves_recovered_statements() {
        let parsed = qasmkit_qasm2::parse("OPENQASM 2.0; qreg q[]; reset q;");
        assert!(parsed.has_errors());
        let mut tree = Tree::default();
        project(&mut tree, &parsed.program).unwrap();
        let kinds = tree.nodes[0]
            .children
            .iter()
            .map(|&i| tree.nodes[i].kind)
            .collect::<Vec<_>>();
        assert_eq!(kinds, ["VersionHeader", "Error", "Reset"]);
        let error = &tree.nodes[tree.nodes[0].children[1]];
        assert_eq!(error.span, Some(parsed.program.statements[0].span()));
        assert_eq!(parsed.diagnostics[0].labels[0].span.start, 21);
    }

    #[test]
    fn projects_deep_binary_chain_iteratively() {
        let span = qasmkit_common::Span::DUMMY;
        let mut expr = Expr::Pi(span);
        for _ in 0..2000 {
            expr = Expr::Binary {
                lhs: Box::new(expr),
                op: BinaryOp::Add,
                rhs: Box::new(Expr::Pi(span)),
                span,
            };
        }
        let mut tree = Tree::default();
        expression(&mut tree, 0, &expr).unwrap();
        assert_eq!(
            tree.nodes.iter().filter(|n| n.kind == "Binary").count(),
            2000
        );
    }
}
