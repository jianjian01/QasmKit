use super::*;

fn valid(source: &str) -> Program {
    let out = parse(source);
    assert!(!out.failed, "{:?}", out.diagnostics);
    out.program
}

#[test]
fn feedback_and_locations() {
    let source = r#"OPENQASM 3.0;
include "stdgates.inc";
gate pair a, b { h a; cx a, b; }
qubit[2] q;
bit[1] flag;
bit[1] result;
reset q;
pair q[0], q[1];
flag[0] = measure q[0];
if (bool(flag)) { x q[1]; }
result[0] = measure q[1];"#;
    let out = parse_in_source(source, SourceId::new(17), &ParseOptions::default());
    assert!(!out.failed, "{:?}", out.diagnostics);
    assert_eq!(out.program.roots.len(), 10);
    for node in &out.program.stmts {
        let tokens = &out.tokens[node.tokens.clone()];
        assert_eq!(node.span.source, SourceId::new(17));
        assert_eq!(node.span.start, tokens[0].span.start);
        assert_eq!(node.span.end, tokens.last().unwrap().span.end);
    }
}

#[test]
fn pratt_associativity_and_parentheses() {
    let p = valid("a = -2**3**2; a = a-(b-c);");
    let get = |id: ExprId| &p.exprs[id.0].kind;
    let Stmt::Assign { value, .. } = p.stmts[0].kind else {
        panic!()
    };
    let Expr::Unary { value, .. } = *get(value) else {
        panic!()
    };
    let Expr::Binary { right, .. } = *get(value) else {
        panic!()
    };
    assert!(matches!(get(right),Expr::Binary{op,..} if op=="**"));
    let Stmt::Assign { value, .. } = p.stmts[1].kind else {
        panic!()
    };
    let Expr::Binary { right, .. } = *get(value) else {
        panic!()
    };
    assert!(matches!(get(right), Expr::Paren(_)));
}

#[test]
fn modifiers_views_and_measurement_forms() {
    let p = valid(
        "qreg q[4]; creg c[4]; let pair = q[{0,2}] ++ q[3:-1:1]; ctrl(2) @ inv @ pow(0.5) @ U(pi,0,0) $1, $2, q[0]; gphase(pi); measure q -> c; if (c[0]) reset q; else { barrier; }",
    );
    assert!(
        matches!(&p.stmts[3].kind,Stmt::Call{modifiers,operands,..} if modifiers.len()==3&&operands.len()==3)
    );
    assert!(matches!(
        &p.stmts[5].kind,
        Stmt::Measure {
            target: Some(_),
            ..
        }
    ));
}

#[test]
fn recovery_preserves_next_statements_and_else() {
    let source = "qubit[2 q; bit b; reset missing;";
    let out = parse(source);
    assert!(out.failed);
    assert_eq!(
        out.diagnostics[0].labels[0].span,
        Span::new(SourceId::ROOT, 8, 8)
    );
    assert_eq!(out.diagnostics[0].labels[1].span.start, 5);
    assert_eq!(out.program.roots.len(), 3);
    let out = parse("if (b) { x(a,,b) q; reset } else reset q; bit z;");
    assert!(out.failed);
    let p = out.program;
    assert!(matches!(
        p.stmts[p.roots[0].0].kind,
        Stmt::If {
            else_block: Some(_),
            ..
        }
    ));
    assert!(matches!(p.stmts[p.roots[1].0].kind, Stmt::Declare { .. }));
}

#[test]
fn version_and_invalid_forms() {
    valid("OPENQASM 3; bit switch; switch = true;");
    valid("OPENQASM 3.1; { bit b; }");
    for bad in [
        "OPENQASM 3.1; bit switch;",
        "{ bit b; }",
        "a ~= 1;",
        "a = +1;",
        "OPENQASM 3 bit b;",
        "@tag",
    ] {
        assert!(parse(bad).failed, "{bad}");
    }
    assert!(parse_include("OPENQASM 3;", SourceId::ROOT, &ParseOptions::default()).failed);
}

#[test]
fn budgets_are_inclusive_and_fail_even_without_diagnostics() {
    let exact = ParseOptions {
        max_steps: 4,
        max_nodes: 1,
        max_depth: 1,
        max_diagnostics: 0,
        ..Default::default()
    };
    assert!(!parse_with_options("bit b;", &exact).failed);
    for options in [
        ParseOptions {
            max_steps: 3,
            ..exact
        },
        ParseOptions {
            max_nodes: 0,
            ..exact
        },
        ParseOptions {
            max_depth: 0,
            ..exact
        },
    ] {
        let out = parse_with_options("bit b;", &options);
        assert!(out.failed && out.truncated && out.diagnostics.is_empty());
    }
}

#[test]
fn deep_input_recovers_under_extreme_settings() {
    for source in [
        format!("a={}1; bit b;", "1**".repeat(2048)),
        format!("a={}1; bit b;", "1+".repeat(2048)),
        format!("{}reset q; bit b;", "if (a) ".repeat(2048)),
        format!("a={}1{}; bit b;", "f(".repeat(2048), ")".repeat(2048)),
    ] {
        let out = parse_with_options(
            &source,
            &ParseOptions {
                max_depth: if source.starts_with("a=1+") {
                    16
                } else {
                    usize::MAX
                },
                ..Default::default()
            },
        );
        assert!(out.failed && out.truncated);
        let p = out.program;
        assert!(matches!(
            p.stmts[p.roots.last().unwrap().0].kind,
            Stmt::Declare { .. }
        ));
    }
}

#[test]
fn missing_arguments_have_valid_empty_ranges() {
    let out = parse("U(0, /* missing */ , 2) q; bit b;");
    assert!(out.failed);
    let missing = out
        .program
        .exprs
        .iter()
        .find(|e| matches!(e.kind, Expr::Error))
        .unwrap();
    assert!(missing.span.is_empty());
    assert_eq!(missing.tokens.start, missing.tokens.end);
    assert!(out.tokens.get(missing.tokens.clone()).is_some());
}

#[test]
fn timed_gate_and_indexed_statement_arenas() {
    let source = "g[2ns] q;";
    let mut options = ParseOptions {
        max_nodes: 3,
        ..ParseOptions::default()
    };
    let timed = parse_with_options(source, &options);
    assert!(!timed.failed, "{:?}", timed.diagnostics);
    let p = timed.program;
    assert_eq!(p.exprs.len(), 2);
    assert!(matches!(&p.exprs[0].kind, Expr::Duration(t) if t == "2ns"));
    assert!(matches!(&p.exprs[1].kind, Expr::Ident(q) if q == "q"));
    options.max_nodes = 2;
    let limited = parse_with_options(source, &options);
    assert!(limited.failed && limited.truncated);
    assert_eq!(limited.diagnostics[0].code.as_deref(), Some("Q3R001"));

    let indexed = parse("a /* gap */ [0,1][2] += 3; b[1] + 4;");
    assert!(!indexed.failed, "{:?}", indexed.diagnostics);
    let p = &indexed.program;
    let Stmt::Assign { target, .. } = p.stmts[0].kind else {
        panic!()
    };
    let Expr::Index { base, .. } = p.exprs[target.0].kind else {
        panic!()
    };
    let Expr::MultiIndex { base, .. } = p.exprs[base.0].kind else {
        panic!()
    };
    let ident = &p.exprs[base.0];
    assert_eq!(ident.tokens, 0..1);
    assert_eq!(ident.span, indexed.tokens[0].span);
    assert!(matches!(p.stmts[1].kind, Stmt::Expr(_)));

    let bad = parse("a[0] ~= 1; reset q;");
    assert_eq!(bad.diagnostics[0].code.as_deref(), Some("Q3P008"));
    assert_eq!(bad.diagnostics[0].labels[0].span.start, 5);
    assert!(matches!(
        bad.program.stmts.last().map(|s| &s.kind),
        Some(Stmt::Reset(_))
    ));
}
