use super::*;

fn tokens(source: &str) -> Vec<(&str, TokenKind)> {
    let output = lex(source);
    assert!(!output.failed, "{:?}", output.diagnostics);
    output
        .tokens
        .into_iter()
        .filter(|t| !t.is_trivia())
        .map(|t| (&source[t.span.byte_range()], t.kind))
        .collect()
}

#[test]
fn version_and_suffix_rules() {
    assert_eq!(
        tokens("switch case default 2 ms 2 im 2\tim"),
        [
            ("switch", Identifier),
            ("case", Identifier),
            ("default", Identifier),
            ("2", Integer),
            ("ms", Identifier),
            ("2 im", Imaginary),
            ("2", Integer),
            ("im", Keyword)
        ]
    );
    assert_eq!(
        &tokens("// π\r\nOPENQASM 3.1; switch 2\tms 2\tim 2\nms")[3..],
        [
            ("switch", Keyword),
            ("2\tms", Timing),
            ("2\tim", Imaginary),
            ("2", Integer),
            ("ms", Identifier)
        ]
    );
    assert_eq!(
        tokens("2µs 2μs 1dt"),
        [
            ("2µs", Timing),
            ("2", Integer),
            ("μs", Identifier),
            ("1dt", Timing)
        ]
    );
    let options = ParseOptions {
        default_version: Version::new(3, 1),
        require_header: true,
        ..Default::default()
    };
    assert_eq!(
        lex_with_options("OPENQASM 3;", &options).version,
        Version::new(3, 0)
    );
    assert!(lex_with_options("//empty", &options).failed);
    assert!(!scan("", SourceId::ROOT, &options, true).failed);
    let fragment = scan("OPENQASM 3;", SourceId::new(7), &options, true);
    assert!(fragment.failed);
    assert_eq!(fragment.version, Version::new(3, 1));
    assert_eq!(
        fragment.diagnostics[0].labels[0].span.source,
        SourceId::new(7)
    );
    for src in [
        "OPENQASM 2;",
        "OPENQASM 3.2;",
        "OPENQASM 3.;",
        "OPENQASM 4294967299;",
        "OPENQASM 3; OPENQASM 3.1;",
        "OPENQASM",
    ] {
        assert!(lex(src).failed, "{src}");
    }
}

#[test]
fn literals_and_context() {
    assert_eq!(
        tokens("0b10_1 0o7 0Xf_F 1.e-2 .2E1_0 $42 **= >>= include /*x*/ \"01\"; \"0_1\""),
        [
            ("0b10_1", Integer),
            ("0o7", Integer),
            ("0Xf_F", Integer),
            ("1.e-2", Float),
            (".2E1_0", Float),
            ("$42", HardwareQubit),
            ("**=", Symbol),
            (">>=", Symbol),
            ("include", Keyword),
            ("\"01\"", String),
            (";", Symbol),
            ("\"0_1\"", BitString)
        ]
    );
    assert_eq!(
        tokens("@x % // raw\npragma  {}\nctrl @ x"),
        [
            ("@x", Annotation),
            ("% // raw", LineContent),
            ("pragma", Keyword),
            ("{}", LineContent),
            ("ctrl", Keyword),
            ("@", Symbol),
            ("x", Identifier)
        ]
    );
}

#[test]
fn unicode_categories_and_recovery() {
    for c in ['π', 'ℇ', 'Ⅸ', 'ǅ', '中', 'ʰ', '𐐀', '_'] {
        assert!(is_start(c));
    }
    for c in ['\u{345}', 'ⓐ', '\u{301}', '٣', '9', '💡'] {
        assert!(!is_start(c));
    }
    for bad in [
        "0b12",
        "0o8",
        "0x",
        "0x_1",
        "1__2",
        "1e+",
        "1._2",
        "$",
        "💡",
        "\"10_\"",
        "include \"missing",
    ] {
        let src = format!("/*λ*/\r\n{bad}\nbit b;");
        let out = lex(&src);
        assert!(out.failed, "{bad}");
        assert_eq!(
            out.tokens
                .iter()
                .map(|t| &src[t.span.byte_range()])
                .collect::<std::string::String>(),
            src
        );
        assert_eq!(&src[out.tokens.last().unwrap().span.byte_range()], ";");
        if bad == "0b12" {
            assert_eq!(&src[out.diagnostics[0].labels[0].span.byte_range()], "2");
        }
    }
}

#[test]
fn budgets_keep_failure_state() {
    let mut o = ParseOptions {
        max_bytes: 3,
        max_tokens: 2,
        max_literal_bytes: 2,
        max_diagnostics: 0,
        ..Default::default()
    };
    assert!(!lex_with_options("12 ", &o).failed);
    for src in ["123", "0 0", "1234"] {
        let out = lex_with_options(src, &o);
        assert!(out.failed && out.truncated && out.diagnostics.is_empty());
    }
    o.max_tokens = 0;
    assert!(lex_with_options(" ", &o).failed);
    o.max_tokens = usize::MAX;
    o.max_bytes = usize::MAX;
    o.max_diagnostics = usize::MAX;
    let out = lex_with_options(&"9".repeat(10000), &o);
    assert!(out.failed && out.diagnostics[0].message.len() < 100);
}
