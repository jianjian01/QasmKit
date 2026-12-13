//! Diagnostic contract, span accuracy, include-chain, truncation, and parser
//! recovery tests for OpenQASM 3.

use qasmkit_common::{
    Diagnostic, LabelStyle, MemoryIncludeResolver, NoopIncludeResolver, Severity, SourceId, Version,
};
use qasmkit_qasm3::{
    AnalyzeOptions, FullAnalyzeOutput, LowerOptions, ParseOptions, analyze, analyze_with_options,
    parse, parse_with_options, to_ir, to_ir_with_options,
};

fn span_matches_fragment(src: &str, span: qasmkit_common::Span, fragment: &str) -> bool {
    if span.source != SourceId::ROOT {
        return false;
    }
    let start = span.start as usize;
    let end = span.end as usize;
    if start > end || end > src.len() {
        return false;
    }
    if fragment.is_empty() {
        return true;
    }
    let slice = &src[start..end];
    if !slice.is_empty() && (fragment.contains(slice) || slice.contains(fragment)) {
        return true;
    }
    // Insertion-point diagnostics may have an empty span right at or adjacent to the fragment.
    src.match_indices(fragment)
        .any(|(idx, matched)| idx <= start && end <= idx + matched.len() + 1)
}

fn assert_diagnostic(
    diag: &Diagnostic,
    src: &str,
    expected_code: &str,
    expected_primary_fragment: &str,
    expected_secondary_fragments: &[&str],
) {
    assert_eq!(diag.severity, Severity::Error, "expected error: {diag:?}");
    assert_eq!(
        diag.code.as_deref(),
        Some(expected_code),
        "wrong diagnostic code in:\n{src}\ngot: {diag:?}"
    );
    let primary = diag
        .primary_span()
        .unwrap_or_else(|| panic!("missing primary span in {diag:?}"));
    assert!(
        span_matches_fragment(src, primary, expected_primary_fragment),
        "primary span {:?} ({:?}) did not match {:?} in:\n{src}\ndiag: {diag:?}",
        primary,
        src.get(primary.start as usize..primary.end as usize),
        expected_primary_fragment
    );
    let secondaries: Vec<_> = diag
        .labels
        .iter()
        .filter(|l| l.style == LabelStyle::Secondary)
        .collect();
    for frag in expected_secondary_fragments {
        assert!(
            secondaries
                .iter()
                .any(|l| span_matches_fragment(src, l.span, frag)),
            "expected secondary label matching {frag:?} in:\n{src}\nsecondaries: {secondaries:?}"
        );
    }
}

fn expect_error(
    src: &str,
    expected_code: &str,
    expected_primary_fragment: &str,
    expected_secondary_fragments: &[&str],
) -> FullAnalyzeOutput {
    let output = analyze("main.qasm", src);
    assert!(
        output.failed(),
        "expected failure {expected_code} for:\n{src}"
    );
    assert!(output.verified().is_none());
    let matching = output
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some(expected_code))
        .unwrap_or_else(|| {
            panic!(
                "expected diagnostic code {expected_code} in:\n{src}\ngot: {:?}",
                output.diagnostics
            )
        });
    assert_diagnostic(
        matching,
        src,
        expected_code,
        expected_primary_fragment,
        expected_secondary_fragments,
    );
    output
}

fn expect_error_with_options(
    src: &str,
    options: &AnalyzeOptions,
    expected_code: &str,
    expected_primary_fragment: &str,
    expected_secondary_fragments: &[&str],
) -> FullAnalyzeOutput {
    let output = analyze_with_options("main.qasm", src, &NoopIncludeResolver, options);
    assert!(
        output.failed(),
        "expected failure {expected_code} for:\n{src}"
    );
    assert!(output.verified().is_none());
    let matching = output
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some(expected_code))
        .unwrap_or_else(|| {
            panic!(
                "expected diagnostic code {expected_code} in:\n{src}\ngot: {:?}",
                output.diagnostics
            )
        });
    assert_diagnostic(
        matching,
        src,
        expected_code,
        expected_primary_fragment,
        expected_secondary_fragments,
    );
    output
}

#[test]
fn version_diagnostic_codes() {
    // Q3V001: 3.1-only features in 3.0
    expect_error("OPENQASM 3.0;\n{ int x = 1; }", "Q3V001", "{", &[]);
    expect_error(
        "OPENQASM 3.0;\nint x = 1;\nswitch (x) { default { } }",
        "Q3V001",
        "switch",
        &[],
    );

    // Q3V002: unsupported explicit version and unsupported default_version
    expect_error("OPENQASM 2.0;\nqubit q;", "Q3V002", "2.0", &[]);
    expect_error("OPENQASM 3.2;\nqubit q;", "Q3V002", "3.2", &[]);
    let mut bad_default = AnalyzeOptions::default();
    bad_default.parse.default_version = Version::new(2, 0);
    expect_error_with_options("qubit q;", &bad_default, "Q3V002", "", &[]);

    // Q3V003: missing or malformed version number
    expect_error("OPENQASM ;\nqubit q;", "Q3V003", "", &[]);
    expect_error("OPENQASM abc;\nqubit q;", "Q3V003", "", &[]);

    // Q3V004: missing header when require_header is true
    let mut req_header = AnalyzeOptions::default();
    req_header.parse.require_header = true;
    expect_error_with_options("qubit q;", &req_header, "Q3V004", "", &[]);

    // Q3V005: version header not first / duplicate header
    expect_error(
        "OPENQASM 3.0;\nqubit q;\nOPENQASM 3.0;",
        "Q3V005",
        "OPENQASM",
        &[],
    );
}

#[test]
fn lexer_diagnostic_codes() {
    // Q3L001: invalid or missing digit
    expect_error("OPENQASM 3.0;\nint x = 0x;", "Q3L001", "x", &[]);
    expect_error("OPENQASM 3.0;\nint x = 0b;", "Q3L001", "b", &[]);
    expect_error("OPENQASM 3.0;\nfloat x = 1.0e+;", "Q3L001", "+", &[]);

    // Q3L002: unterminated block comment
    expect_error(
        "OPENQASM 3.0;\n/* unterminated",
        "Q3L002",
        "/* unterminated",
        &[],
    );

    // Q3L003: invalid hardware qubit
    expect_error("OPENQASM 3.0;\nreset $;", "Q3L003", "$", &[]);

    // Q3L004: invalid character
    expect_error("OPENQASM 3.0;\n`qubit q;", "Q3L004", "`", &[]);

    // Q3L005: unterminated quoted literal
    expect_error(
        "OPENQASM 3.0;\ninclude \"unterminated",
        "Q3L005",
        "\"unterminated",
        &[],
    );

    // Q3L006: invalid quoted literal (empty include path / invalid bitstring char)
    expect_error("OPENQASM 3.0;\ninclude \"\";", "Q3L006", "", &[]);
    expect_error("OPENQASM 3.0;\nbit[2] c = \"02\";", "Q3L006", "02", &[]);

    // Q3L007: unterminated calibration block
    expect_error("OPENQASM 3.0;\ncal { raw", "Q3L007", "cal { raw", &[]);
}

#[test]
fn parser_diagnostic_codes() {
    // Q3P001: unexpected token / unmatched delimiter
    expect_error("OPENQASM 3.0;\nqubit[2 q;", "Q3P001", "q", &["["]);

    // Q3P002: expected `;`
    expect_error("OPENQASM 3.0;\nqubit q\nreset q;", "Q3P002", "reset", &[]);

    // Q3P003: expected identifier
    expect_error("OPENQASM 3.0;\nqubit 123;", "Q3P003", "123", &[]);

    // Q3P004: expected expression / range step
    expect_error("OPENQASM 3.0;\nint x = +;", "Q3P004", "+;", &[]);
    expect_error(
        "OPENQASM 3.0;\nqubit[4] q;\nreset q[0::];",
        "Q3P004",
        "::]",
        &[],
    );

    // Q3P005: expected statement / statement body
    expect_error("OPENQASM 3.0;\nif (true)", "Q3P005", "", &[]);

    // Q3P006: expected include path
    expect_error("OPENQASM 3.0;\ninclude 42;", "Q3P006", "42", &[]);

    // Q3P007: expected classical/scalar/parameter type
    expect_error("OPENQASM 3.0;\nconst x = 1;", "Q3P007", "x", &[]);
    expect_error("OPENQASM 3.0;\narray[123, 2] a;", "Q3P007", "123", &[]);

    // Q3P008: expected supported assignment operator (both branches)
    expect_error("OPENQASM 3.0;\nint x = 1;\nx ~= 1;", "Q3P008", "~=", &[]);
    expect_error(
        "OPENQASM 3.0;\nqubit q;\nrotary[250ns](1.0) q;",
        "Q3P008",
        "(",
        &[],
    );

    // Q3P009: annotation must be followed by a statement
    expect_error("OPENQASM 3.0;\n@orphan", "Q3P009", "", &[]);
    expect_error("OPENQASM 3.1;\n{ @orphan }", "Q3P009", "}", &[]);
}

#[test]
fn include_diagnostic_codes_and_chains() {
    // Q3I002: missing include
    expect_error(
        "OPENQASM 3.0;\ninclude \"missing.inc\";",
        "Q3I002",
        "include \"missing.inc\";",
        &[],
    );

    // Q3I001: include cycle with secondary chain
    let mut cycle_resolver = MemoryIncludeResolver::new();
    cycle_resolver.insert("a.inc", "include \"b.inc\";");
    cycle_resolver.insert("b.inc", "include \"a.inc\";");
    let src = "OPENQASM 3.0;\ninclude \"a.inc\";";
    let out = analyze_with_options(
        "main.qasm",
        src,
        &cycle_resolver,
        &AnalyzeOptions::default(),
    );
    assert!(out.failed());
    let d = out
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("Q3I001"))
        .expect("expected Q3I001");
    assert!(
        d.labels.iter().any(|l| l.style == LabelStyle::Secondary),
        "cycle diagnostic should include secondary include-chain labels: {d:?}"
    );

    // Q3I003: inconsistent contents for same include ID
    struct MutatingResolver(std::cell::Cell<usize>);
    impl qasmkit_common::IncludeResolver for MutatingResolver {
        fn resolve(
            &self,
            path: &str,
            _from: Option<&str>,
        ) -> Result<qasmkit_common::ResolvedInclude, qasmkit_common::IncludeError> {
            let n = self.0.get();
            self.0.set(n + 1);
            Ok(qasmkit_common::ResolvedInclude::new(
                path,
                path,
                if n == 0 { "qubit a;" } else { "qubit b;" },
            ))
        }
    }
    let out = analyze_with_options(
        "main.qasm",
        "OPENQASM 3.0;\ninclude \"flip.inc\";\ninclude \"flip.inc\";",
        &MutatingResolver(std::cell::Cell::new(0)),
        &AnalyzeOptions::default(),
    );
    assert!(out.failed());
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3I003")),
        "expected Q3I003, got {:?}",
        out.diagnostics
    );

    // Q3R001: include depth exceeded with include chain
    let mut deep_resolver = MemoryIncludeResolver::new();
    deep_resolver.insert("l1.inc", "include \"l2.inc\";");
    deep_resolver.insert("l2.inc", "include \"l3.inc\";");
    deep_resolver.insert("l3.inc", "qubit q;");
    let opts = AnalyzeOptions {
        max_include_depth: 2,
        ..Default::default()
    };
    let out = analyze_with_options(
        "main.qasm",
        "OPENQASM 3.0;\ninclude \"l1.inc\";",
        &deep_resolver,
        &opts,
    );
    assert!(out.failed());
    let d = out
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("Q3R001"))
        .expect("expected Q3R001 for include depth");
    assert!(
        d.labels.iter().any(|l| l.style == LabelStyle::Secondary),
        "depth diagnostic should carry include chain: {d:?}"
    );

    // Semantic error inside nested include preserves include chain back to ROOT
    let mut sem_resolver = MemoryIncludeResolver::new();
    sem_resolver.insert("outer.inc", "include \"inner.inc\";");
    sem_resolver.insert("inner.inc", "x undefined_q;");
    let root_src = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\ninclude \"outer.inc\";";
    let out = analyze_with_options(
        "main.qasm",
        root_src,
        &sem_resolver,
        &AnalyzeOptions::default(),
    );
    assert!(out.failed());
    let d = out
        .diagnostics
        .iter()
        .find(|d| d.code.as_deref() == Some("Q3S002"))
        .expect("expected Q3S002 from nested include");
    assert_ne!(d.primary_span().unwrap().source, SourceId::ROOT);
    assert!(
        d.labels
            .iter()
            .any(|l| l.style == LabelStyle::Secondary && l.span.source == SourceId::ROOT),
        "nested semantic diagnostic should point back to root include site: {d:?}"
    );
}

#[test]
fn resource_diagnostic_codes() {
    // Q3R002: literal byte limit
    let mut lit_opts = AnalyzeOptions::default();
    lit_opts.parse.max_literal_bytes = 4;
    expect_error_with_options(
        "OPENQASM 3.0;\nint x = 123456;",
        &lit_opts,
        "Q3R002",
        "123456",
        &[],
    );

    // Q3R001: parser byte limit
    let mut byte_opts = AnalyzeOptions::default();
    byte_opts.parse.max_bytes = 8;
    expect_error_with_options("OPENQASM 3.0;\nqubit q;", &byte_opts, "Q3R001", "", &[]);

    // Q3R001: token limit
    let mut tok_opts = AnalyzeOptions::default();
    tok_opts.parse.max_tokens = 3;
    expect_error_with_options("OPENQASM 3.0;\nqubit q;", &tok_opts, "Q3R001", "", &[]);

    // Q3R001: depth limit
    let mut depth_opts = AnalyzeOptions::default();
    depth_opts.parse.max_depth = 2;
    expect_error_with_options(
        "OPENQASM 3.0;\nint x = (((1)));",
        &depth_opts,
        "Q3R001",
        "(",
        &[],
    );

    // Q3R001: declaration width limit
    let width_opts = AnalyzeOptions {
        max_width: 4,
        ..Default::default()
    };
    expect_error_with_options(
        "OPENQASM 3.0;\nqubit[5] q;",
        &width_opts,
        "Q3R001",
        "q",
        &[],
    );
}

#[test]
fn semantic_scope_type_and_broadcast_codes() {
    // Q3S001: reserved builtin and duplicate declaration (with secondary label)
    expect_error("OPENQASM 3.0;\nint pi = 1;", "Q3S001", "pi", &[]);
    expect_error("OPENQASM 3.0;\nqubit q;\nbit q;", "Q3S001", "q", &["q"]);

    // Q3S002: undefined name across gate call, expression, assignment
    expect_error(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nh missing;",
        "Q3S002",
        "missing",
        &[],
    );
    expect_error("OPENQASM 3.0;\nint x = nope + 1;", "Q3S002", "nope", &[]);

    // Q3S003: scope violations across distinct branches
    expect_error(
        "OPENQASM 3.0;\nif (true) { qubit inner; }",
        "Q3S003",
        "inner",
        &[],
    );
    expect_error(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit g;\ngate bad t { h g; }",
        "Q3S003",
        "g",
        &[],
    );
    expect_error(
        "OPENQASM 3.0;\nint g = 1;\ndef f() { int y = g; }",
        "Q3S003",
        "g",
        &[],
    );
    expect_error("OPENQASM 3.0;\nreturn;", "Q3S003", "return;", &[]);
    expect_error("OPENQASM 3.0;\nbreak;", "Q3S003", "break;", &[]);
    expect_error("OPENQASM 3.0;\ncontinue;", "Q3S003", "continue;", &[]);
    expect_error(
        "OPENQASM 3.0;\ngate bad t { reset t; }",
        "Q3S003",
        "reset t;",
        &[],
    );

    // Q3S004: recursive gate call
    expect_error(
        "OPENQASM 3.0;\ngate recur t { recur t; }",
        "Q3S004",
        "recur",
        &[],
    );

    // Q3S005: missing definite return in non-void subroutine
    expect_error(
        "OPENQASM 3.0;\ndef f(bool b) -> int { if (b) { return 1; } }",
        "Q3S005",
        "f",
        &[],
    );

    // Q3T001: distinct type-error branches
    expect_error("OPENQASM 3.0;\nint x = 1ns;", "Q3T001", "1ns", &[]);
    expect_error("OPENQASM 3.0;\nif (42) { }", "Q3T001", "42", &[]);
    expect_error("OPENQASM 3.0;\nint n = 2;\nqubit[n] q;", "Q3T001", "n", &[]);
    expect_error(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nh(1.0) q;",
        "Q3T001",
        "h(1.0) q;",
        &[],
    );

    // Q3B001: broadcast width mismatch & duplicate qubit in subroutine/delay
    expect_error(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[2] a;\nqubit[3] b;\ncx a, b;",
        "Q3B001",
        "cx a, b;",
        &[],
    );
    expect_error(
        "OPENQASM 3.0;\ndef touch(qubit a, qubit b) { }\nqubit q;\ntouch(q, q);",
        "Q3B001",
        "q",
        &["q"],
    );
    expect_error(
        "OPENQASM 3.0;\nqubit q;\nlet alias = q;\ndelay[10ns] q, alias;",
        "Q3B001",
        "alias",
        &["q"],
    );

    // Q3B002: duplicate qubit in single gate call (with secondary label)
    expect_error(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\ncx q, q;",
        "Q3B002",
        "q",
        &["q"],
    );
}

#[test]
fn ir_conversion_diagnostic_codes() {
    // Q3C001: unsupported construct in IR
    let src_loop =
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nreset q;\nfor int i in [0:1] { x q; }";
    let out = analyze("main.qasm", src_loop);
    let verified = out.verified().expect("valid QASM 3");
    let err = to_ir(verified).expect_err("loops cannot lower to IR");
    assert_diagnostic(&err, src_loop, "Q3C001", "for int i in [0:1]", &[]);

    // Q3C002: uninitialized qubit read/exit with secondary declaration label
    let src_uninit = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nh q;";
    let out = analyze("main.qasm", src_uninit);
    let verified = out.verified().expect("valid QASM 3");
    let err = to_ir(verified).expect_err("uninitialized qubit must fail Q3C002");
    assert_diagnostic(&err, src_uninit, "Q3C002", "h q;", &["q"]);

    // Q3R001: lowering budget exceeded
    let src_ok = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nreset q;\nh q;";
    let out = analyze("main.qasm", src_ok);
    let verified = out.verified().expect("valid QASM 3");
    let err = to_ir_with_options(
        verified,
        &LowerOptions {
            assume_zeroed_qubits: false,
            max_work: 1,
            max_ops: 100,
        },
    )
    .expect_err("max_work=1 must fail Q3R001");
    assert_eq!(err.code.as_deref(), Some("Q3R001"));
}

#[test]
fn max_diagnostics_truncation_and_zero_cap_contract() {
    // Program with 3 independent undefined-name errors
    let src = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nh a;\nh b;\nh c;";
    let full = analyze("main.qasm", src);
    assert!(full.failed());
    assert!(!full.truncated);
    assert!(full.verified().is_none());
    let n = full.diagnostics.len();
    assert_eq!(
        n, 3,
        "expected exactly 3 diagnostics: {:?}",
        full.diagnostics
    );

    // N - 1: truncated = true, len == N - 1
    let mut opts = AnalyzeOptions::default();
    opts.parse.max_diagnostics = n - 1;
    let out_less = analyze_with_options("main.qasm", src, &NoopIncludeResolver, &opts);
    assert!(out_less.failed());
    assert!(out_less.truncated);
    assert!(out_less.verified().is_none());
    assert_eq!(out_less.diagnostics.len(), n - 1);

    // N: not truncated, len == N
    opts.parse.max_diagnostics = n;
    let out_exact = analyze_with_options("main.qasm", src, &NoopIncludeResolver, &opts);
    assert!(out_exact.failed());
    assert!(!out_exact.truncated);
    assert!(out_exact.verified().is_none());
    assert_eq!(out_exact.diagnostics.len(), n);

    // N + 1: not truncated, len == N
    opts.parse.max_diagnostics = n + 1;
    let out_more = analyze_with_options("main.qasm", src, &NoopIncludeResolver, &opts);
    assert!(out_more.failed());
    assert!(!out_more.truncated);
    assert!(out_more.verified().is_none());
    assert_eq!(out_more.diagnostics.len(), n);

    // 0: zero diagnostics emitted, still failed & truncated & unverified
    opts.parse.max_diagnostics = 0;
    let out_zero = analyze_with_options("main.qasm", src, &NoopIncludeResolver, &opts);
    assert!(out_zero.failed());
    assert!(out_zero.truncated);
    assert!(out_zero.verified().is_none());
    assert!(out_zero.diagnostics.is_empty());

    // Valid program with max_diagnostics = 0 still verifies and is not truncated
    let ok_src = "OPENQASM 3.0;\nqubit q;";
    let out_ok = analyze_with_options("main.qasm", ok_src, &NoopIncludeResolver, &opts);
    assert!(!out_ok.failed());
    assert!(!out_ok.truncated);
    assert!(out_ok.verified().is_some());
    assert!(out_ok.diagnostics.is_empty());
}

#[test]
fn parser_recovery_preserves_subsequent_valid_statements() {
    let cases = [
        ("missing_rparen", "OPENQASM 3.0;\nif (true { }\nqubit tail;"),
        ("missing_rbracket", "OPENQASM 3.0;\nqubit[2 a;\nqubit tail;"),
        (
            "missing_rbrace",
            "OPENQASM 3.0;\ngate g a { reset a;\nqubit tail;",
        ),
        ("missing_semicolon", "OPENQASM 3.0;\nqubit a\nqubit tail;"),
        ("missing_comma", "OPENQASM 3.0;\ncx q[0] q[1];\nqubit tail;"),
        (
            "missing_expression",
            "OPENQASM 3.0;\nint x = ;\nqubit tail;",
        ),
    ];

    for (name, src) in cases {
        let parsed = parse(src);
        assert!(parsed.failed, "{name}: expected parse failure");
        assert!(
            !parsed.diagnostics.is_empty(),
            "{name}: expected at least one diagnostic"
        );
        // Verify recovery retained more than just the broken statement (or preserved `tail`).
        let has_tail = parsed.program.stmts.iter().any(|s| {
            matches!(
                &s.kind,
                qasmkit_qasm3::ast::Stmt::Declare { name, .. } if name.text == "tail"
            )
        });
        assert!(
            has_tail,
            "{name}: parser failed to recover trailing `qubit tail;` statement.\nroots={:?}\nstmts={:?}",
            parsed.program.roots, parsed.program.stmts
        );
    }

    // Also verify parse_with_options respects max_diagnostics = 0
    let opts = ParseOptions {
        max_diagnostics: 0,
        ..Default::default()
    };
    let p = parse_with_options("OPENQASM 3.0;\nint x = ;", &opts);
    assert!(p.failed);
    assert!(p.truncated);
    assert!(p.diagnostics.is_empty());
}
