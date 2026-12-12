//! Public-API lexical tests and structural invariants for `qasmkit_qasm2`.

use qasmkit_common::{LineCol, Severity, SourceId, SourceMap, Span, Utf16Position};
use qasmkit_qasm2::diagnostic as diag;
use qasmkit_qasm2::{
    Comment, LexOutput, ParseOptions, TokenKind as K, lex, lex_in_source, lex_with_options,
};

fn sp(source: SourceId, start: usize, end: usize) -> Span {
    Span::new(source, start as u32, end as u32)
}

fn root_sp(start: usize, end: usize) -> Span {
    sp(SourceId::ROOT, start, end)
}

fn token_pairs<'a>(src: &'a str, out: &LexOutput) -> Vec<(K, &'a str)> {
    out.tokens
        .iter()
        .map(|t| (t.kind, &src[t.span.start as usize..t.span.end as usize]))
        .collect()
}

fn diag_codes(out: &LexOutput) -> Vec<&str> {
    out.diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref())
        .collect()
}

/// Verifies global lexical invariants on arbitrary UTF-8 input:
/// - every token, comment, and diagnostic label carries `source_id`;
/// - non-`Eof` tokens, line comments, and `Q2L007` block comments are pairwise
///   disjoint, strictly ordered, aligned to UTF-8 char boundaries, and every
///   uncovered gap consists exclusively of ASCII whitespace (` `, `\t`, `\r`, `\n`);
/// - the stream ends with a single zero-width `Eof` token at `src.len()`.
fn assert_lex_invariants(source_id: SourceId, src: &str, out: &LexOutput) {
    let eof = out.tokens.last().expect("lexer always emits Eof");
    assert_eq!(eof.kind, K::Eof);
    assert_eq!(eof.span, sp(source_id, src.len(), src.len()));

    let mut pieces: Vec<(usize, usize)> = Vec::new();

    for token in &out.tokens[..out.tokens.len() - 1] {
        assert_ne!(token.kind, K::Eof, "unexpected interior Eof");
        assert_eq!(token.span.source, source_id);
        let start = token.span.start as usize;
        let end = token.span.end as usize;
        assert!(start < end, "non-Eof token must be non-empty: {token:?}");
        assert!(end <= src.len());
        assert!(src.is_char_boundary(start) && src.is_char_boundary(end));
        pieces.push((start, end));
    }

    for comment in &out.comments {
        assert_eq!(comment.span.source, source_id);
        let start = comment.span.start as usize;
        let end = comment.span.end as usize;
        assert!(src.is_char_boundary(start) && src.is_char_boundary(end));
        assert_eq!(&src[start..end], comment.text);
        pieces.push((start, end));
    }

    for d in &out.diagnostics {
        for label in &d.labels {
            assert_eq!(label.span.source, source_id);
            let start = label.span.start as usize;
            let end = label.span.end as usize;
            assert!(start <= end && end <= src.len());
            assert!(src.is_char_boundary(start) && src.is_char_boundary(end));
        }
        if d.code.as_deref() == Some(diag::Q2L007) {
            let span = d.primary_span().expect("Q2L007 carries a primary span");
            pieces.push((span.start as usize, span.end as usize));
        }
    }

    pieces.sort_unstable();
    let mut cursor = 0usize;
    for (start, end) in pieces {
        assert!(
            start >= cursor,
            "overlapping lexical ranges at byte {start} < {cursor} for {src:?}"
        );
        let gap = &src.as_bytes()[cursor..start];
        assert!(
            gap.iter()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')),
            "non-whitespace bytes {:?} dropped between {cursor} and {start} for {src:?}",
            &src[cursor..start]
        );
        cursor = end;
    }
    let tail = &src.as_bytes()[cursor..];
    assert!(
        tail.iter()
            .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')),
        "non-whitespace trailing bytes {:?} dropped for {src:?}",
        &src[cursor..]
    );
}

fn assert_strict_only_adds_policy_diagnostics(src: &str) {
    let relaxed = lex_with_options(src, &ParseOptions::relaxed());
    let strict = lex_with_options(src, &ParseOptions::strict());
    assert_lex_invariants(SourceId::ROOT, src, &relaxed);
    assert_lex_invariants(SourceId::ROOT, src, &strict);
    assert_eq!(relaxed.tokens, strict.tokens);
    assert_eq!(relaxed.comments, strict.comments);
    let filtered: Vec<_> = strict
        .diagnostics
        .into_iter()
        .filter(|d| !matches!(d.code.as_deref(), Some(diag::Q2L003 | diag::Q2L005)))
        .collect();
    assert_eq!(relaxed.diagnostics, filtered);
}

#[test]
fn pathological_formatting_with_tight_comments_and_multiline_statements() {
    let src = "\
OPENQASM 2.0//ver\n\
;\n\
qreg\n\
  q[\n\
  2//size\n\
];\n\
creg c[2];\n\
U(//a\n\
pi/2,//b\n\
0,//c\n\
-pi//d\n\
)q[0],q[1];\n\
measure q[0]//m\n\
->c[0];\n\
if(c==1)CX q[0],q[1];";

    let out = lex_with_options(src, &ParseOptions::strict());
    assert!(!out.has_errors(), "{:?}", out.diagnostics);
    assert!(out.diagnostics.is_empty());
    assert_lex_invariants(SourceId::ROOT, src, &out);

    assert_eq!(
        token_pairs(src, &out),
        vec![
            (K::KwOpenQasm, "OPENQASM"),
            (K::Real, "2.0"),
            (K::Semi, ";"),
            (K::KwQReg, "qreg"),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "2"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::KwCReg, "creg"),
            (K::Ident, "c"),
            (K::LBracket, "["),
            (K::Integer, "2"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::KwU, "U"),
            (K::LParen, "("),
            (K::KwPi, "pi"),
            (K::Slash, "/"),
            (K::Integer, "2"),
            (K::Comma, ","),
            (K::Integer, "0"),
            (K::Comma, ","),
            (K::Minus, "-"),
            (K::KwPi, "pi"),
            (K::RParen, ")"),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "0"),
            (K::RBracket, "]"),
            (K::Comma, ","),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "1"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::KwMeasure, "measure"),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "0"),
            (K::RBracket, "]"),
            (K::Arrow, "->"),
            (K::Ident, "c"),
            (K::LBracket, "["),
            (K::Integer, "0"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::KwIf, "if"),
            (K::LParen, "("),
            (K::Ident, "c"),
            (K::EqEq, "=="),
            (K::Integer, "1"),
            (K::RParen, ")"),
            (K::KwCx, "CX"),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "0"),
            (K::RBracket, "]"),
            (K::Comma, ","),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "1"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::Eof, ""),
        ]
    );

    let expected_comments: Vec<Comment> = ["//ver", "//size", "//a", "//b", "//c", "//d", "//m"]
        .into_iter()
        .map(|text| {
            let start = src.find(text).unwrap();
            Comment {
                text: text.to_owned(),
                span: root_sp(start, start + text.len()),
            }
        })
        .collect();
    assert_eq!(out.comments, expected_comments);
}

#[test]
fn float_literal_matrix_and_strict_exponent_policy() {
    let with_decimal = [
        "0.0",
        "00.25",
        "00.",
        ".00",
        "2.5e-01",
        "2.5E+01",
        ".025e1",
        ".025E-0",
        "10.e00",
        "0.0e+000",
        "1234567890.0987654321e+999999",
    ];
    for lit in with_decimal {
        let relaxed = lex(lit);
        let strict = lex_with_options(lit, &ParseOptions::strict());
        assert_eq!(
            token_pairs(lit, &relaxed),
            vec![(K::Real, lit), (K::Eof, "")]
        );
        assert_eq!(relaxed, strict, "unexpected strict diff for `{lit}`");
        assert!(
            strict.diagnostics.is_empty(),
            "unexpected error for `{lit}`"
        );
    }

    let without_decimal = [
        ("0e0", "0.0e0"),
        ("0e1", "0.0e1"),
        ("00e0", "00.0e0"),
        ("01e2", "01.0e2"),
        ("25e-2", "25.0e-2"),
        ("25E+02", "25.0E+02"),
        ("9e999999", "9.0e999999"),
    ];
    for (lit, suggestion) in without_decimal {
        let relaxed = lex(lit);
        let strict = lex_with_options(lit, &ParseOptions::strict());
        assert_eq!(
            token_pairs(lit, &relaxed),
            vec![(K::Real, lit), (K::Eof, "")]
        );
        assert_eq!(relaxed.tokens, strict.tokens);
        assert!(relaxed.diagnostics.is_empty());
        assert_eq!(diag_codes(&strict), vec![diag::Q2L003]);
        assert_eq!(
            strict.diagnostics[0].primary_span(),
            Some(root_sp(0, lit.len()))
        );
        assert_eq!(
            strict.diagnostics[0].notes,
            vec![format!("write `{suggestion}` instead")]
        );
    }

    // Arbitrarily wide integer literals must remain intact for downstream bigint handling.
    let huge_int = "999999999999999999999999999999999999999999";
    let out = lex_with_options(huge_int, &ParseOptions::strict());
    assert_eq!(
        token_pairs(huge_int, &out),
        vec![(K::Integer, huge_int), (K::Eof, "")]
    );
    assert!(out.diagnostics.is_empty());
}

#[test]
fn non_ascii_sequences_bom_and_utf8_spans() {
    type TokenSpan<'a> = (K, &'a str, usize, usize);
    type NonAsciiCase<'a> = (&'a str, &'a [TokenSpan<'a>], &'a [(usize, usize)]);
    let cases: &[NonAsciiCase<'_>] = &[
        (
            "qreÿ;",
            &[
                (K::Ident, "qre", 0, 3),
                (K::Unknown, "ÿ", 3, 5),
                (K::Semi, ";", 5, 6),
                (K::Eof, "", 6, 6),
            ],
            &[(3, 5)],
        ),
        (
            "qreÿ😀;",
            &[
                (K::Ident, "qre", 0, 3),
                (K::Unknown, "ÿ😀", 3, 9),
                (K::Semi, ";", 9, 10),
                (K::Eof, "", 10, 10),
            ],
            &[(3, 9)],
        ),
        (
            ".ÿ;",
            &[
                (K::Unknown, ".ÿ", 0, 3),
                (K::Semi, ";", 3, 4),
                (K::Eof, "", 4, 4),
            ],
            &[(0, 3)],
        ),
        (
            ".ÿ.5;",
            &[
                (K::Unknown, ".ÿ", 0, 3),
                (K::Real, ".5", 3, 5),
                (K::Semi, ";", 5, 6),
                (K::Eof, "", 6, 6),
            ],
            &[(0, 3)],
        ),
        (
            "gate g 𐐷 a;",
            &[
                (K::KwGate, "gate", 0, 4),
                (K::Ident, "g", 5, 6),
                (K::Unknown, "𐐷", 7, 11),
                (K::Ident, "a", 12, 13),
                (K::Semi, ";", 13, 14),
                (K::Eof, "", 14, 14),
            ],
            &[(7, 11)],
        ),
        (
            "\u{FEFF}OPENQASM 2.0;",
            &[
                (K::Unknown, "\u{FEFF}", 0, 3),
                (K::KwOpenQasm, "OPENQASM", 3, 11),
                (K::Real, "2.0", 12, 15),
                (K::Semi, ";", 15, 16),
                (K::Eof, "", 16, 16),
            ],
            &[(0, 3)],
        ),
    ];

    for &(src, expected_tokens, expected_diag_spans) in cases {
        let out = lex_with_options(src, &ParseOptions::strict());
        assert_lex_invariants(SourceId::ROOT, src, &out);
        let actual: Vec<(K, &str, usize, usize)> = out
            .tokens
            .iter()
            .map(|t| {
                let s = t.span.start as usize;
                let e = t.span.end as usize;
                (t.kind, &src[s..e], s, e)
            })
            .collect();
        assert_eq!(actual, expected_tokens, "input: {src:?}");
        assert_eq!(
            diag_codes(&out),
            vec![diag::Q2L008; expected_diag_spans.len()]
        );
        let diag_spans: Vec<(usize, usize)> = out
            .diagnostics
            .iter()
            .map(|d| {
                let span = d.primary_span().unwrap();
                (span.start as usize, span.end as usize)
            })
            .collect();
        assert_eq!(diag_spans, expected_diag_spans, "input: {src:?}");
    }

    // UTF-8 inside comments and double-quoted strings is accepted verbatim.
    let utf8_ok = "// 量子门 😀\ninclude \"路径/量子_😀.inc\";";
    let out = lex_with_options(utf8_ok, &ParseOptions::strict());
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.comments[0].text, "// 量子门 😀");
    assert_eq!(
        token_pairs(utf8_ok, &out)[1],
        (K::String, "\"路径/量子_😀.inc\"")
    );
    assert_lex_invariants(SourceId::ROOT, utf8_ok, &out);
}

#[test]
fn bad_exponents_leading_zeros_and_keyword_case_sensitivity() {
    let expr = "U(1e, 2.0e+, 3E-) q[0];";
    let out = lex_with_options(expr, &ParseOptions::strict());
    assert_lex_invariants(SourceId::ROOT, expr, &out);
    assert_eq!(
        token_pairs(expr, &out),
        vec![
            (K::KwU, "U"),
            (K::LParen, "("),
            (K::Real, "1e"),
            (K::Comma, ","),
            (K::Real, "2.0e+"),
            (K::Comma, ","),
            (K::Real, "3E-"),
            (K::RParen, ")"),
            (K::Ident, "q"),
            (K::LBracket, "["),
            (K::Integer, "0"),
            (K::RBracket, "]"),
            (K::Semi, ";"),
            (K::Eof, ""),
        ]
    );
    assert_eq!(diag_codes(&out), vec![diag::Q2L004; 3]);
    assert_eq!(out.diagnostics[0].primary_span(), Some(root_sp(2, 4)));
    assert_eq!(out.diagnostics[1].primary_span(), Some(root_sp(6, 11)));
    assert_eq!(out.diagnostics[2].primary_span(), Some(root_sp(13, 16)));

    let expr_ops = "U(1.5e+pi, 2e*3, 4e;) q[0];";
    let ops_out = lex_with_options(expr_ops, &ParseOptions::strict());
    assert_eq!(
        token_pairs(expr_ops, &ops_out)[..12],
        [
            (K::KwU, "U"),
            (K::LParen, "("),
            (K::Real, "1.5e+"),
            (K::KwPi, "pi"),
            (K::Comma, ","),
            (K::Real, "2e"),
            (K::Star, "*"),
            (K::Integer, "3"),
            (K::Comma, ","),
            (K::Real, "4e"),
            (K::Semi, ";"),
            (K::RParen, ")"),
        ]
    );
    assert_eq!(diag_codes(&ops_out), vec![diag::Q2L004; 3]);

    // Lowercase counterparts of uppercase keywords are regular identifiers.
    for ident in ["openqasm", "u", "cx", "id"] {
        let r = lex_with_options(ident, &ParseOptions::strict());
        assert_eq!(
            token_pairs(ident, &r),
            vec![(K::Ident, ident), (K::Eof, "")]
        );
        assert!(
            r.diagnostics.is_empty(),
            "`{ident}` should be a valid identifier"
        );
    }

    // Wrongly capitalized keywords and underscore-prefixed names trigger Q2L001.
    let invalid_idents = [
        "OpenQasm", "Include", "INCLUDE", "Qreg", "Creg", "Gate", "Opaque", "Measure", "Reset",
        "Barrier", "If", "PI", "Pi", "Sin", "Cos", "Tan", "Exp", "Ln", "Sqrt", "Q", "_", "_0",
        "_123", "_q",
    ];
    for ident in invalid_idents {
        let r = lex_with_options(ident, &ParseOptions::strict());
        assert_eq!(
            token_pairs(ident, &r),
            vec![(K::Ident, ident), (K::Eof, "")]
        );
        assert_eq!(diag_codes(&r), vec![diag::Q2L001], "input: `{ident}`");
        assert_eq!(
            r.diagnostics[0].primary_span(),
            Some(root_sp(0, ident.len()))
        );
    }

    let zeros = "qreg q[00]; if (c == 0) if (c == 007) x q[0];";
    let z_out = lex_with_options(zeros, &ParseOptions::strict());
    assert_eq!(diag_codes(&z_out), vec![diag::Q2L002, diag::Q2L002]);
    assert_eq!(z_out.diagnostics[0].primary_span(), Some(root_sp(7, 9)));
    assert_eq!(z_out.diagnostics[1].primary_span(), Some(root_sp(33, 36)));
}

#[test]
fn string_literals_termination_quotes_and_recovery() {
    for (src, str_end, has_next_line) in [
        ("include 'unterminated\nqreg q[1];", 21, true),
        ("include 'unterminated\r\nqreg q[1];", 21, true),
        ("include 'unterminated", 21, false),
    ] {
        let strict = lex_with_options(src, &ParseOptions::strict());
        let relaxed = lex(src);
        assert_lex_invariants(SourceId::ROOT, src, &strict);
        assert_eq!(strict.tokens, relaxed.tokens);
        assert_eq!(strict.tokens[1].kind, K::String);
        assert_eq!(strict.tokens[1].span, root_sp(8, str_end));
        assert_eq!(diag_codes(&relaxed), vec![diag::Q2L006]);
        assert_eq!(diag_codes(&strict), vec![diag::Q2L005, diag::Q2L006]);
        assert_eq!(
            strict.diagnostics[0].primary_span(),
            Some(root_sp(8, str_end))
        );
        assert_eq!(
            strict.diagnostics[1].primary_span(),
            Some(root_sp(8, str_end))
        );
        if has_next_line {
            assert_eq!(
                token_pairs(src, &strict)[2..],
                [
                    (K::KwQReg, "qreg"),
                    (K::Ident, "q"),
                    (K::LBracket, "["),
                    (K::Integer, "1"),
                    (K::RBracket, "]"),
                    (K::Semi, ";"),
                    (K::Eof, ""),
                ]
            );
        }
    }

    // Lone CR terminates an open string right before `\r`.
    let lone_cr = "include \"a\rb\";";
    let cr_out = lex(lone_cr);
    assert_lex_invariants(SourceId::ROOT, lone_cr, &cr_out);
    assert_eq!(
        token_pairs(lone_cr, &cr_out),
        vec![
            (K::KwInclude, "include"),
            (K::String, "\"a"),
            (K::Ident, "b"),
            (K::String, "\";"),
            (K::Eof, ""),
        ]
    );
    assert_eq!(diag_codes(&cr_out), vec![diag::Q2L006, diag::Q2L006]);

    // Backslash does not escape a newline in OpenQASM 2 strings.
    let bs_nl = "\"abc\\\nqreg q[0];";
    let bs_out = lex_with_options(bs_nl, &ParseOptions::strict());
    assert_eq!(token_pairs(bs_nl, &bs_out)[0], (K::String, "\"abc\\"));
    assert_eq!(token_pairs(bs_nl, &bs_out)[1], (K::KwQReg, "qreg"));
    assert_eq!(diag_codes(&bs_out), vec![diag::Q2L006]);

    // Empty strings, nested opposing quotes, and adjacent strings.
    let misc = "\"\" '' \"'a.inc'\" '\"b.inc\"' \"x\"\"y\"";
    assert_strict_only_adds_policy_diagnostics(misc);
    let misc_relaxed = lex(misc);
    assert!(misc_relaxed.diagnostics.is_empty());
    assert_eq!(
        token_pairs(misc, &misc_relaxed),
        vec![
            (K::String, "\"\""),
            (K::String, "''"),
            (K::String, "\"'a.inc'\""),
            (K::String, "'\"b.inc\"'"),
            (K::String, "\"x\""),
            (K::String, "\"y\""),
            (K::Eof, ""),
        ]
    );
    let misc_strict = lex_with_options(misc, &ParseOptions::strict());
    assert_eq!(diag_codes(&misc_strict), vec![diag::Q2L005, diag::Q2L005]);
}

#[test]
fn equals_dot_arrow_and_comment_delimiter_boundaries() {
    let src = "= == === != !== =! . .. ... .5 5. ..5 .5. 0.. .0. ..0 1.2.3 ---> --> ->=;";
    let out = lex_with_options(src, &ParseOptions::strict());
    assert_lex_invariants(SourceId::ROOT, src, &out);
    assert_eq!(
        token_pairs(src, &out),
        vec![
            (K::Unknown, "="),
            (K::EqEq, "=="),
            (K::EqEq, "=="),
            (K::Unknown, "="),
            (K::Unknown, "!="),
            (K::Unknown, "!"),
            (K::EqEq, "=="),
            (K::Unknown, "=!"),
            (K::Unknown, "."),
            (K::Unknown, ".."),
            (K::Unknown, "..."),
            (K::Real, ".5"),
            (K::Real, "5."),
            (K::Unknown, "."),
            (K::Real, ".5"),
            (K::Real, ".5"),
            (K::Unknown, "."),
            (K::Real, "0."),
            (K::Unknown, "."),
            (K::Real, ".0"),
            (K::Unknown, "."),
            (K::Unknown, "."),
            (K::Real, ".0"),
            (K::Real, "1.2"),
            (K::Real, ".3"),
            (K::Minus, "-"),
            (K::Minus, "-"),
            (K::Arrow, "->"),
            (K::Minus, "-"),
            (K::Arrow, "->"),
            (K::Arrow, "->"),
            (K::Unknown, "="),
            (K::Semi, ";"),
            (K::Eof, ""),
        ]
    );
    let unknown_spans: Vec<Span> = out
        .tokens
        .iter()
        .filter(|t| t.kind == K::Unknown)
        .map(|t| t.span)
        .collect();
    assert_eq!(diag_codes(&out), vec![diag::Q2L008; unknown_spans.len()]);
    let diag_spans: Vec<Span> = out
        .diagnostics
        .iter()
        .map(|d| d.primary_span().unwrap())
        .collect();
    assert_eq!(diag_spans, unknown_spans);

    // Block comment edge cases: empty `/**/`, overlapping `/*/`, non-nesting, and `//*`.
    let empty_block = lex("/**/qreg");
    assert_eq!(
        token_pairs("/**/qreg", &empty_block),
        vec![(K::KwQReg, "qreg"), (K::Eof, "")]
    );
    assert_eq!(diag_codes(&empty_block), vec![diag::Q2L007]);
    assert_eq!(
        empty_block.diagnostics[0].primary_span(),
        Some(root_sp(0, 4))
    );
    assert_eq!(empty_block.diagnostics[0].notes.len(), 1);

    let overlap_block = lex("/*/");
    assert_eq!(token_pairs("/*/", &overlap_block), vec![(K::Eof, "")]);
    assert_eq!(diag_codes(&overlap_block), vec![diag::Q2L007]);
    assert_eq!(
        overlap_block.diagnostics[0].primary_span(),
        Some(root_sp(0, 3))
    );
    assert_eq!(overlap_block.diagnostics[0].notes.len(), 2);

    let nested_block = lex("/* outer /* inner */ qreg");
    assert_eq!(
        token_pairs("/* outer /* inner */ qreg", &nested_block),
        vec![(K::KwQReg, "qreg"), (K::Eof, "")]
    );
    assert_eq!(diag_codes(&nested_block), vec![diag::Q2L007]);

    let line_vs_block = lex("//*not block\n/* // not line */ qreg");
    assert_eq!(line_vs_block.comments.len(), 1);
    assert_eq!(line_vs_block.comments[0].text, "//*not block");
    assert_eq!(
        token_pairs("//*not block\n/* // not line */ qreg", &line_vs_block),
        vec![(K::KwQReg, "qreg"), (K::Eof, "")]
    );
    assert_eq!(diag_codes(&line_vs_block), vec![diag::Q2L007]);
}

#[test]
fn whitespace_and_comment_only_matrix() {
    for ws in ["", " ", "\t", "\r", "\n", "\r\n", " \t\r\n \t"] {
        let out = lex_with_options(ws, &ParseOptions::strict());
        assert_eq!(out.tokens.len(), 1, "ws: {ws:?}");
        assert_eq!(out.tokens[0].kind, K::Eof);
        assert_eq!(out.tokens[0].span, root_sp(ws.len(), ws.len()));
        assert!(out.comments.is_empty());
        assert!(out.diagnostics.is_empty());
    }

    // Only ASCII space, tab, CR, and LF are whitespace in OpenQASM 2.
    for non_ws in ["\u{000B}", "\u{000C}", "\u{00A0}", "\u{2003}"] {
        let out = lex_with_options(non_ws, &ParseOptions::strict());
        assert_eq!(
            token_pairs(non_ws, &out),
            vec![(K::Unknown, non_ws), (K::Eof, "")]
        );
        assert_eq!(diag_codes(&out), vec![diag::Q2L008]);
    }

    type TextSpan<'a> = (&'a str, usize, usize);
    let comment_cases: &[(&str, &[TextSpan<'_>])] = &[
        ("//", &[("//", 0, 2)]),
        ("////", &[("////", 0, 4)]),
        ("// hi", &[("// hi", 0, 5)]),
        ("// hi\r", &[("// hi", 0, 5)]),
        ("// hi\n", &[("// hi", 0, 5)]),
        ("// hi\r\n", &[("// hi", 0, 5)]),
        ("// hi\n   \t", &[("// hi", 0, 5)]),
        ("// hi\r\n\t  ", &[("// hi", 0, 5)]),
        (
            "  \t// hi\r\n//// second",
            &[("// hi", 3, 8), ("//// second", 10, 21)],
        ),
    ];
    for &(src, expected) in comment_cases {
        let out = lex_with_options(src, &ParseOptions::strict());
        assert_lex_invariants(SourceId::ROOT, src, &out);
        assert_eq!(token_pairs(src, &out), vec![(K::Eof, "")]);
        assert!(out.diagnostics.is_empty());
        let actual: Vec<(&str, usize, usize)> = out
            .comments
            .iter()
            .map(|c| (c.text.as_str(), c.span.start as usize, c.span.end as usize))
            .collect();
        assert_eq!(actual, expected, "input: {src:?}");
    }
}

#[test]
fn bare_cr_lf_and_crlf_terminate_line_comments_and_align_positions() {
    for eol in ["\n", "\r\n", "\r"] {
        let src = format!("OPENQASM 2.0;{eol}// note{eol}qreg q[1];");
        let mut map = SourceMap::new();
        let id = map.add_file("eol.qasm", &src).unwrap();
        let out = lex_in_source(id, &src, &ParseOptions::strict());
        assert!(out.diagnostics.is_empty(), "eol: {eol:?}");
        assert_lex_invariants(id, &src, &out);
        assert_eq!(
            token_pairs(&src, &out),
            vec![
                (K::KwOpenQasm, "OPENQASM"),
                (K::Real, "2.0"),
                (K::Semi, ";"),
                (K::KwQReg, "qreg"),
                (K::Ident, "q"),
                (K::LBracket, "["),
                (K::Integer, "1"),
                (K::RBracket, "]"),
                (K::Semi, ";"),
                (K::Eof, ""),
            ]
        );
        assert_eq!(out.comments.len(), 1);
        assert_eq!(out.comments[0].text, "// note");
        assert_eq!(map.line_text_of(id, 1), Some("// note"));
        assert_eq!(
            map.line_col(out.comments[0].span),
            Some(LineCol { line: 2, column: 1 })
        );
        assert_eq!(
            map.line_col(out.tokens[3].span),
            Some(LineCol { line: 3, column: 1 })
        );
        assert_eq!(
            map.utf16_position(out.tokens[3].span),
            Some(Utf16Position {
                line: 2,
                character: 0
            })
        );
    }
}

trait SourceMapTestExt {
    fn line_text_of(&self, id: SourceId, line: usize) -> Option<&str>;
}

impl SourceMapTestExt for SourceMap {
    fn line_text_of(&self, id: SourceId, line: usize) -> Option<&str> {
        self.get(id)?.line_text(line)
    }
}

#[test]
fn numeric_separators_and_radix_prefix_matrix() {
    let literals = [
        "1__2",
        "1_000_000",
        "1_",
        "1.0__2",
        "1._2",
        ".5_0",
        "1e1__2",
        "1e+1_2",
        "1e_2",
        "1_0.2_0e-3_0",
        "0B_1",
        "0b_1010",
        "0X_A",
        "0x_dead_beef",
        "0O_7",
        "0o_755",
        "0x",
        "0b",
        "0o",
    ];
    let src = format!("{};", literals.join(","));
    let out = lex_with_options(&src, &ParseOptions::strict());
    assert_lex_invariants(SourceId::ROOT, &src, &out);

    let mut expected = Vec::new();
    for (i, &lit) in literals.iter().enumerate() {
        expected.push((K::Unknown, lit));
        expected.push(if i + 1 < literals.len() {
            (K::Comma, ",")
        } else {
            (K::Semi, ";")
        });
    }
    expected.push((K::Eof, ""));
    assert_eq!(token_pairs(&src, &out), expected);
    assert_eq!(diag_codes(&out), vec![diag::Q2L008; literals.len()]);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.notes.iter().any(|n| n.contains("OpenQASM 3")))
    );
}

#[test]
fn multibyte_block_comments_and_four_slash_line_comment() {
    let src = "//// 注释\n/* 量子 😀 */ qreg /* 未闭合 ⚛";
    let out = lex_with_options(src, &ParseOptions::strict());
    assert_lex_invariants(SourceId::ROOT, src, &out);

    assert_eq!(out.comments.len(), 1);
    assert_eq!(out.comments[0].text, "//// 注释");
    assert_eq!(out.comments[0].span, root_sp(0, "//// 注释".len()));
    assert_eq!(
        token_pairs(src, &out),
        vec![(K::KwQReg, "qreg"), (K::Eof, "")]
    );
    assert_eq!(diag_codes(&out), vec![diag::Q2L007, diag::Q2L007]);

    let first = "/* 量子 😀 */";
    let first_start = src.find(first).unwrap();
    assert_eq!(
        out.diagnostics[0].primary_span(),
        Some(root_sp(first_start, first_start + first.len()))
    );
    assert_eq!(out.diagnostics[0].notes.len(), 1);

    let second = "/* 未闭合 ⚛";
    let second_start = src.find(second).unwrap();
    assert_eq!(
        out.diagnostics[1].primary_span(),
        Some(root_sp(second_start, src.len()))
    );
    assert_eq!(out.diagnostics[1].notes.len(), 2);
}

#[test]
fn lex_in_source_integrates_with_source_map_on_unicode_and_errors() {
    let src = concat!(
        "// 量子门 😀\r\n",
        "include 'q.inc';\r\n",
        "/* 块 */ BadId ÿ😀 25e-2;\r\n",
        "measure q[0] -> c[0];\r\n",
    );
    let mut map = SourceMap::new();
    let _first = map.add_file("other.qasm", "OPENQASM 2.0;").unwrap();
    let id = map.add_file("circuit.qasm", src).unwrap();
    assert_eq!(id, SourceId::new(1));

    let out = lex_in_source(id, src, &ParseOptions::strict());
    assert!(out.has_errors());
    assert_lex_invariants(id, src, &out);
    assert_eq!(
        diag_codes(&out),
        vec![
            diag::Q2L005,
            diag::Q2L007,
            diag::Q2L001,
            diag::Q2L008,
            diag::Q2L003,
        ]
    );

    // Emoji '😀' is 1 Unicode scalar column, 2 UTF-16 code units.
    let exp_span = out.diagnostics[4].primary_span().unwrap();
    assert_eq!(map.slice(exp_span), Some("25e-2"));
    assert_eq!(
        map.line_col(exp_span),
        Some(LineCol {
            line: 3,
            column: 18
        })
    );
    assert_eq!(
        map.utf16_position(exp_span),
        Some(Utf16Position {
            line: 2,
            character: 18
        })
    );

    // Statement following lexical errors starts cleanly at line 4, column 1.
    let measure = out.tokens.iter().find(|t| t.kind == K::KwMeasure).unwrap();
    assert_eq!(
        map.line_col(measure.span),
        Some(LineCol { line: 4, column: 1 })
    );
    assert_eq!(
        map.utf16_position(measure.span),
        Some(Utf16Position {
            line: 3,
            character: 0
        })
    );

    let rendered = out.diagnostics[4].render(&map);
    assert!(rendered.contains("error[Q2L003]:"));
    assert!(rendered.contains("--> circuit.qasm:3:18"));
    assert!(!rendered.contains('\u{1b}'));
}

#[test]
fn strict_lex_options_are_independent() {
    let src = "include 'qelib1.inc';\nU(25e-2, 0, 0) q[0];\n";
    let strict = lex_with_options(src, &ParseOptions::strict());
    let allow_exp = lex_with_options(
        src,
        &ParseOptions::strict().with_allow_exponent_without_decimal(true),
    );
    let allow_quote = lex_with_options(
        src,
        &ParseOptions::strict().with_allow_single_quoted_include(true),
    );
    let allow_both = lex_with_options(
        src,
        &ParseOptions::strict()
            .with_allow_exponent_without_decimal(true)
            .with_allow_single_quoted_include(true),
    );
    let parser_only_relaxed = lex_with_options(
        src,
        &ParseOptions::strict()
            .with_allow_missing_version(true)
            .with_allow_integer_version(true)
            .with_allow_empty_program(true)
            .with_allow_empty_statements(true)
            .with_allow_trailing_commas(true)
            .with_allow_unary_plus(true)
            .with_allow_empty_barrier(true),
    );
    let relaxed = lex(src);

    assert_eq!(diag_codes(&strict), vec![diag::Q2L005, diag::Q2L003]);
    assert_eq!(diag_codes(&allow_exp), vec![diag::Q2L005]);
    assert_eq!(diag_codes(&allow_quote), vec![diag::Q2L003]);
    assert!(allow_both.diagnostics.is_empty());
    assert_eq!(parser_only_relaxed.diagnostics, strict.diagnostics);
    assert!(relaxed.diagnostics.is_empty());

    for out in [
        &allow_exp,
        &allow_quote,
        &allow_both,
        &parser_only_relaxed,
        &relaxed,
    ] {
        assert_eq!(out.tokens, strict.tokens);
        assert_eq!(out.comments, strict.comments);
    }
}

/// Pins the M1 tokenization contract for digits immediately followed by an
/// identifier. Unlike Qiskit's lexer (`word_boundary`), QasmKit keeps the
/// numeric literal and trailing identifier separate during lexing and rejects
/// them in the parser with `Q2P009` (see `tests/parser.rs`).
#[test]
fn number_identifier_adjacency_splits_tokens() {
    let cases = [
        ("OPENQASM 2a;", K::Integer, "2"),
        ("OPENQASM 2.0a;", K::Real, "2.0"),
        ("OPENQASM .5a;", K::Real, ".5"),
        ("OPENQASM 0.2e1a;", K::Real, "0.2e1"),
        ("qreg q[2a];", K::Integer, "2"),
        ("U(2.0a, 0, 0) q[0];", K::Real, "2.0"),
    ];
    for (src, num_kind, num_text) in cases {
        for options in [ParseOptions::relaxed(), ParseOptions::strict()] {
            let out = lex_with_options(src, &options);
            assert!(out.diagnostics.is_empty(), "input: {src}");
            let pairs = token_pairs(src, &out);
            assert!(
                pairs
                    .windows(2)
                    .any(|w| w == [(num_kind, num_text), (K::Ident, "a")]),
                "expected ({num_kind:?}, {num_text:?}) followed by `a` in {pairs:?}"
            );
        }
    }
}

#[test]
fn realistic_programs_lex_cleanly_in_strict_mode() {
    let bell = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
";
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
    for program in [bell, teleport, qft3] {
        let out = lex_with_options(program, &ParseOptions::strict());
        assert!(!out.has_errors(), "{:?}", out.diagnostics);
        assert!(
            out.diagnostics
                .iter()
                .all(|d| d.severity != Severity::Error)
        );
        assert_lex_invariants(SourceId::ROOT, program, &out);
    }
}

#[test]
fn token_kind_metadata_is_consistent() {
    let keywords = [
        ("OPENQASM", K::KwOpenQasm),
        ("include", K::KwInclude),
        ("qreg", K::KwQReg),
        ("creg", K::KwCReg),
        ("gate", K::KwGate),
        ("opaque", K::KwOpaque),
        ("U", K::KwU),
        ("CX", K::KwCx),
        ("measure", K::KwMeasure),
        ("reset", K::KwReset),
        ("barrier", K::KwBarrier),
        ("if", K::KwIf),
        ("pi", K::KwPi),
        ("sin", K::KwSin),
        ("cos", K::KwCos),
        ("tan", K::KwTan),
        ("exp", K::KwExp),
        ("ln", K::KwLn),
        ("sqrt", K::KwSqrt),
    ];
    for (spelling, kind) in keywords {
        assert_eq!(K::keyword(spelling), Some(kind));
        assert!(kind.is_keyword());
        assert_eq!(kind.describe(), format!("`{spelling}`"));
        assert_eq!(kind.to_string(), kind.describe());
    }

    let non_keywords = [
        K::Semi,
        K::Comma,
        K::LParen,
        K::RParen,
        K::LBracket,
        K::RBracket,
        K::LBrace,
        K::RBrace,
        K::Arrow,
        K::EqEq,
        K::Plus,
        K::Minus,
        K::Star,
        K::Slash,
        K::Caret,
        K::Ident,
        K::Integer,
        K::Real,
        K::String,
        K::Unknown,
        K::Eof,
    ];
    for kind in non_keywords {
        assert!(!kind.is_keyword());
        assert!(!kind.describe().is_empty());
        assert_eq!(kind.to_string(), kind.describe());
    }
}

#[test]
fn dense_boundary_alphabet_preserves_partition_and_strict_subset() {
    let alphabet = [
        "0", "1", "e", "E", "x", "b", "o", "_", ".", "=", "!", "-", ">", "+", "*", "/", "'", "\"",
        "\\", " ", "\t", "\r", "\n", ";", "a", "A", "ÿ", "中", "😀",
    ];
    let mut state: u64 = 0xD1B5_4A32_D192_ED03;
    for len in [0usize, 1, 2, 3, 8, 32, 128] {
        for _ in 0..80 {
            let mut src = String::new();
            for _ in 0..len {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                src.push_str(alphabet[(state as usize) % alphabet.len()]);
            }
            assert_strict_only_adds_policy_diagnostics(&src);
        }
    }
}
