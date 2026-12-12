use qasmkit_common::{Diagnostic, SourceId, SourceMap, Span, Version};
use qasmkit_qasm2::ast::{Argument, BinaryOp, Expr, GateOp, MathFunc, QOp, Stmt, UnaryOp};
use qasmkit_qasm2::diagnostic::{
    Q2L002, Q2L003, Q2L005, Q2L006, Q2L008, Q2P001, Q2P002, Q2P003, Q2P004, Q2P005, Q2P006, Q2P007,
    Q2P008, Q2P009, Q2P010, Q2P011, Q2P012, Q2P013, Q2P014, Q2P015,
};
use qasmkit_qasm2::{
    ParseOptions, parse, parse_in_source, parse_include, parse_include_in_source,
    parse_include_with_options, parse_with_options,
};

fn codes(diags: &[Diagnostic]) -> Vec<&str> {
    diags.iter().filter_map(|d| d.code.as_deref()).collect()
}

fn primary_slice<'a>(src: &'a str, diag: &Diagnostic) -> &'a str {
    let span = diag.primary_span().expect("expected primary label");
    &src[span.start as usize..span.end as usize]
}

fn slice(src: &str, span: Span) -> &str {
    &src[span.start as usize..span.end as usize]
}

fn parse_single_expr(expr_src: &str, options: &ParseOptions) -> (Expr, Vec<Diagnostic>, String) {
    let src = format!("OPENQASM 2.0;\nU({expr_src}) q[0];\n");
    let out = parse_with_options(&src, options);
    let expr = match out.program.statements.into_iter().next() {
        Some(Stmt::QOp(QOp::UGate(u))) => u.params.into_iter().next().expect("expected expr"),
        other => panic!("expected U gate for `{expr_src}`, got {other:?}"),
    };
    (expr, out.diagnostics, src)
}

fn sexp(expr: &Expr) -> String {
    match expr {
        Expr::Real(lit) => lit.raw.clone(),
        Expr::Int(lit) => lit.raw.clone(),
        Expr::Pi(_) => "pi".to_owned(),
        Expr::Ident(id) => id.name.clone(),
        Expr::Unary { op, operand, .. } => {
            let tag = match op {
                UnaryOp::Neg => "neg",
                UnaryOp::Pos => "pos",
            };
            format!("({tag} {})", sexp(operand))
        }
        Expr::Binary { op, lhs, rhs, .. } => {
            let tag = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Pow => "^",
            };
            format!("({tag} {} {})", sexp(lhs), sexp(rhs))
        }
        Expr::MathCall { func, arg, .. } => {
            let tag = match func {
                MathFunc::Sin => "sin",
                MathFunc::Cos => "cos",
                MathFunc::Tan => "tan",
                MathFunc::Exp => "exp",
                MathFunc::Ln => "ln",
                MathFunc::Sqrt => "sqrt",
            };
            format!("({tag} {})", sexp(arg))
        }
        Expr::Group { expr, .. } => format!("(group {})", sexp(expr)),
        Expr::Error(_) => "<error>".to_owned(),
    }
}

fn expr_depth(expr: &Expr) -> u32 {
    match expr {
        Expr::Real(_) | Expr::Int(_) | Expr::Pi(_) | Expr::Ident(_) | Expr::Error(_) => 1,
        Expr::Unary { operand, .. } => expr_depth(operand) + 1,
        Expr::MathCall { arg, .. } => expr_depth(arg) + 1,
        Expr::Group { expr, .. } => expr_depth(expr) + 1,
        Expr::Binary { lhs, rhs, .. } => expr_depth(lhs).max(expr_depth(rhs)) + 1,
    }
}

fn expr_nodes(expr: &Expr) -> usize {
    match expr {
        Expr::Real(_) | Expr::Int(_) | Expr::Pi(_) | Expr::Ident(_) | Expr::Error(_) => 1,
        Expr::Unary { operand, .. } => expr_nodes(operand) + 1,
        Expr::MathCall { arg, .. } => expr_nodes(arg) + 1,
        Expr::Group { expr, .. } => expr_nodes(expr) + 1,
        Expr::Binary { lhs, rhs, .. } => expr_nodes(lhs) + expr_nodes(rhs) + 1,
    }
}

#[test]
fn parses_all_strict_grammar_productions() {
    let src = r#"// leading comment
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
gate id a { U(0, 0, 0) a; }
gate empty_no_parens a, b {}
gate empty_parens() a { id a; }
gate rot(theta, phi) a, b {
    U(sin(theta), cos(phi), tan(exp(ln(sqrt(pi))))) a;
    CX a, b;
    empty_parens() a;
    rot(theta + 1, phi - 0.5) a, b;
    barrier a, b;
}
opaque op0 a;
opaque op1() a, b;
opaque op2(x, y) a;
U(pi / 2, 0, pi) q[0];
U(0, 0, 0) q;
CX q[0], q[1];
id q;
empty_parens() q[0];
rot(1.0, 2) q, q[1];
measure q -> c;
measure q[0] -> c[1];
reset q;
reset q[1];
barrier q, q[0];
if (c == 0) U(0, 0, 0) q[0];
if (c == 1) CX q[0], q[1];
if (c == 2) id q[0];
if (c == 3) measure q -> c;
if (c == 4) reset q[0];
"#;
    let id = SourceId::new(3);
    let out = parse_in_source(id, src, &ParseOptions::strict());
    assert!(out.diagnostics.is_empty(), "diags: {:?}", out.diagnostics);
    assert!(!out.has_errors());
    assert_eq!(out.comments.len(), 1);
    assert_eq!(out.comments[0].span.source, id);

    let version = out.program.version.as_ref().expect("version header");
    assert_eq!(version.raw, "2.0");
    assert_eq!(version.version, Some(Version::new(2, 0)));
    assert_eq!(slice(src, version.span), "OPENQASM 2.0;");
    assert_eq!(version.span.source, id);
    assert_eq!(out.program.statements.len(), 26);

    match &out.program.statements[0] {
        Stmt::Include {
            path,
            path_span,
            span,
        } => {
            assert_eq!(path, "qelib1.inc");
            assert_eq!(slice(src, *path_span), "\"qelib1.inc\"");
            assert_eq!(slice(src, *span), "include \"qelib1.inc\";");
        }
        other => panic!("expected include, got {other:?}"),
    }
    match &out.program.statements[1] {
        Stmt::QReg { name, size, .. } => {
            assert_eq!(name.name, "q");
            assert_eq!(size.raw, "2");
        }
        other => panic!("expected qreg, got {other:?}"),
    }
    match &out.program.statements[2] {
        Stmt::CReg { name, size, .. } => {
            assert_eq!(name.name, "c");
            assert_eq!(size.raw, "2");
        }
        other => panic!("expected creg, got {other:?}"),
    }
    match &out.program.statements[4] {
        Stmt::Gate(g) => {
            assert_eq!(g.name.name, "empty_no_parens");
            assert!(!g.has_param_parens);
            assert!(g.params.is_empty());
            assert_eq!(g.qubits.len(), 2);
            assert!(g.body.is_empty());
        }
        other => panic!("expected gate, got {other:?}"),
    }
    match &out.program.statements[5] {
        Stmt::Gate(g) => {
            assert_eq!(g.name.name, "empty_parens");
            assert!(g.has_param_parens);
            assert!(g.params.is_empty());
            assert_eq!(g.body.len(), 1);
        }
        other => panic!("expected gate, got {other:?}"),
    }
    match &out.program.statements[6] {
        Stmt::Gate(g) => {
            assert_eq!(g.body.len(), 5);
            assert!(matches!(g.body[0], GateOp::UGate(_)));
            assert!(matches!(g.body[1], GateOp::CxGate(_)));
            match &g.body[2] {
                GateOp::GateCall(call) => assert!(call.has_param_parens),
                other => panic!("expected gate call, got {other:?}"),
            }
            assert!(matches!(g.body[4], GateOp::Barrier { ref qubits, .. } if qubits.len() == 2));
        }
        other => panic!("expected gate, got {other:?}"),
    }
    match (&out.program.statements[7], &out.program.statements[8]) {
        (Stmt::Opaque(a), Stmt::Opaque(b)) => {
            assert!(!a.has_param_parens);
            assert!(b.has_param_parens);
        }
        other => panic!("expected opaque decls, got {other:?}"),
    }
    match &out.program.statements[14] {
        Stmt::QOp(QOp::GateCall(call)) => {
            assert_eq!(call.name.name, "empty_parens");
            assert!(call.has_param_parens);
            assert!(call.params.is_empty());
        }
        other => panic!("expected gate call, got {other:?}"),
    }
    match &out.program.statements[21] {
        Stmt::If { condition, op, .. } => {
            assert_eq!(condition.register.name, "c");
            assert_eq!(condition.value.raw, "0");
            assert_eq!(slice(src, condition.span), "c == 0");
            assert!(matches!(op.as_ref(), QOp::UGate(_)));
        }
        other => panic!("expected if stmt, got {other:?}"),
    }
}

#[test]
fn parse_include_accepts_empty_and_rejects_version_header() {
    let empty = parse_include_with_options("", &ParseOptions::strict());
    assert!(!empty.has_errors());
    assert!(empty.statements.is_empty());

    let valid = "gate h a { u2(0, pi) a; }\nopaque custom(p) q;\n";
    let id = SourceId::new(4);
    let out = parse_include_in_source(id, valid, &ParseOptions::strict());
    assert!(!out.has_errors());
    assert_eq!(out.statements.len(), 2);
    assert_eq!(out.statements[0].span().source, id);

    let with_ver = "OPENQASM 2.0;\ngate x a { U(pi, 0, pi) a; }\n";
    let bad = parse_include(with_ver);
    assert_eq!(codes(&bad.diagnostics), vec![Q2P004]);
    assert_eq!(bad.statements.len(), 2);
    assert!(matches!(bad.statements[0], Stmt::Error(_)));
    assert!(matches!(bad.statements[1], Stmt::Gate(_)));
}

#[test]
fn version_header_matrix() {
    // Relaxed numeric equality for 2.0 / 2.00 preserves raw spelling.
    for raw in ["2.0", "2.00", "2.000"] {
        let src = format!("OPENQASM {raw}; qreg q[1];");
        let out = parse_with_options(&src, &ParseOptions::strict());
        assert!(!out.has_errors(), "{raw}: {:?}", out.diagnostics);
        let hdr = out.program.version.expect("header");
        assert_eq!(hdr.raw, raw);
        assert_eq!(hdr.version, Some(Version::new(2, 0)));
    }

    // Integer `2` is gated by `allow_integer_version`.
    let int2 = "OPENQASM 2; qreg q[1];";
    let relaxed = parse(int2);
    let strict = parse_with_options(int2, &ParseOptions::strict());
    assert!(!relaxed.has_errors());
    assert_eq!(codes(&strict.diagnostics), vec![Q2P002]);
    assert_eq!(relaxed.program, strict.program);
    assert_eq!(
        relaxed.program.version.expect("header").version,
        Some(Version::major_only(2))
    );

    // Non-canonical real spellings and overflows yield `version = None` and `Q2P003`.
    for raw in [
        "2.0e0",
        "2.0E0",
        "2.",
        ".0",
        "02.0",
        "4294967296.0",
        "2.4294967296",
        "4294967296",
    ] {
        let src = format!("OPENQASM {raw}; qreg q[1];");
        let out = parse(&src);
        assert_eq!(codes(&out.diagnostics), vec![Q2P003], "raw={raw}");
        let hdr = out.program.version.expect("header");
        assert_eq!(hdr.raw, raw);
        assert_eq!(hdr.version, None);
        assert_eq!(out.program.statements.len(), 1);
    }

    // Well-formed but unsupported real versions keep the parsed `Version`.
    for (raw, expected) in [
        ("1.0", Version::new(1, 0)),
        ("2.1", Version::new(2, 1)),
        ("3.0", Version::new(3, 0)),
    ] {
        let src = format!("OPENQASM {raw}; qreg q[1];");
        let out = parse_with_options(&src, &ParseOptions::strict());
        assert_eq!(codes(&out.diagnostics), vec![Q2P003], "raw={raw}");
        assert_eq!(out.program.version.expect("header").version, Some(expected));
    }

    // Unsupported integer versions report only `Q2P003`, even in strict mode.
    for (raw, major) in [("1", 1), ("3", 3)] {
        let src = format!("OPENQASM {raw}; qreg q[1];");
        let out = parse_with_options(&src, &ParseOptions::strict());
        assert_eq!(codes(&out.diagnostics), vec![Q2P003], "raw={raw}");
        assert_eq!(
            out.program.version.expect("header").version,
            Some(Version::major_only(major))
        );
    }

    // Leading-zero integer `02` already carries `Q2L002`; do not accept it as 2.
    for opts in [ParseOptions::relaxed(), ParseOptions::strict()] {
        let out = parse_with_options("OPENQASM 02; qreg q[1];", &opts);
        assert_eq!(codes(&out.diagnostics), vec![Q2L002]);
        let hdr = out.program.version.expect("header");
        assert_eq!(hdr.raw, "02");
        assert_eq!(hdr.version, None);
    }

    // Non-leading version header does not satisfy header position and avoids claiming "duplicate".
    let late = parse_with_options("; OPENQASM 2.0; qreg q[1];", &ParseOptions::strict());
    assert!(late.program.version.is_none());
    assert_eq!(codes(&late.diagnostics), vec![Q2P001, Q2P006, Q2P004]);
    assert!(late.diagnostics[2].message.contains("start of the program"));
    assert!(matches!(late.program.statements[0], Stmt::Empty(_)));
    assert!(matches!(late.program.statements[1], Stmt::Error(_)));
    assert!(matches!(late.program.statements[2], Stmt::QReg { .. }));

    // UTF-8 BOM emits an actionable note, reports the first misplaced header accurately,
    // and labels a subsequent header as duplicate.
    let bom = parse_with_options(
        "\u{FEFF}OPENQASM 2.0;\nOPENQASM 2.0;\nqreg\u{00A0}q[1];",
        &ParseOptions::strict(),
    );
    assert_eq!(
        codes(&bom.diagnostics),
        vec![Q2L008, Q2L008, Q2P001, Q2P004, Q2P004]
    );
    assert!(bom.diagnostics[0].notes.iter().any(|n| n.contains("BOM")));
    assert!(
        bom.diagnostics[1]
            .notes
            .iter()
            .any(|n| n.contains("U+00A0"))
    );
    assert!(bom.diagnostics[3].message.contains("start of the program"));
    assert!(bom.diagnostics[4].message.contains("duplicate"));

    // Oversized version literals are truncated inside `Q2P003` messages.
    let long_real = format!("OPENQASM {}.0; qreg q[1];", "9".repeat(300));
    let long_real_out = parse_with_options(&long_real, &ParseOptions::strict());
    assert_eq!(codes(&long_real_out.diagnostics), vec![Q2P003]);
    assert!(long_real_out.diagnostics[0].message.len() < 140);
    assert!(long_real_out.diagnostics[0].message.contains("..."));

    let long_int = format!("OPENQASM {}; qreg q[1];", "9".repeat(300));
    let long_int_out = parse_with_options(&long_int, &ParseOptions::relaxed());
    assert_eq!(codes(&long_int_out.diagnostics), vec![Q2P003]);
    assert!(long_int_out.diagnostics[0].message.len() < 140);
    assert!(long_int_out.diagnostics[0].message.contains("..."));

    // Duplicate header produces `Stmt::Error` and avoids cascading `Q2P005`.
    let dup = parse_with_options("OPENQASM 2.0; OPENQASM 2.0;", &ParseOptions::strict());
    assert_eq!(codes(&dup.diagnostics), vec![Q2P004]);
    assert!(dup.diagnostics[0].message.contains("duplicate"));
    assert!(matches!(
        dup.program.statements.as_slice(),
        [Stmt::Error(_)]
    ));

    // Missing semicolon after valid version keeps the header and parses following statement.
    let no_semi_src = "OPENQASM 2.0\nqreg q[1];";
    let no_semi = parse_with_options(no_semi_src, &ParseOptions::strict());
    assert_eq!(codes(&no_semi.diagnostics), vec![Q2P009]);
    let hdr = no_semi.program.version.expect("header");
    assert_eq!(hdr.version, Some(Version::new(2, 0)));
    assert_eq!(slice(no_semi_src, hdr.span), "OPENQASM 2.0");
    assert!(matches!(
        no_semi.program.statements.as_slice(),
        [Stmt::QReg { .. }]
    ));

    // Missing version token does not also trigger `Q2P001` or `expected ';'`.
    for src in ["OPENQASM ; qreg q[1];", "OPENQASM \"2.0\"; qreg q[1];"] {
        let out = parse_with_options(src, &ParseOptions::strict());
        assert_eq!(codes(&out.diagnostics), vec![Q2P009], "src={src}");
        let hdr = out.program.version.expect("header");
        assert_eq!(hdr.raw, "");
        assert_eq!(hdr.version, None);
        assert!(matches!(
            out.program.statements.as_slice(),
            [Stmt::QReg { .. }]
        ));
    }
}

#[test]
fn empty_program_and_span_semantics() {
    let empty = parse("");
    assert!(!empty.has_errors());
    assert_eq!(empty.program.span, Span::new(SourceId::ROOT, 0, 0));

    let empty_strict = parse_with_options("", &ParseOptions::strict());
    assert_eq!(codes(&empty_strict.diagnostics), vec![Q2P001, Q2P005]);
    assert_eq!(empty.program, empty_strict.program);

    let header_only = parse_with_options("OPENQASM 2.0;", &ParseOptions::strict());
    assert_eq!(codes(&header_only.diagnostics), vec![Q2P005]);

    let only_semi = parse_with_options("OPENQASM 2.0; ;", &ParseOptions::strict());
    assert_eq!(codes(&only_semi.diagnostics), vec![Q2P006, Q2P005]);
    assert_eq!(
        codes(
            &parse_with_options(
                "OPENQASM 2.0; ;",
                &ParseOptions::strict().with_allow_empty_statements(true),
            )
            .diagnostics
        ),
        vec![Q2P005]
    );
    assert_eq!(
        codes(
            &parse_with_options(
                "OPENQASM 2.0; ;",
                &ParseOptions::strict().with_allow_empty_program(true),
            )
            .diagnostics
        ),
        vec![Q2P006]
    );
}

#[test]
fn all_lenient_switches_toggle_independently_with_identical_ast() {
    type Case = (&'static str, &'static str, fn(ParseOptions) -> ParseOptions);
    let cases: &[Case] = &[
        ("qreg q[1];", Q2P001, |o| o.with_allow_missing_version(true)),
        ("OPENQASM 2; qreg q[1];", Q2P002, |o| {
            o.with_allow_integer_version(true)
        }),
        ("OPENQASM 2.0;", Q2P005, |o| {
            o.with_allow_empty_program(true)
        }),
        ("OPENQASM 2.0; ; qreg q[1];", Q2P006, |o| {
            o.with_allow_empty_statements(true)
        }),
        ("OPENQASM 2.0; U(1,) q[0];", Q2P007, |o| {
            o.with_allow_trailing_commas(true)
        }),
        ("OPENQASM 2.0; barrier;", Q2P008, |o| {
            o.with_allow_empty_barrier(true)
        }),
        ("OPENQASM 2.0; gate g a { barrier; }", Q2P008, |o| {
            o.with_allow_empty_barrier(true)
        }),
        ("OPENQASM 2.0; U(+1, 0, 0) q[0];", Q2P015, |o| {
            o.with_allow_unary_plus(true)
        }),
        ("OPENQASM 2.0; U(1e-5, 0, 0) q[0];", Q2L003, |o| {
            o.with_allow_exponent_without_decimal(true)
        }),
        ("OPENQASM 2.0; include 'qelib1.inc';", Q2L005, |o| {
            o.with_allow_single_quoted_include(true)
        }),
    ];
    for &(src, expected_code, enable) in cases {
        let strict = parse_with_options(src, &ParseOptions::strict());
        let enabled = parse_with_options(src, &enable(ParseOptions::strict()));
        let relaxed = parse(src);
        assert_eq!(codes(&strict.diagnostics), vec![expected_code], "src={src}");
        assert!(
            !enabled.has_errors(),
            "src={src}: {:?}",
            enabled.diagnostics
        );
        assert!(!relaxed.has_errors(), "src={src}");
        assert_eq!(strict.program, relaxed.program, "src={src}");
        assert_eq!(enabled.program, relaxed.program, "src={src}");
    }

    // Trailing commas across all list positions.
    let all_trailing = "OPENQASM 2.0;\n\
        gate g(a,) q, { barrier q,; }\n\
        opaque o(a,) q,;\n\
        U(0, 0, 0,) q[0];\n\
        g(1,) q,;\n\
        barrier q,;\n";
    let relaxed = parse(all_trailing);
    let strict = parse_with_options(all_trailing, &ParseOptions::strict());
    assert!(!relaxed.has_errors(), "{:?}", relaxed.diagnostics);
    assert_eq!(codes(&strict.diagnostics), vec![Q2P007; 9]);
    assert_eq!(relaxed.program, strict.program);
}

#[test]
fn number_immediately_followed_by_identifier_is_rejected_at_identifier() {
    let cases = [
        ("OPENQASM 2a;", "a"),
        ("OPENQASM 2.0a;", "a"),
        ("OPENQASM .5a;", "a"),
        ("OPENQASM 0.2e1a;", "a"),
        ("qreg q[2a];", "a"),
        ("U(2.0a, 0, 0) q[0];", "a"),
        ("U(2pi, 0, 0) q[0];", "pi"),
    ];
    for (src, trailing) in cases {
        for opts in [ParseOptions::relaxed(), ParseOptions::strict()] {
            let out = parse_with_options(src, &opts);
            assert!(out.has_errors(), "expected error for `{src}`");
            let p009 = out
                .diagnostics
                .iter()
                .find(|d| d.code.as_deref() == Some(Q2P009))
                .unwrap_or_else(|| {
                    panic!("expected Q2P009 for `{src}`, got {:?}", out.diagnostics)
                });
            assert_eq!(primary_slice(src, p009), trailing, "src={src}");
        }
    }
}

#[test]
fn expression_precedence_and_associativity_matrix() {
    let cases = [
        ("-2 ^ 2", "(neg (^ 2 2))"),
        ("(-2) ^ 2", "(^ (group (neg 2)) 2)"),
        ("2 ^ 3 ^ 2", "(^ 2 (^ 3 2))"),
        ("2 ^ -3", "(^ 2 (neg 3))"),
        ("2 ^ -3 ^ 2", "(^ 2 (neg (^ 3 2)))"),
        ("2 ^ -3 * 4", "(* (^ 2 (neg 3)) 4)"),
        ("-a * b", "(* (neg a) b)"),
        ("a * -b", "(* a (neg b))"),
        ("--x", "(neg (neg x))"),
        ("+-x", "(pos (neg x))"),
        ("1 - 2 - 3", "(- (- 1 2) 3)"),
        ("8 / 4 / 2", "(/ (/ 8 4) 2)"),
        ("1 + 2 * 3 - 4 / 2", "(- (+ 1 (* 2 3)) (/ 4 2))"),
        ("sin(-pi / 2) ^ 2", "(^ (sin (/ (neg pi) 2)) 2)"),
    ];
    for (src, expected) in cases {
        let (expr, diags, _) = parse_single_expr(src, &ParseOptions::relaxed());
        assert!(diags.is_empty(), "`{src}` produced diagnostics: {diags:?}");
        assert_eq!(sexp(&expr), expected, "src={src}");
    }

    // Adjacent `**` emits `Q2P013` and parses as right-associative `Pow`.
    let (pow_expr, pow_diags, full) = parse_single_expr("a ** b ** c", &ParseOptions::relaxed());
    assert_eq!(sexp(&pow_expr), "(^ a (^ b c))");
    assert_eq!(codes(&pow_diags), vec![Q2P013, Q2P013]);
    assert_eq!(primary_slice(&full, &pow_diags[0]), "**");
    assert_eq!(primary_slice(&full, &pow_diags[1]), "**");

    // Space-separated `* *` is NOT treated as `**`.
    let (_, spaced_diags, _) = parse_single_expr("a * * b", &ParseOptions::relaxed());
    assert_eq!(codes(&spaced_diags), vec![Q2P009]);

    // Missing right operand must not stretch the binary span onto the following `,`.
    let src = "OPENQASM 2.0; U(1 + , 0, 0) q[0];";
    let out = parse(src);
    assert_eq!(codes(&out.diagnostics), vec![Q2P009]);
    match &out.program.statements[0] {
        Stmt::QOp(QOp::UGate(u)) => {
            assert_eq!(slice(src, u.params[0].span()), "1 +");
            assert_eq!(u.params.len(), 3);
        }
        other => panic!("expected UGate, got {other:?}"),
    }
}

#[test]
fn expression_depth_and_node_budgets_exact_boundaries() {
    let depth_ok = [
        (1, "1", 1),
        (2, "1 + 2", 2),
        (2, "-1", 2),
        (2, "(1)", 2),
        (2, "sin(1)", 2),
        (3, "1 + (2)", 3),
        (3, "1 + 2 * 3", 3),
        (3, "a ^ b ^ c", 3),
        (3, "((1))", 3),
        (u32::MAX, "1 + 2", 2),
    ];
    for (limit, expr_src, expected_depth) in depth_ok {
        let opts = ParseOptions::strict().with_max_expr_depth(limit);
        let (expr, diags, _) = parse_single_expr(expr_src, &opts);
        assert!(diags.is_empty(), "limit={limit} expr={expr_src}: {diags:?}");
        assert_eq!(expr_depth(&expr), expected_depth);
    }

    let depth_fail = [
        (0, "1"),
        (1, "1 + 2"),
        (1, "-1"),
        (1, "(1)"),
        (1, "sin(1)"),
        (2, "1 + 2 + 3"),
        (2, "--1"),
        (2, "((1))"),
        (2, "1 + 2 * 3"),
        (3, "1 + 2 + 3 + 4"),
        (3, "a ^ b ^ c ^ d"),
        (3, "(((1)))"),
    ];
    for (limit, expr_src) in depth_fail {
        let opts = ParseOptions::strict().with_max_expr_depth(limit);
        let (expr, diags, _) = parse_single_expr(expr_src, &opts);
        assert_eq!(codes(&diags), vec![Q2P014], "limit={limit} expr={expr_src}");
        assert!(diags[0].notes.iter().any(|n| n.contains("depth")));
        assert!(matches!(expr, Expr::Error(_)));
    }

    let nodes_ok = [(1, "1", 1), (2, "-1", 2), (3, "1 + 2", 3)];
    for (limit, expr_src, expected_nodes) in nodes_ok {
        let opts = ParseOptions::strict().with_max_expr_nodes(limit);
        let (expr, diags, _) = parse_single_expr(expr_src, &opts);
        assert!(diags.is_empty(), "limit={limit} expr={expr_src}: {diags:?}");
        assert_eq!(expr_nodes(&expr), expected_nodes);
    }

    let nodes_fail = [(0, "1"), (1, "-1"), (2, "1 + 2"), (4, "1 + 2 + 3")];
    for (limit, expr_src) in nodes_fail {
        let opts = ParseOptions::strict().with_max_expr_nodes(limit);
        let (expr, diags, _) = parse_single_expr(expr_src, &opts);
        assert_eq!(codes(&diags), vec![Q2P014], "limit={limit} expr={expr_src}");
        assert!(diags[0].notes.iter().any(|n| n.contains("node count")));
        assert!(matches!(expr, Expr::Error(_)));
    }

    // Overflow skips balanced parentheses cleanly so sibling arguments still parse.
    let src = "OPENQASM 2.0; U(1 + (2 + 3), 0, pi) q[0];";
    let opts = ParseOptions::strict().with_max_expr_nodes(3);
    let out = parse_with_options(src, &opts);
    assert_eq!(codes(&out.diagnostics), vec![Q2P014]);
    match &out.program.statements[0] {
        Stmt::QOp(QOp::UGate(u)) => {
            assert_eq!(u.params.len(), 3);
            assert!(matches!(u.params[0], Expr::Error(sp) if slice(src, sp) == "1 + (2 + 3)"));
            assert_eq!(sexp(&u.params[1]), "0");
            assert_eq!(sexp(&u.params[2]), "pi");
            assert!(matches!(u.target, Argument::Indexed { ref name, .. } if name.name == "q"));
        }
        other => panic!("expected UGate, got {other:?}"),
    }
}

#[test]
fn deep_expressions_and_nested_ifs_do_not_overflow_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let n = 20_000;
            let deep_parens = format!("OPENQASM 2.0; U({}1{}) q[0];", "(".repeat(n), ")".repeat(n));
            let deep_neg = format!("OPENQASM 2.0; U({}1) q[0];", "-".repeat(n));
            let right_pow = format!("OPENQASM 2.0; U({}2) q[0];", "2^".repeat(n));
            let left_add = format!("OPENQASM 2.0; U({}1) q[0];", "1+".repeat(n));
            let deep_sin = format!(
                "OPENQASM 2.0; U({}1{}) q[0];",
                "sin(".repeat(n),
                ")".repeat(n)
            );
            let bare_carets = format!("OPENQASM 2.0; U({}) q[0];", "^".repeat(n));
            let at_default_limit = format!("OPENQASM 2.0; U({}1) q[0];", "1+".repeat(255));

            for src in [deep_parens, deep_neg, right_pow, left_add, deep_sin] {
                let out = parse_with_options(&src, &ParseOptions::strict());
                assert_eq!(codes(&out.diagnostics), vec![Q2P014]);
                let cloned = out.clone();
                assert_eq!(out, cloned);
                drop(cloned);
                drop(out);
            }
            let caret_out = parse_with_options(&bare_carets, &ParseOptions::strict());
            assert!(caret_out.has_errors());
            drop(caret_out);

            let ok = parse_with_options(&at_default_limit, &ParseOptions::strict());
            assert!(!ok.has_errors(), "{:?}", ok.diagnostics);
            let cloned = ok.clone();
            assert_eq!(ok, cloned);
            if let Stmt::QOp(QOp::UGate(u)) = &ok.program.statements[0] {
                assert_eq!(
                    expr_depth(&u.params[0]),
                    ParseOptions::DEFAULT_MAX_EXPR_DEPTH
                );
            } else {
                panic!("expected UGate");
            }
            drop(cloned);
            drop(ok);

            let nested_if = format!(
                "OPENQASM 2.0; {} x q[0]; qreg r[1];",
                "if (c == 0) ".repeat(5_000)
            );
            let if_out = parse_with_options(&nested_if, &ParseOptions::strict());
            assert_eq!(codes(&if_out.diagnostics), vec![Q2P012]);
            assert_eq!(if_out.program.statements.len(), 2);
            assert!(matches!(if_out.program.statements[0], Stmt::Error(_)));
            assert!(matches!(if_out.program.statements[1], Stmt::QReg { .. }));
        })
        .expect("spawn stack test thread");
    handle.join().expect("stack test thread panicked");
}

#[test]
fn gate_body_errors_and_recovery() {
    let indexed_src = "OPENQASM 2.0;\n\
        gate g a, b {\n\
            U(0, 0, 0) a[0];\n\
            CX a[0], b;\n\
            CX a, b[1];\n\
            h a[0], b;\n\
            barrier a[0], b;\n\
            CX a, b;\n\
        }\n";
    let out = parse(indexed_src);
    assert_eq!(
        codes(&out.diagnostics),
        vec![Q2P010, Q2P010, Q2P010, Q2P010, Q2P010]
    );
    assert_eq!(primary_slice(indexed_src, &out.diagnostics[0]), "a[0]");
    assert_eq!(primary_slice(indexed_src, &out.diagnostics[2]), "b[1]");
    match &out.program.statements[0] {
        Stmt::Gate(g) => {
            assert_eq!(g.body.len(), 6);
            for op in &g.body[..5] {
                assert!(matches!(op, GateOp::Error(_)));
            }
            assert!(matches!(g.body[5], GateOp::CxGate(_)));
        }
        other => panic!("expected Gate, got {other:?}"),
    }

    let disallowed_src = "OPENQASM 2.0;\n\
        gate g a {\n\
            measure a -> c;\n\
            reset a;\n\
            if (c == 0) { h a; }\n\
            include \"x.inc\";\n\
            qreg r[1];\n\
            creg c[1];\n\
            gate inner q { U(0, 0, 0) q; }\n\
            opaque op q;\n\
            OPENQASM 2.0;\n\
            ;\n\
            h a;\n\
        }\n\
        qreg after[1];\n";
    let out = parse(disallowed_src);
    assert_eq!(
        codes(&out.diagnostics),
        vec![
            Q2P011, Q2P011, Q2P011, Q2P011, Q2P011, Q2P011, Q2P011, Q2P011, Q2P011, Q2P009
        ]
    );
    assert_eq!(out.program.statements.len(), 2);
    match &out.program.statements[0] {
        Stmt::Gate(g) => {
            assert_eq!(g.body.len(), 11);
            assert!(matches!(g.body[10], GateOp::GateCall(_)));
        }
        other => panic!("expected Gate, got {other:?}"),
    }
    assert!(matches!(out.program.statements[1], Stmt::QReg { .. }));
}

#[test]
fn if_statement_errors_and_unknown_deduplication() {
    let cases = [
        "if (c[0] == 1) x q[0]; z q[0];",
        "if (c == 1) barrier q; z q[0];",
        "if (c == 1) if (d == 0) x q[0]; z q[0];",
        "if (c == 1) { x q[0]; y q[0]; } z q[0];",
        "if (c == 1) qreg r[1]; z q[0];",
        "if (c == 1) ; z q[0];",
        "if (c == 1) 123; z q[0];",
    ];
    for src in cases {
        let out = parse(src);
        assert_eq!(codes(&out.diagnostics), vec![Q2P012], "src={src}");
        assert_eq!(out.program.statements.len(), 2, "src={src}");
        assert!(matches!(out.program.statements[0], Stmt::Error(_)));
        assert!(matches!(
            out.program.statements[1],
            Stmt::QOp(QOp::GateCall(_))
        ));
    }

    let assign_if = parse("if (c = 1) x q[0]; z q[0];");
    assert_eq!(codes(&assign_if.diagnostics), vec![Q2L008]);
    assert!(matches!(assign_if.program.statements[0], Stmt::Error(_)));
    assert!(matches!(
        assign_if.program.statements[1],
        Stmt::QOp(QOp::GateCall(_))
    ));

    let stray_unknown = parse("qreg q[2] @; qreg r[1];");
    assert_eq!(codes(&stray_unknown.diagnostics), vec![Q2L008]);
    assert_eq!(stray_unknown.program.statements.len(), 2);
    assert!(matches!(
        stray_unknown.program.statements[0],
        Stmt::Error(_)
    ));
    assert!(matches!(
        stray_unknown.program.statements[1],
        Stmt::QReg { .. }
    ));
}

#[test]
fn syntax_edge_cases_and_delimiter_recovery() {
    let cx_parens = parse("CX(0) q[0], q[1];");
    assert_eq!(codes(&cx_parens.diagnostics), vec![Q2P009]);
    assert!(cx_parens.diagnostics[0].message.contains("`CX`"));
    assert!(matches!(
        cx_parens.program.statements[0],
        Stmt::QOp(QOp::Error(_))
    ));

    let rejected_in_relaxed = [
        "CX q[0], q[1],;",
        "U() q[0];",
        "gate g(,) q {}",
        "h(,) q;",
        "barrier ,;",
        "gate g { h a; }",
        "opaque g;",
        "h;",
        "h();",
        "include;",
        "include 5;",
        "exp q[0];",
        "qreg pi[2];",
        "}",
    ];
    for src in rejected_in_relaxed {
        let out = parse(src);
        assert_eq!(codes(&out.diagnostics), vec![Q2P009], "src={src}");
    }

    // Missing semicolon directly before the next keyword-started statement keeps both nodes.
    let missing_semi = parse("qreg q[2]\nqreg r[1];");
    assert_eq!(codes(&missing_semi.diagnostics), vec![Q2P009]);
    assert_eq!(missing_semi.program.statements.len(), 2);
    assert!(matches!(
        missing_semi.program.statements[0],
        Stmt::QReg { .. }
    ));
    assert!(matches!(
        missing_semi.program.statements[1],
        Stmt::QReg { .. }
    ));

    // Trailing garbage after statement yields `Stmt::Error` and recovers.
    let garbage = parse("include \"a.inc\" extra; qreg r[1];");
    assert_eq!(codes(&garbage.diagnostics), vec![Q2P009]);
    assert!(matches!(garbage.program.statements[0], Stmt::Error(_)));
    assert!(matches!(garbage.program.statements[1], Stmt::QReg { .. }));

    // Unterminated include string is unquoted without panicking.
    let unterm_src = "include 'a.inc";
    let unterm = parse(unterm_src);
    assert_eq!(codes(&unterm.diagnostics), vec![Q2L006, Q2P009]);
    match &unterm.program.statements[0] {
        Stmt::Include {
            path, path_span, ..
        } => {
            assert_eq!(path, "a.inc");
            assert_eq!(slice(unterm_src, *path_span), "'a.inc");
        }
        other => panic!("expected include, got {other:?}"),
    }

    // Math function argument recovery.
    let extra_arg = parse("U(sin(x, y), 0, 1) q[0];");
    assert_eq!(codes(&extra_arg.diagnostics), vec![Q2P009]);
    match &extra_arg.program.statements[0] {
        Stmt::QOp(QOp::UGate(u)) => {
            assert_eq!(u.params.len(), 3);
            assert_eq!(sexp(&u.params[0]), "(sin x)");
            assert_eq!(sexp(&u.params[1]), "0");
            assert_eq!(sexp(&u.params[2]), "1");
        }
        other => panic!("expected UGate, got {other:?}"),
    }

    let empty_math = parse("U(sin(), 0, 0) q[0];");
    assert_eq!(codes(&empty_math.diagnostics), vec![Q2P009]);

    let missing_lparen = parse("U(sin x, 0, 0) q[0];");
    assert!(missing_lparen.has_errors());

    // Double comma inside gate call recovers.
    let double_comma = parse("h a,, b;");
    assert_eq!(codes(&double_comma.diagnostics), vec![Q2P009]);
    assert!(matches!(
        double_comma.program.statements[0],
        Stmt::QOp(QOp::Error(_))
    ));

    // Gate parameter list skips unexpected token and recovers to closing brace.
    let bad_param = parse("gate g(a 1, b) q { h q; } qreg r[1];");
    assert_eq!(codes(&bad_param.diagnostics), vec![Q2P009]);
    assert_eq!(bad_param.program.statements.len(), 2);
    assert!(matches!(bad_param.program.statements[0], Stmt::Error(_)));
    assert!(matches!(bad_param.program.statements[1], Stmt::QReg { .. }));

    // Unclosed gate body attaches a secondary label to `{`.
    let unclosed = parse("gate g a { h a;");
    assert_eq!(codes(&unclosed.diagnostics), vec![Q2P009]);
    assert_eq!(unclosed.diagnostics[0].labels.len(), 2);
    assert!(matches!(unclosed.program.statements[0], Stmt::Error(_)));

    // Missing semicolon inside gate body before `}` keeps the operation with one diagnostic.
    let gate_no_semi = parse("gate g a { h a }");
    assert_eq!(codes(&gate_no_semi.diagnostics), vec![Q2P009]);
    match &gate_no_semi.program.statements[0] {
        Stmt::Gate(g) => assert!(matches!(g.body.as_slice(), [GateOp::GateCall(_)])),
        other => panic!("expected Gate, got {other:?}"),
    }

    // Missing semicolon at EOF on a gate call emits a single `Q2P009` and keeps the node.
    let call_no_semi = parse("h q[0]");
    assert_eq!(codes(&call_no_semi.diagnostics), vec![Q2P009]);
    assert!(matches!(
        call_no_semi.program.statements.as_slice(),
        [Stmt::QOp(QOp::GateCall(_))]
    ));
}

#[test]
fn every_utf8_prefix_parses_without_panic() {
    let sample = "OPENQASM 2.0;\n\
        // 注释 🚀\n\
        include \"qelib1.inc\";\n\
        qreg q[2];\n\
        creg c[2];\n\
        gate g(a, b) x, y { U(sin(-a^b), +0.5, pi/2) x; CX x, y; barrier x, y; }\n\
        opaque op(t) z;\n\
        g(1.0, 2**3) q[0], q[1];\n\
        if (c == 1) measure q -> c;\n\
        if (c[0] = 2) { reset q[0]; }\n\
        barrier;\n";
    let len = sample.len();
    for (idx, _) in sample.char_indices().chain(std::iter::once((len, '\0'))) {
        let prefix = &sample[..idx];
        for opts in [ParseOptions::relaxed(), ParseOptions::strict()] {
            let main_out = parse_with_options(prefix, &opts);
            assert!((main_out.program.span.end as usize) <= idx);
            for d in &main_out.diagnostics {
                if let Some(sp) = d.primary_span() {
                    assert!(sp.start <= sp.end && (sp.end as usize) <= idx);
                }
            }
            let inc_out = parse_include_with_options(prefix, &opts);
            for d in &inc_out.diagnostics {
                if let Some(sp) = d.primary_span() {
                    assert!(sp.start <= sp.end && (sp.end as usize) <= idx);
                }
            }
        }
    }
}

fn balanced_unknown_sum(leaves: usize) -> String {
    if leaves <= 1 {
        return "@".to_owned();
    }
    let mid = leaves / 2;
    format!(
        "{} + ({})",
        balanced_unknown_sum(mid),
        balanced_unknown_sum(leaves - mid)
    )
}

fn assert_stmt_expr_budgets(stmts: &[Stmt], max_depth: u32, max_nodes: usize) {
    let check_expr = |expr: &Expr| {
        if max_depth >= 1 {
            assert!(expr_depth(expr) <= max_depth);
        }
        if max_nodes >= 1 {
            assert!(expr_nodes(expr) <= max_nodes);
        }
    };
    let check_qop = |qop: &QOp| match qop {
        QOp::UGate(u) => u.params.iter().for_each(check_expr),
        QOp::GateCall(call) => call.params.iter().for_each(check_expr),
        _ => {}
    };
    for stmt in stmts {
        match stmt {
            Stmt::QOp(qop) => check_qop(qop),
            Stmt::If { op, .. } => check_qop(op),
            Stmt::Gate(gate) => {
                for op in &gate.body {
                    match op {
                        GateOp::UGate(u) => u.params.iter().for_each(check_expr),
                        GateOp::GateCall(call) => call.params.iter().for_each(check_expr),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

#[test]
fn error_expr_nodes_respect_max_expr_nodes_budget() {
    let opts = ParseOptions::strict().with_max_expr_nodes(2);
    for (src, expected_rest) in [
        ("OPENQASM 2.0; U(1+, 0, 0) q;", vec!["0", "0"]),
        ("OPENQASM 2.0; U(1+@, 0, 0) q;", vec!["0", "0"]),
        ("OPENQASM 2.0; U(@ + @ + @) q[0];", vec![]),
    ] {
        let out = parse_with_options(src, &opts);
        assert!(
            codes(&out.diagnostics).contains(&Q2P014),
            "src={src} diags={:?}",
            out.diagnostics
        );
        match out.program.statements.as_slice() {
            [Stmt::QOp(QOp::UGate(u))] => {
                assert!(matches!(u.params[0], Expr::Error(_)), "src={src}");
                let rest: Vec<String> = u.params[1..].iter().map(sexp).collect();
                assert_eq!(rest, expected_rest, "src={src}");
            }
            other => panic!("expected retained UGate for {src}, got {other:?}"),
        }
        assert_stmt_expr_budgets(
            &out.program.statements,
            opts.max_expr_depth,
            opts.max_expr_nodes,
        );
    }

    let wide = format!("OPENQASM 2.0; U({}) q[0];", balanced_unknown_sum(2_048));
    let default_opts = ParseOptions::strict();
    let wide_out = parse_with_options(&wide, &default_opts);
    assert!(codes(&wide_out.diagnostics).contains(&Q2P014));
    match wide_out.program.statements.as_slice() {
        [Stmt::QOp(QOp::UGate(u))] => {
            assert_eq!(u.params.len(), 1);
            assert!(matches!(u.params[0], Expr::Error(_)));
        }
        other => panic!("expected retained UGate for wide sum, got {other:?}"),
    }
    assert_stmt_expr_budgets(
        &wide_out.program.statements,
        default_opts.max_expr_depth,
        default_opts.max_expr_nodes,
    );
}

#[test]
fn gate_body_disallowed_if_consumes_guarded_builtin_ops() {
    for src in [
        "OPENQASM 2.0; gate g a { if (c == 0) U(0, 0, 0) a; h a; }",
        "OPENQASM 2.0; gate g a {\n    if (c == 0)\n        U(0, 0, 0) a;\n    h a;\n}",
        "OPENQASM 2.0; gate g a, b { if (c == 0) CX a, b; h a; }",
        "OPENQASM 2.0; gate g a, b { if (c == 0) barrier a, b; h a; }",
        "OPENQASM 2.0; gate g a { if (c == 0) if (d == 1) U(0, 0, 0) a; h a; }",
        "OPENQASM 2.0; gate g a { if (c == 0) { U(0, 0, 0) a; } h a; }",
    ] {
        let out = parse_with_options(src, &ParseOptions::strict());
        assert_eq!(codes(&out.diagnostics), vec![Q2P011], "src={src}");
        match &out.program.statements[0] {
            Stmt::Gate(gate) => assert!(
                matches!(
                    gate.body.as_slice(),
                    [GateOp::Error(_), GateOp::GateCall(_)]
                ),
                "src={src} body={:?}",
                gate.body
            ),
            other => panic!("expected Gate for {src}, got {other:?}"),
        }
    }
}

#[test]
fn missing_delimiters_preserve_following_statements() {
    let if_newline_qreg = parse("if (c == 1\nqreg r[1];");
    assert_eq!(codes(&if_newline_qreg.diagnostics), vec![Q2P009]);
    assert!(matches!(
        if_newline_qreg.program.statements.as_slice(),
        [Stmt::Error(_), Stmt::QReg { .. }]
    ));

    let if_semi_call = parse("if (c == 1; x q[0];");
    assert_eq!(codes(&if_semi_call.diagnostics), vec![Q2P009]);
    assert!(matches!(
        if_semi_call.program.statements.as_slice(),
        [Stmt::Error(_), Stmt::QOp(QOp::GateCall(_))]
    ));

    let if_eof = parse("if (c == 1");
    assert_eq!(codes(&if_eof.diagnostics), vec![Q2P009]);
    assert!(matches!(
        if_eof.program.statements.as_slice(),
        [Stmt::Error(_)]
    ));

    let if_newline_call = parse("if (c == 1\nx q[0];");
    assert_eq!(codes(&if_newline_call.diagnostics), vec![Q2P009]);
    assert!(matches!(
        if_newline_call.program.statements.as_slice(),
        [Stmt::Error(_), Stmt::QOp(QOp::GateCall(_))]
    ));

    let u_unclosed = parse("U(0, 0, 0\nqreg q[1];");
    assert_eq!(codes(&u_unclosed.diagnostics), vec![Q2P009]);
    assert!(matches!(
        u_unclosed.program.statements.as_slice(),
        [Stmt::QOp(QOp::Error(_)), Stmt::QReg { .. }]
    ));

    let qreg_then_call = parse("OPENQASM 2.0;\nopaque h a;\nqreg q[1]\nh q;\ncreg c[1];");
    assert_eq!(codes(&qreg_then_call.diagnostics), vec![Q2P009]);
    assert!(matches!(
        qreg_then_call.program.statements.as_slice(),
        [
            Stmt::Opaque(_),
            Stmt::QReg { .. },
            Stmt::QOp(QOp::GateCall(_)),
            Stmt::CReg { .. },
        ]
    ));

    let version_then_call = parse("OPENQASM 2.0\nh q;\nqreg r[1];");
    assert_eq!(codes(&version_then_call.diagnostics), vec![Q2P009]);
    assert_eq!(
        version_then_call
            .program
            .version
            .as_ref()
            .map(|v| v.raw.as_str()),
        Some("2.0")
    );
    assert!(matches!(
        version_then_call.program.statements.as_slice(),
        [Stmt::QOp(QOp::GateCall(_)), Stmt::QReg { .. }]
    ));

    let gate_then_call = parse("gate g a { U(0, 0, 0) a\nh a; }");
    assert_eq!(codes(&gate_then_call.diagnostics), vec![Q2P009]);
    match &gate_then_call.program.statements[0] {
        Stmt::Gate(gate) => assert!(matches!(
            gate.body.as_slice(),
            [GateOp::UGate(_), GateOp::GateCall(_)]
        )),
        other => panic!("expected Gate, got {other:?}"),
    }

    let call_then_call = parse("h a\nx b;");
    assert_eq!(codes(&call_then_call.diagnostics), vec![Q2P009]);
    assert!(matches!(
        call_then_call.program.statements.as_slice(),
        [Stmt::QOp(QOp::GateCall(_)), Stmt::QOp(QOp::GateCall(_))]
    ));

    // Multiline comma-separated argument lists remain intact.
    let multiline_args = parse("cx a,\nb;");
    assert!(multiline_args.diagnostics.is_empty());
    assert!(matches!(
        multiline_args.program.statements.as_slice(),
        [Stmt::QOp(QOp::GateCall(call))] if call.qubits.len() == 2
    ));

    // Same-line trailing identifier garbage still turns the statement into an error.
    let trailing_garbage = parse("include \"a.inc\" extra;");
    assert_eq!(codes(&trailing_garbage.diagnostics), vec![Q2P009]);
    assert!(matches!(
        trailing_garbage.program.statements.as_slice(),
        [Stmt::Error(_)]
    ));
}

#[test]
fn single_syntax_errors_do_not_duplicate_diagnostics() {
    for src in [
        "if (1 == 1) x q[0];",
        "h\nqreg r[1];",
        "barrier\nqreg r[1];",
        "gate g a { barrier }",
        "opaque g\nqreg r[1];",
        "U(\"x\", 0, 0) q;",
        "U(qreg, 1) q[0];",
        "U(sin x, 0, 0) q[0];",
        "opaque g(a; qreg r[1];",
        "gate g(a { h a; }",
    ] {
        let out = parse(src);
        assert_eq!(
            codes(&out.diagnostics),
            vec![Q2P009],
            "src={src} diags={:?}",
            out.diagnostics
        );
    }

    let neq = parse("if (c != 1) x q[0];");
    assert_eq!(codes(&neq.diagnostics), vec![Q2L008]);

    let unclosed_idx_src = "if (c[0) x q[0];";
    let unclosed_idx = parse(unclosed_idx_src);
    assert_eq!(codes(&unclosed_idx.diagnostics), vec![Q2P009, Q2P012]);
    let idx_span = unclosed_idx.diagnostics[1].primary_span().unwrap();
    assert_eq!(
        &unclosed_idx_src[idx_span.start as usize..idx_span.end as usize],
        "c[0"
    );

    // Disallowed gate-body indexing followed by a missing semicolon still reports both.
    let indexed_no_semi = parse("gate g a { barrier a[0] }");
    assert_eq!(codes(&indexed_no_semi.diagnostics), vec![Q2P010, Q2P009]);
}

#[test]
fn deterministic_token_soup_respects_spans_and_expr_budgets() {
    let pieces = [
        "OPENQASM ",
        "2.0",
        "2",
        "include ",
        "\"a\"",
        "qreg ",
        "creg ",
        "gate ",
        "opaque ",
        "U",
        "CX",
        "measure ",
        "reset ",
        "barrier ",
        "if",
        "sin",
        "pi",
        "q",
        "c",
        "h",
        "0",
        "1",
        "1.5",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        ",",
        ";",
        "->",
        "==",
        "=",
        "+",
        "-",
        "*",
        "**",
        "/",
        "^",
        "@",
        " ",
        "\n",
    ];
    let configs = [
        ParseOptions::relaxed()
            .with_max_expr_depth(4)
            .with_max_expr_nodes(7),
        ParseOptions::strict()
            .with_max_expr_depth(4)
            .with_max_expr_nodes(7),
        ParseOptions::relaxed(),
    ];
    let mut state: u64 = 0xD1B5_4A32_D192_ED03;
    for case in 0..300 {
        let len = (case % 48) + 1;
        let mut src = String::new();
        for _ in 0..len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            src.push_str(pieces[(state as usize) % pieces.len()]);
        }
        let mut map = SourceMap::new();
        let _ = map.add_file("root.qasm", "");
        let id = map.add_file("soup.qasm", &src).expect("fits u32");
        assert_ne!(id, SourceId::ROOT);
        for opts in &configs {
            let main_out = parse_in_source(id, &src, opts);
            assert_eq!(main_out.program.span.source, id);
            assert!((main_out.program.span.end as usize) <= src.len());
            assert_stmt_expr_budgets(
                &main_out.program.statements,
                opts.max_expr_depth,
                opts.max_expr_nodes,
            );
            for stmt in &main_out.program.statements {
                let sp = stmt.span();
                assert_eq!(sp.source, id);
                assert!(sp.start <= sp.end && (sp.end as usize) <= src.len());
                assert!(src.is_char_boundary(sp.start as usize));
                assert!(src.is_char_boundary(sp.end as usize));
            }
            for d in &main_out.diagnostics {
                for l in &d.labels {
                    assert_eq!(l.span.source, id);
                    assert!(l.span.start <= l.span.end);
                    assert!((l.span.end as usize) <= src.len());
                    assert!(src.is_char_boundary(l.span.start as usize));
                    assert!(src.is_char_boundary(l.span.end as usize));
                }
                let rendered = d.render(&map);
                assert!(
                    !rendered
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
                );
            }
            let inc_out = parse_include_in_source(id, &src, opts);
            assert_stmt_expr_budgets(
                &inc_out.statements,
                opts.max_expr_depth,
                opts.max_expr_nodes,
            );
            for stmt in &inc_out.statements {
                let sp = stmt.span();
                assert_eq!(sp.source, id);
                assert!(sp.start <= sp.end && (sp.end as usize) <= src.len());
            }
            for d in &inc_out.diagnostics {
                for l in &d.labels {
                    assert_eq!(l.span.source, id);
                    assert!(l.span.start <= l.span.end);
                    assert!((l.span.end as usize) <= src.len());
                    assert!(src.is_char_boundary(l.span.start as usize));
                    assert!(src.is_char_boundary(l.span.end as usize));
                }
                let rendered = d.render(&map);
                assert!(
                    !rendered
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
                );
            }
        }
    }
}

#[test]
fn missing_delimiter_recovery_matrix() {
    let prefixes = [
        // Missing `;`
        "qreg q[1]",
        "h q[0]",
        "U(0, 0, 0) q[0]",
        // Missing `)`
        "U(0, 0, 0",
        "h(0, 1",
        "if (c == 1",
        "gate g(a",
        "if (c == 0) U(0, 0, 0",
        // Missing `]`
        "qreg q[1",
        "h q[0",
        "if (c == 0) h q[0",
    ];
    let followers = [
        ("qreg r[1];", "qreg"),
        ("x q[0];", "x"),
        ("rx(pi) q[0];", "rx"),
        ("U(0, 0, 0) q[0];", "U"),
        ("", ""),
    ];
    for eol in ["\n", "\r\n", "\r"] {
        for prefix in prefixes {
            for (follower, head) in followers {
                let src = if follower.is_empty() {
                    prefix.to_owned()
                } else {
                    format!("{prefix}{eol}{follower}")
                };
                for is_include in [false, true] {
                    let (stmts, diags) = if is_include {
                        let out = parse_include(&src);
                        (out.statements, out.diagnostics)
                    } else {
                        let out = parse(&src);
                        (out.program.statements, out.diagnostics)
                    };
                    assert_eq!(
                        codes(&diags),
                        vec![Q2P009],
                        "include={is_include} src={src:?} diags={diags:?}"
                    );
                    assert_eq!(
                        primary_slice(&src, &diags[0]),
                        head,
                        "include={is_include} src={src:?}"
                    );
                    assert_eq!(
                        slice(&src, stmts[0].span()),
                        prefix,
                        "include={is_include} src={src:?}"
                    );
                    if follower.is_empty() {
                        assert_eq!(stmts.len(), 1, "include={is_include} src={src:?}");
                        continue;
                    }
                    assert_eq!(stmts.len(), 2, "include={is_include} src={src:?}");
                    assert_eq!(
                        slice(&src, stmts[1].span()),
                        follower,
                        "include={is_include} src={src:?}"
                    );
                    match head {
                        "qreg" => assert!(
                            matches!(stmts[1], Stmt::QReg { ref name, .. } if name.name == "r")
                        ),
                        "x" => assert!(
                            matches!(stmts[1], Stmt::QOp(QOp::GateCall(ref c)) if c.name.name == "x")
                        ),
                        "rx" => assert!(
                            matches!(stmts[1], Stmt::QOp(QOp::GateCall(ref c)) if c.name.name == "rx" && c.params.len() == 1)
                        ),
                        "U" => assert!(matches!(stmts[1], Stmt::QOp(QOp::UGate(_)))),
                        _ => unreachable!(),
                    }
                }
            }
        }

        // Gate-body missing `;`, `)`, and `]` across line endings.
        for (body_prefix, expected_codes) in [
            ("U(0, 0, 0) a", vec![Q2P009]),
            ("h a", vec![Q2P009]),
            ("U(0, 0, 0", vec![Q2P009]),
            ("h(0", vec![Q2P009]),
            ("h a[0", vec![Q2P009, Q2P010]),
        ] {
            for (follower, head) in [
                ("x a;", "x"),
                ("rx(pi) a;", "rx"),
                ("U(0, 0, 0) a;", "U"),
                ("", "}"),
            ] {
                let src = if follower.is_empty() {
                    format!("gate g a {{ {body_prefix}{eol}}}")
                } else {
                    format!("gate g a {{ {body_prefix}{eol}{follower}{eol}}}")
                };
                let out = parse(&src);
                assert_eq!(
                    codes(&out.diagnostics),
                    expected_codes,
                    "src={src:?} diags={:?}",
                    out.diagnostics
                );
                assert_eq!(
                    primary_slice(&src, &out.diagnostics[0]),
                    head,
                    "src={src:?}"
                );
                let Stmt::Gate(gate) = &out.program.statements[0] else {
                    panic!(
                        "expected Gate for {src:?}, got {:?}",
                        out.program.statements
                    );
                };
                assert_eq!(slice(&src, gate.body[0].span()), body_prefix, "src={src:?}");
                if follower.is_empty() {
                    assert_eq!(gate.body.len(), 1, "src={src:?}");
                } else {
                    assert_eq!(gate.body.len(), 2, "src={src:?}");
                    assert_eq!(slice(&src, gate.body[1].span()), follower, "src={src:?}");
                }
            }
        }
    }

    // Valid multiline expressions and gate arguments are not prematurely split.
    let multiline_expr = parse("U(0,\nx,\n0) q[0];");
    assert!(multiline_expr.diagnostics.is_empty());
    assert!(matches!(
        multiline_expr.program.statements.as_slice(),
        [Stmt::QOp(QOp::UGate(u))] if u.params.len() == 3
    ));
    let multiline_target = parse("h\nq[0];");
    assert!(multiline_target.diagnostics.is_empty());
    let overflow_multiline = parse_with_options(
        "OPENQASM 2.0; U(1 + 2 +\nx, 0, 0) q[0];",
        &ParseOptions::strict().with_max_expr_nodes(2),
    );
    assert_eq!(codes(&overflow_multiline.diagnostics), vec![Q2P014]);
    match overflow_multiline.program.statements.as_slice() {
        [Stmt::QOp(QOp::UGate(u))] => {
            assert!(matches!(u.params[0], Expr::Error(_)));
            assert_eq!(sexp(&u.params[1]), "0");
            assert_eq!(sexp(&u.params[2]), "0");
        }
        other => panic!("expected retained UGate, got {other:?}"),
    }
}

#[test]
fn realistic_circuits_parse_strictly_with_expected_ast() {
    let bell = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
";
    let bell_out = parse_with_options(bell, &ParseOptions::strict());
    assert!(
        bell_out.diagnostics.is_empty(),
        "{:?}",
        bell_out.diagnostics
    );
    assert_eq!(
        bell_out.program.version.as_ref().and_then(|v| v.version),
        Some(Version::new(2, 0))
    );
    assert_eq!(bell_out.program.statements.len(), 6);
    assert!(matches!(
        bell_out.program.statements.as_slice(),
        [
            Stmt::Include { path, .. },
            Stmt::QReg { .. },
            Stmt::CReg { .. },
            Stmt::QOp(QOp::GateCall(h)),
            Stmt::QOp(QOp::GateCall(cx)),
            Stmt::QOp(QOp::Measure { .. }),
        ] if path == "qelib1.inc" && h.name.name == "h" && cx.name.name == "cx" && cx.qubits.len() == 2
    ));

    let teleport = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[3];
creg c0[1];
creg c1[1];
creg c2[1];
opaque prep a;
gate post q { }
u3(0.3, 0.2, 0.1) q[0];
h q[1];
cx q[1], q[2];
barrier q;
cx q[0], q[1];
h q[0];
measure q[0] -> c0[0];
measure q[1] -> c1[0];
if (c0 == 1) z q[2];
if (c1 == 1) x q[2];
post q[2];
measure q[2] -> c2[0];
reset q;
";
    let tp_out = parse_with_options(teleport, &ParseOptions::strict());
    assert!(tp_out.diagnostics.is_empty(), "{:?}", tp_out.diagnostics);
    assert_eq!(tp_out.program.statements.len(), 20);
    assert!(matches!(tp_out.program.statements[5], Stmt::Opaque(_)));
    assert!(matches!(tp_out.program.statements[6], Stmt::Gate(ref g) if g.body.is_empty()));
    assert!(matches!(
        tp_out.program.statements[10],
        Stmt::Barrier { .. }
    ));
    assert!(matches!(tp_out.program.statements[15], Stmt::If { .. }));
    assert!(matches!(
        tp_out.program.statements[19],
        Stmt::QOp(QOp::Reset { .. })
    ));

    // Deleting any single `;`, `)`, or `]` before the final line still preserves `reset q;`.
    let cutoff = teleport.rfind("reset q;").unwrap();
    for (idx, ch) in teleport[..cutoff].char_indices() {
        if !matches!(ch, ';' | ')' | ']') {
            continue;
        }
        let mut mutated = String::with_capacity(teleport.len() - 1);
        mutated.push_str(&teleport[..idx]);
        mutated.push_str(&teleport[idx + 1..]);
        let out = parse_with_options(&mutated, &ParseOptions::strict());
        assert!(out.has_errors(), "expected error deleting {ch:?} at {idx}");
        assert!(
            matches!(
                out.program.statements.last(),
                Some(Stmt::QOp(QOp::Reset { .. }))
            ),
            "lost trailing reset deleting {ch:?} at {idx}: {:?}",
            out.program.statements
        );
    }

    let qft3 = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[3];
creg c[3];
h q[0];
cu1(pi/2^1) q[1], q[0];
cu1(pi/2^2) q[2], q[0];
h q[1];
cu1(pi/2) q[2], q[1];
h q[2];
U(sin(pi/4), cos(pi/4), ln(exp(sqrt(4.0))) * tan(0.0)) q[0];
measure q -> c;
";
    let qft_out = parse_with_options(qft3, &ParseOptions::strict());
    assert!(qft_out.diagnostics.is_empty(), "{:?}", qft_out.diagnostics);
    assert_eq!(qft_out.program.statements.len(), 11);
    match &qft_out.program.statements[4] {
        Stmt::QOp(QOp::GateCall(c)) => {
            assert_eq!(c.name.name, "cu1");
            assert_eq!(sexp(&c.params[0]), "(/ pi (^ 2 1))");
        }
        other => panic!("expected cu1 GateCall, got {other:?}"),
    }
    match &qft_out.program.statements[9] {
        Stmt::QOp(QOp::UGate(u)) => {
            assert_eq!(sexp(&u.params[0]), "(sin (/ pi 4))");
            assert_eq!(sexp(&u.params[1]), "(cos (/ pi 4))");
            assert_eq!(sexp(&u.params[2]), "(* (ln (exp (sqrt 4.0))) (tan 0.0))");
        }
        other => panic!("expected UGate, got {other:?}"),
    }
}

#[test]
fn malformed_gate_if_never_releases_its_guarded_operation() {
    for prefix in ["if", "if (", "if (c == 0", "if (c == 0) if"] {
        for op in ["U(0,0,0) a", "CX a,b", "barrier a,b", "x a"] {
            let src = format!("gate g a,b {{ {prefix}\n{op}; h a; }}");
            let out = parse(&src);
            assert_eq!(codes(&out.diagnostics), [Q2P011], "{src}");
            assert_eq!(
                out.diagnostics[0].primary_span().unwrap().start as usize,
                src.find("if").unwrap()
            );
            let Stmt::Gate(gate) = &out.program.statements[0] else {
                panic!("{src}")
            };
            assert!(
                matches!(gate.body.as_slice(), [GateOp::Error(span), GateOp::GateCall(_)] if span.end as usize == src.find(';').unwrap()+1),
                "{src}"
            );
        }
    }
}
