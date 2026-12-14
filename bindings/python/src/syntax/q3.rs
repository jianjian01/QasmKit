//! Project the parser's flat arenas without recursing through expression chains.
use super::Tree;
use qasmkit_qasm3::ast::*;

enum Item<'a> {
    Statement(StmtId),
    Expression(ExprId),
    Name(&'a Name),
    Block(&'a Block),
    Type(&'a Type),
    Parameter(&'a Param),
    ParameterType(&'a ParamType),
    Selection(&'a Selection),
    Modifier(&'a Modifier),
    Annotation(&'a Annotation),
    Case(&'a SwitchCase),
    Keyword(&'static str),
}

pub(super) fn project(tree: &mut Tree, program: &Program) -> Result<(), String> {
    use Item::{Expression, Statement};
    let mut stack = Vec::new();
    if let Some(header) = program.header {
        tree.add(0, "header", "VersionHeader", Some(header), None)?;
    }
    stack
        .try_reserve(program.roots.len())
        .map_err(|e| e.to_string())?;
    for &root in program.roots.iter().rev() {
        stack.push((0, "statement", Statement(root)));
    }
    while let Some((parent, role, item)) = stack.pop() {
        let start = stack.len();
        let mut add = |kind, span, value: Option<&str>| tree.add(parent, role, kind, span, value);
        let mut push = |id, role, item| -> Result<(), String> {
            stack.try_reserve(1).map_err(|e| e.to_string())?;
            stack.push((id, role, item));
            Ok(())
        };
        match item {
            Item::Name(name) => {
                add("Ident", Some(name.span), Some(&name.text))?;
            }
            Item::Keyword(keyword) => {
                add(keyword, None, None)?;
            }
            Item::Block(block) => {
                let id = add(
                    "Block",
                    Some(block.span),
                    Some(if block.braced { "braced" } else { "single" }),
                )?;
                for &stmt in &block.stmts {
                    push(id, "statement", Statement(stmt))?;
                }
            }
            Item::Type(ty) => {
                let id = add("Type", Some(ty.name.span), Some(&ty.name.text))?;
                if let Some(width) = ty.width {
                    push(id, "width", Expression(width))?;
                }
                if let Some(element) = &ty.element {
                    push(id, "element", Item::Type(element))?;
                }
                for &dim in &ty.dimensions {
                    push(id, "dimension", Expression(dim))?;
                }
            }
            Item::Parameter(param) => {
                let id = add("Param", Some(param.span), None)?;
                push(id, "type", Item::ParameterType(&param.ty))?;
                push(id, "name", Item::Name(&param.name))?;
            }
            Item::ParameterType(param) => match param {
                ParamType::Scalar(ty) => push(parent, role, Item::Type(ty))?,
                ParamType::ArrayRef {
                    kind,
                    element,
                    dimensions,
                } => {
                    let qualifier = match kind {
                        ArrayRefKind::Readonly => "readonly",
                        ArrayRefKind::Mutable => "mutable",
                    };
                    let id = add("ArrayRef", None, Some(qualifier))?;
                    push(id, "element", Item::Type(element))?;
                    match dimensions {
                        ArrayRefDims::Fixed(dims) => {
                            for &dim in dims {
                                push(id, "dimension", Expression(dim))?;
                            }
                        }
                        ArrayRefDims::Dim(dim) => push(id, "rank", Expression(*dim))?,
                    }
                }
            },
            Item::Selection(selection) => match selection {
                Selection::Single(expr) => {
                    let id = add("Single", None, None)?;
                    push(id, "value", Expression(*expr))?;
                }
                Selection::Set(values) => {
                    let id = add("Set", None, None)?;
                    for &value in values {
                        push(id, "value", Expression(value))?;
                    }
                }
                Selection::Range { start, step, stop } => {
                    let id = add("Range", None, None)?;
                    for (role, expr) in [("start", start), ("step", step), ("stop", stop)] {
                        if let Some(expr) = expr {
                            push(id, role, Expression(*expr))?;
                        }
                    }
                }
            },
            Item::Modifier(modifier) => {
                let id = add(
                    "Modifier",
                    Some(modifier.name.span),
                    Some(&modifier.name.text),
                )?;
                if let Some(arg) = modifier.arg {
                    push(id, "arg", Expression(arg))?;
                }
            }
            Item::Annotation(annotation) => {
                let id = add(
                    "Annotation",
                    Some(annotation.span),
                    annotation.content.as_deref(),
                )?;
                push(id, "name", Item::Name(&annotation.name))?;
            }
            Item::Case(case) => {
                let id = add("SwitchCase", Some(case.span), None)?;
                for &label in &case.labels {
                    push(id, "label", Expression(label))?;
                }
                push(id, "body", Item::Block(&case.body))?;
            }
            Statement(index) => {
                let stmt = program
                    .stmts
                    .get(index.0)
                    .ok_or("invalid QASM 3 statement ID")?;
                let mut node = |kind, value: Option<&str>| add(kind, Some(stmt.span), value);
                match &stmt.kind {
                    Stmt::Include(path) => {
                        node("Include", Some(path))?;
                    }
                    Stmt::Declare {
                        ty,
                        name,
                        constant,
                        init,
                    } => {
                        let id = node("Declare", constant.then_some("const"))?;
                        push(id, "type", Item::Type(ty))?;
                        push(id, "name", Item::Name(name))?;
                        if let Some(init) = init {
                            push(id, "init", Expression(*init))?;
                        }
                    }
                    Stmt::Alias { name, parts } => {
                        let id = node("Alias", None)?;
                        push(id, "name", Item::Name(name))?;
                        for &part in parts {
                            push(id, "part", Expression(part))?;
                        }
                    }
                    Stmt::Gate {
                        name,
                        params,
                        qubits,
                        body,
                    } => {
                        let id = node("Gate", None)?;
                        push(id, "name", Item::Name(name))?;
                        for param in params {
                            push(id, "param", Item::Name(param))?;
                        }
                        for qubit in qubits {
                            push(id, "qubit", Item::Name(qubit))?;
                        }
                        push(id, "body", Item::Block(body))?;
                    }
                    Stmt::Call {
                        name,
                        modifiers,
                        duration,
                        args,
                        operands,
                    } => {
                        let id = node("Call", None)?;
                        for modifier in modifiers {
                            push(id, "modifier", Item::Modifier(modifier))?;
                        }
                        push(id, "name", Item::Name(name))?;
                        for &arg in args {
                            push(id, "arg", Expression(arg))?;
                        }
                        if let Some(duration) = duration {
                            push(id, "duration", Expression(*duration))?;
                        }
                        for &operand in operands {
                            push(id, "operand", Expression(operand))?;
                        }
                    }
                    Stmt::Def {
                        name,
                        params,
                        return_type,
                        body,
                    } => {
                        let id = node("Def", None)?;
                        push(id, "name", Item::Name(name))?;
                        for param in params {
                            push(id, "param", Item::Parameter(param))?;
                        }
                        if let Some(ty) = return_type {
                            push(id, "return_type", Item::Type(ty))?;
                        }
                        push(id, "body", Item::Block(body))?;
                    }
                    Stmt::Extern {
                        name,
                        params,
                        return_type,
                    } => {
                        let id = node("Extern", None)?;
                        push(id, "name", Item::Name(name))?;
                        for param in params {
                            push(id, "param", Item::ParameterType(param))?;
                        }
                        if let Some(ty) = return_type {
                            push(id, "return_type", Item::Type(ty))?;
                        }
                    }
                    Stmt::Return(value) => {
                        let id = node("Return", None)?;
                        if let Some(value) = value {
                            push(id, "value", Expression(*value))?;
                        }
                    }
                    Stmt::Delay { duration, operands } => {
                        let id = node("Delay", None)?;
                        push(id, "duration", Expression(*duration))?;
                        for &operand in operands {
                            push(id, "operand", Expression(operand))?;
                        }
                    }
                    Stmt::Box { duration, body } => {
                        let id = node("Box", None)?;
                        if let Some(duration) = duration {
                            push(id, "duration", Expression(*duration))?;
                        }
                        push(id, "body", Item::Block(body))?;
                    }
                    Stmt::Pragma(text) => {
                        node("Pragma", Some(text))?;
                    }
                    Stmt::Annotated { annotations, stmt } => {
                        let id = node("Annotated", None)?;
                        for annotation in annotations {
                            push(id, "annotation", Item::Annotation(annotation))?;
                        }
                        push(id, "statement", Statement(*stmt))?;
                    }
                    Stmt::DefcalGrammar(text) => {
                        node("DefcalGrammar", Some(text))?;
                    }
                    Stmt::Cal(text) => {
                        node("Cal", Some(text))?;
                    }
                    Stmt::Defcal {
                        target,
                        args,
                        operands,
                        return_type,
                        body,
                    } => {
                        let id = node("Defcal", Some(body))?;
                        let target = match target {
                            DefcalTarget::Gate(name) => Item::Name(name),
                            DefcalTarget::Measure => Item::Keyword("Measure"),
                            DefcalTarget::Reset => Item::Keyword("Reset"),
                            DefcalTarget::Delay => Item::Keyword("Delay"),
                        };
                        push(id, "target", target)?;
                        for arg in args {
                            push(
                                id,
                                "arg",
                                match arg {
                                    DefcalArg::Param(p) => Item::Parameter(p),
                                    DefcalArg::Expr(expr) => Expression(*expr),
                                },
                            )?;
                        }
                        for &operand in operands {
                            push(id, "operand", Expression(operand))?;
                        }
                        if let Some(ty) = return_type {
                            push(id, "return_type", Item::Type(ty))?;
                        }
                    }
                    Stmt::Reset(expr) => {
                        let id = node("Reset", None)?;
                        push(id, "operand", Expression(*expr))?;
                    }
                    Stmt::Barrier(operands) => {
                        let id = node("Barrier", None)?;
                        for &operand in operands {
                            push(id, "operand", Expression(operand))?;
                        }
                    }
                    Stmt::Measure { source, target } => {
                        let id = node("Measure", None)?;
                        push(id, "source", Expression(*source))?;
                        if let Some(target) = target {
                            push(id, "target", Expression(*target))?;
                        }
                    }
                    Stmt::Assign { target, op, value } => {
                        let id = node("Assign", Some(op))?;
                        push(id, "target", Expression(*target))?;
                        push(id, "value", Expression(*value))?;
                    }
                    Stmt::If {
                        condition,
                        then_block,
                        else_block,
                    } => {
                        let id = node("If", None)?;
                        push(id, "condition", Expression(*condition))?;
                        push(id, "then_block", Item::Block(then_block))?;
                        if let Some(block) = else_block {
                            push(id, "else_block", Item::Block(block))?;
                        }
                    }
                    Stmt::Io { input, ty, name } => {
                        let id = node("Io", Some(if *input { "input" } else { "output" }))?;
                        push(id, "type", Item::Type(ty))?;
                        push(id, "name", Item::Name(name))?;
                    }
                    Stmt::While { condition, body } => {
                        let id = node("While", None)?;
                        push(id, "condition", Expression(*condition))?;
                        push(id, "body", Item::Block(body))?;
                    }
                    Stmt::For {
                        ty,
                        name,
                        iterable,
                        body,
                    } => {
                        let id = node("For", None)?;
                        push(id, "type", Item::Type(ty))?;
                        push(id, "name", Item::Name(name))?;
                        push(id, "iterable", Item::Selection(iterable))?;
                        push(id, "body", Item::Block(body))?;
                    }
                    Stmt::Switch { value, cases } => {
                        let id = node("Switch", None)?;
                        push(id, "value", Expression(*value))?;
                        for case in cases {
                            push(id, "case", Item::Case(case))?;
                        }
                    }
                    Stmt::Break => {
                        node("Break", None)?;
                    }
                    Stmt::Continue => {
                        node("Continue", None)?;
                    }
                    Stmt::End => {
                        node("End", None)?;
                    }
                    Stmt::Block(block) => push(parent, role, Item::Block(block))?,
                    Stmt::Expr(expr) => {
                        let id = node("Expr", None)?;
                        push(id, "value", Expression(*expr))?;
                    }
                    Stmt::Error => {
                        node("Error", None)?;
                    }
                }
            }
            Expression(index) => {
                let expr = program
                    .exprs
                    .get(index.0)
                    .ok_or("invalid QASM 3 expression ID")?;
                let mut node = |kind, value: Option<&str>| add(kind, Some(expr.span), value);
                match &expr.kind {
                    Expr::Ident(text) => {
                        node("Ident", Some(text))?;
                    }
                    Expr::Integer(text) => {
                        node("Integer", Some(text))?;
                    }
                    Expr::Float(text) => {
                        node("Float", Some(text))?;
                    }
                    Expr::Imaginary(text) => {
                        node("Imaginary", Some(text))?;
                    }
                    Expr::Duration(text) => {
                        node("Duration", Some(text))?;
                    }
                    Expr::DurationOf(body) => {
                        let id = node("DurationOf", None)?;
                        push(id, "body", Item::Block(body))?;
                    }
                    Expr::Array(items) => {
                        let id = node("Array", None)?;
                        for &item in items {
                            push(id, "element", Expression(item))?;
                        }
                    }
                    Expr::BitString(text) => {
                        node("BitString", Some(text))?;
                    }
                    Expr::Bool(value) => {
                        node("Bool", Some(if *value { "true" } else { "false" }))?;
                    }
                    Expr::Hardware(text) => {
                        node("Hardware", Some(text))?;
                    }
                    Expr::Paren(value) => {
                        let id = node("Paren", None)?;
                        push(id, "value", Expression(*value))?;
                    }
                    Expr::Unary { op, value } => {
                        let id = node("Unary", Some(op))?;
                        push(id, "value", Expression(*value))?;
                    }
                    Expr::Binary { op, left, right } => {
                        let id = node("Binary", Some(op))?;
                        push(id, "left", Expression(*left))?;
                        push(id, "right", Expression(*right))?;
                    }
                    Expr::Cast { ty, value } => {
                        let id = node("Cast", None)?;
                        push(id, "type", Item::Type(ty))?;
                        push(id, "value", Expression(*value))?;
                    }
                    Expr::Call { name, args } => {
                        let id = node("CallExpr", None)?;
                        push(id, "name", Item::Name(name))?;
                        for &arg in args {
                            push(id, "arg", Expression(arg))?;
                        }
                    }
                    Expr::Measure(source) => {
                        let id = node("Measure", None)?;
                        push(id, "source", Expression(*source))?;
                    }
                    Expr::Index { base, selection } => {
                        let id = node("Index", None)?;
                        push(id, "base", Expression(*base))?;
                        push(id, "selection", Item::Selection(selection))?;
                    }
                    Expr::MultiIndex { base, selections } => {
                        let id = node("MultiIndex", None)?;
                        push(id, "base", Expression(*base))?;
                        for selection in selections {
                            push(id, "selection", Item::Selection(selection))?;
                        }
                    }
                    Expr::Error => {
                        node("Error", None)?;
                    }
                }
            }
        }
        // Visit newly queued siblings in their original order on the LIFO stack.
        stack[start..].reverse();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_scopes_and_call_children_in_order() {
        let parsed = qasmkit_qasm3::parse("OPENQASM 3; if (true) { ctrl @ rx(pi/2) q[0], q[1]; }");
        assert!(!parsed.failed, "{:?}", parsed.diagnostics);
        let mut tree = Tree::default();
        project(&mut tree, &parsed.program).unwrap();
        let nodes = &tree.nodes;
        let root = &nodes[0].children;
        assert_eq!(nodes[root[0]].kind, "VersionHeader");
        let block = &nodes[nodes[root[1]].children[1]];
        assert_eq!(block.value.as_deref(), Some("braced"));
        let call = &nodes[block.children[0]];
        assert_eq!(call.kind, "Call");
        let children: Vec<_> = call
            .children
            .iter()
            .map(|&i| (nodes[i].role, nodes[i].kind, nodes[i].value.as_deref()))
            .collect();
        assert_eq!(
            children,
            [
                ("modifier", "Modifier", Some("ctrl")),
                ("name", "Ident", Some("rx")),
                ("arg", "Binary", Some("/")),
                ("operand", "Index", None),
                ("operand", "Index", None),
            ]
        );
    }

    #[test]
    fn keeps_recovered_statements_and_rejects_invalid_ids() {
        let mut parsed = qasmkit_qasm3::parse("OPENQASM 3; int x = ; reset q;");
        assert!(parsed.failed);
        let mut tree = Tree::default();
        project(&mut tree, &parsed.program).unwrap();
        assert!(tree.nodes.iter().any(|node| node.kind == "Reset"));
        parsed.program.roots.push(StmtId(usize::MAX));
        assert!(project(&mut Tree::default(), &parsed.program).is_err());
    }

    #[test]
    fn long_binary_chain_is_iterative() {
        // The parser caps expression height, so construct the stress case in its arena.
        let mut program = qasmkit_qasm3::parse("OPENQASM 3; int x = 1;").program;
        let mut left = ExprId(0);
        for _ in 0..4096 {
            let mut node = program.exprs[0].clone();
            node.kind = Expr::Binary {
                op: "+".into(),
                left,
                right: ExprId(0),
            };
            left = ExprId(program.exprs.len());
            program.exprs.push(node);
        }
        if let Stmt::Declare { init, .. } = &mut program.stmts[0].kind {
            *init = Some(left);
        }
        let mut tree = Tree::default();
        project(&mut tree, &program).unwrap();
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|node| node.kind == "Binary")
                .count(),
            4096
        );
    }
}
