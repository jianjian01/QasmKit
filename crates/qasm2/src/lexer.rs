//! Hand-written OpenQASM 2 lexer.
//!
//! The lexer never panics: every malformed input records a diagnostic and
//! recovers (skipping block comments and emitting a token otherwise), and the
//! byte cursor strictly advances on each iteration.

use qasmkit_common::{Diagnostic, SourceId, Span};

use crate::diagnostic::{self as diag, error, error_labeled};
use crate::options::ParseOptions;
use crate::token::{Comment, LexOutput, Token, TokenKind};

/// Lexes `source` registered as `source_id`.
pub(crate) fn lex(source_id: SourceId, source: &str, options: &ParseOptions) -> LexOutput {
    lex_with_limit(source_id, source, options, usize::MAX)
}

/// Lexing and parsing emit only errors. Keep their shared prefix while
/// continuing recovery even after the include budget has been exhausted.
pub(crate) struct ParseDiagnostics {
    pub(crate) entries: Vec<Diagnostic>,
    pub(crate) limit: usize,
}

impl ParseDiagnostics {
    pub(crate) fn push(&mut self, diagnostic: Diagnostic) {
        if self.entries.len() < self.limit {
            self.entries.push(diagnostic);
        }
    }
}

pub(crate) fn lex_with_limit(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
    limit: usize,
) -> LexOutput {
    scan(source_id, source, options, limit).0
}

/// The second result is the remaining lexical budget, or None on a fatal scan error.
pub(crate) fn scan(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
    limit: usize,
) -> (LexOutput, Option<usize>) {
    if !source_len_fits(source.len()) {
        let span = Span::new(source_id, 0, 0);
        return (
            LexOutput {
                tokens: vec![Token {
                    kind: TokenKind::Eof,
                    span,
                }],
                comments: Vec::new(),
                diagnostics: (limit > 0)
                    .then(|| too_large(source.len(), span))
                    .into_iter()
                    .collect(),
            },
            None,
        );
    }
    Lexer {
        src: source,
        bytes: source.as_bytes(),
        pos: 0,
        source_id,
        options,
        tokens: Vec::new(),
        comments: Vec::new(),
        diagnostics: ParseDiagnostics {
            entries: Vec::new(),
            limit,
        },
    }
    .run()
}

/// Returns `true` if a source of `len` bytes can be addressed by `u32` spans.
pub(crate) fn source_len_fits(len: usize) -> bool {
    u32::try_from(len).is_ok()
}

/// Diagnostic for a source longer than `u32::MAX` bytes.
pub(crate) fn too_large(len: usize, span: Span) -> qasmkit_common::Diagnostic {
    error(diag::Q2L009, "source is too large", span).with_note(format!(
        "source is {len} bytes; the limit is {} bytes",
        u32::MAX
    ))
}

/// Converts a [`qasmkit_common::SourceTooLargeError`] into a `Q2L009` diagnostic.
pub(crate) fn source_too_large_error(
    err: &qasmkit_common::SourceTooLargeError,
    span: Span,
) -> qasmkit_common::Diagnostic {
    match err {
        qasmkit_common::SourceTooLargeError::FileTooLarge { len, .. } => too_large(*len, span),
        other => error(diag::Q2L009, other.to_string(), span),
    }
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    source_id: SourceId,
    options: &'a ParseOptions,
    tokens: Vec<Token>,
    comments: Vec<Comment>,
    diagnostics: ParseDiagnostics,
}

impl Lexer<'_> {
    fn run(mut self) -> (LexOutput, Option<usize>) {
        let mut remaining = self.options.max_tokens;
        while let Some(&b) = self.bytes.get(self.pos) {
            let start = self.pos;
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
                continue;
            }
            if remaining == 0 {
                let span = self.span(start, start);
                return (
                    LexOutput {
                        tokens: vec![Token {
                            kind: TokenKind::Eof,
                            span,
                        }],
                        comments: Vec::new(),
                        diagnostics: (self.diagnostics.limit > 0)
                            .then(|| error(diag::Q2L010, "token budget exceeded", span))
                            .into_iter()
                            .collect(),
                    },
                    None,
                );
            }
            remaining -= 1;
            match b {
                b'/' => match self.peek_at(1) {
                    Some(b'/') => self.line_comment(),
                    Some(b'*') => self.block_comment(),
                    _ => self.single(TokenKind::Slash),
                },
                b'a'..=b'z' => self.identifier(false),
                b'A'..=b'Z' | b'_' => self.identifier(true),
                b'0'..=b'9' => self.number(),
                b'.' if self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) => self.number(),
                b'"' | b'\'' => self.string(b),
                b';' => self.single(TokenKind::Semi),
                b',' => self.single(TokenKind::Comma),
                b'(' => self.single(TokenKind::LParen),
                b')' => self.single(TokenKind::RParen),
                b'[' => self.single(TokenKind::LBracket),
                b']' => self.single(TokenKind::RBracket),
                b'{' => self.single(TokenKind::LBrace),
                b'}' => self.single(TokenKind::RBrace),
                b'+' => self.single(TokenKind::Plus),
                b'*' => self.single(TokenKind::Star),
                b'^' => self.single(TokenKind::Caret),
                b'-' if self.peek_at(1) == Some(b'>') => self.double(TokenKind::Arrow),
                b'-' => self.single(TokenKind::Minus),
                b'=' if self.peek_at(1) == Some(b'=') => self.double(TokenKind::EqEq),
                b'=' if self.pos + 1 == self.bytes.len() || self.at_token_start(self.pos + 1) => {
                    self.pos += 1;
                    let span = self.span(start, self.pos);
                    self.push(TokenKind::Unknown, start);
                    self.diagnostics.push(
                        error(diag::Q2L008, "unrecognized character `=`", span)
                            .with_note("use `==` for comparison"),
                    );
                }
                _ => self.unknown_run(),
            }
            debug_assert!(self.pos > start, "lexer cursor must advance");
        }
        let end = self.span(self.bytes.len(), self.bytes.len());
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: end,
        });
        (
            LexOutput {
                tokens: self.tokens,
                comments: self.comments,
                diagnostics: self.diagnostics.entries,
            },
            Some(remaining),
        )
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn span(&self, start: usize, end: usize) -> Span {
        // The source length was checked to fit in `u32`.
        Span::new(self.source_id, start as u32, end as u32)
    }

    fn push(&mut self, kind: TokenKind, start: usize) {
        let span = self.span(start, self.pos);
        self.tokens.push(Token { kind, span });
    }

    fn single(&mut self, kind: TokenKind) {
        let start = self.pos;
        self.pos += 1;
        self.push(kind, start);
    }

    fn double(&mut self, kind: TokenKind) {
        let start = self.pos;
        self.pos += 2;
        self.push(kind, start);
    }

    fn eat_while(&mut self, pred: impl Fn(u8) -> bool) -> usize {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(|&b| pred(b)) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn line_comment(&mut self) {
        let start = self.pos;
        self.eat_while(|b| b != b'\n' && b != b'\r');
        let text = self.src[start..self.pos].to_owned();
        let span = self.span(start, self.pos);
        self.comments.push(Comment { text, span });
    }

    fn block_comment(&mut self) {
        let start = self.pos;
        let body = self.pos + 2;
        let terminated = match self.src[body..].find("*/") {
            Some(rel) => {
                self.pos = body + rel + 2;
                true
            }
            None => {
                self.pos = self.bytes.len();
                false
            }
        };
        let span = self.span(start, self.pos);
        let mut d = error(
            diag::Q2L007,
            "block comments are not supported in OpenQASM 2",
            span,
        )
        .with_note("use `//` line comments instead");
        if !terminated {
            d = d.with_note("the block comment is not terminated before the end of file");
        }
        self.diagnostics.push(d);
    }

    fn identifier(&mut self, invalid_start: bool) {
        let start = self.pos;
        self.eat_while(is_ident_continue);
        let text = &self.src[start..self.pos];
        let keyword = TokenKind::keyword(text);
        if invalid_start && keyword.is_none() {
            let span = self.span(start, self.pos);
            let preview = format_diagnostic_snippet(text, false);
            self.diagnostics.push(error_labeled(
                diag::Q2L001,
                format!("invalid identifier `{preview}`"),
                span,
                "identifiers must start with a lowercase letter",
            ));
        }
        self.push(keyword.unwrap_or(TokenKind::Ident), start);
    }

    fn number(&mut self) {
        let start = self.pos;
        let int_len = self.eat_while(|b| b.is_ascii_digit());

        if int_len == 1
            && self.bytes[start] == b'0'
            && matches!(
                self.peek_at(0),
                Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
            )
        {
            self.eat_while(is_ident_continue);
            return self.finish_unsupported_number(start);
        }

        let mut has_point = false;
        if self.peek_at(0) == Some(b'.') {
            has_point = true;
            self.pos += 1;
            self.eat_while(|b| b.is_ascii_digit());
        }

        let mut has_exponent = false;
        let mut exponent_missing = false;
        if matches!(self.peek_at(0), Some(b'e' | b'E')) {
            has_exponent = true;
            self.pos += 1;
            if matches!(self.peek_at(0), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            exponent_missing = self.eat_while(|b| b.is_ascii_digit()) == 0;
        }

        if self.peek_at(0) == Some(b'_') {
            return self.unsupported_decimal_number(start, has_point, has_exponent);
        }

        let span = self.span(start, self.pos);
        let kind = if has_point || has_exponent {
            TokenKind::Real
        } else {
            TokenKind::Integer
        };
        if exponent_missing {
            self.diagnostics.push(error_labeled(
                diag::Q2L004,
                "missing digits in exponent of real literal",
                span,
                "expected digits after the exponent marker",
            ));
        } else if has_exponent && !has_point && !self.options.allow_exponent_without_decimal {
            let raw = &self.src[start..self.pos];
            let mut d = error(
                diag::Q2L003,
                "exponent without decimal point is not allowed",
                span,
            );
            if let Some(split) = raw.find(['e', 'E']) {
                d = d.with_note(format!(
                    "write `{}.0{}` instead",
                    format_diagnostic_snippet(&raw[..split], false),
                    format_diagnostic_snippet(&raw[split..], false)
                ));
            }
            self.diagnostics.push(d);
        }
        if kind == TokenKind::Integer && int_len > 1 && self.bytes[start] == b'0' {
            self.diagnostics.push(error(
                diag::Q2L002,
                "integer literal has a leading zero",
                span,
            ));
        }
        self.push(kind, start);
    }

    /// Swallows the remainder of an OpenQASM 3 style decimal numeric literal
    /// containing digit separators, including an optional fractional part and
    /// signed exponent.
    fn unsupported_decimal_number(&mut self, start: usize, has_point: bool, has_exponent: bool) {
        self.eat_while(|b| b.is_ascii_digit() || b == b'_');
        if !has_point && !has_exponent && self.peek_at(0) == Some(b'.') {
            self.pos += 1;
            self.eat_while(|b| b.is_ascii_digit() || b == b'_');
        }
        if !has_exponent && matches!(self.peek_at(0), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek_at(0), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            self.eat_while(|b| b.is_ascii_digit() || b == b'_');
        }
        self.eat_while(is_ident_continue);
        self.finish_unsupported_number(start);
    }

    fn finish_unsupported_number(&mut self, start: usize) {
        let span = self.span(start, self.pos);
        let preview = format_diagnostic_snippet(&self.src[start..self.pos], false);
        self.diagnostics.push(
            error(
                diag::Q2L008,
                format!("unsupported numeric literal `{preview}`"),
                span,
            )
            .with_note(
                "radix prefixes and digit separators are OpenQASM 3 features, \
                 not supported in OpenQASM 2",
            ),
        );
        self.push(TokenKind::Unknown, start);
    }

    fn string(&mut self, quote: u8) {
        let start = self.pos;
        self.pos += 1;
        self.eat_while(|b| b != quote && b != b'\r' && b != b'\n');
        let terminated = self.peek_at(0) == Some(quote);
        if terminated {
            self.pos += 1;
        }
        let span = self.span(start, self.pos);
        if quote == b'\'' && !self.options.allow_single_quoted_include {
            self.diagnostics.push(
                error(
                    diag::Q2L005,
                    "single-quoted string literal is not allowed",
                    span,
                )
                .with_note("use double quotes"),
            );
        }
        if !terminated {
            self.diagnostics.push(error_labeled(
                diag::Q2L006,
                "unterminated string literal",
                span,
                "missing closing quote",
            ));
        }
        self.push(TokenKind::String, start);
    }

    /// Consumes a run of characters that cannot start any token.
    fn unknown_run(&mut self) {
        let start = self.pos;
        let mut count = 0usize;
        while let Some(c) = self.src[self.pos..].chars().next() {
            if count > 0 && c.is_ascii() && self.at_token_start(self.pos) {
                break;
            }
            self.pos += c.len_utf8();
            count += 1;
        }
        let span = self.span(start, self.pos);
        let raw = &self.src[start..self.pos];
        let text = format_diagnostic_snippet(raw, true);
        let message = if count == 1 {
            format!("unrecognized character `{text}`")
        } else {
            format!("unrecognized characters `{text}`")
        };
        let mut diag = error(diag::Q2L008, message, span);
        if raw.starts_with('\u{FEFF}') {
            diag =
                diag.with_note("UTF-8 byte order mark (BOM) is not supported; save without a BOM");
        } else if raw.contains('\u{00A0}') {
            diag = diag.with_note(
                "non-breaking space (U+00A0) is not whitespace; replace it with an ASCII space",
            );
        }
        self.diagnostics.push(diag);
        self.push(TokenKind::Unknown, start);
    }
    /// Returns `true` if `pos` begins a valid token or whitespace.
    fn at_token_start(&self, pos: usize) -> bool {
        let Some(&b) = self.bytes.get(pos) else {
            return false;
        };
        match b {
            b'.' => self.bytes.get(pos + 1).is_some_and(u8::is_ascii_digit),
            b'=' => self.bytes.get(pos + 1) == Some(&b'='),
            _ => {
                is_ident_continue(b)
                    || matches!(
                        b,
                        b' ' | b'\t'
                            | b'\r'
                            | b'\n'
                            | b';'
                            | b','
                            | b'('
                            | b')'
                            | b'['
                            | b']'
                            | b'{'
                            | b'}'
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'^'
                            | b'"'
                            | b'\''
                    )
            }
        }
    }
}

const MAX_DIAGNOSTIC_SNIPPET_CHARS: usize = 64;

pub(crate) fn format_diagnostic_snippet(raw: &str, escape: bool) -> String {
    let mut out = String::new();
    let mut chars = raw.chars();
    for c in chars.by_ref().take(MAX_DIAGNOSTIC_SNIPPET_CHARS) {
        if escape {
            out.extend(c.escape_debug());
        } else {
            out.push(c);
        }
    }
    if chars.next().is_some() {
        out.push_str("...");
    }
    out
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::TokenKind as K;

    fn lex_with(src: &str, options: &ParseOptions) -> LexOutput {
        lex(SourceId::ROOT, src, options)
    }

    fn relaxed(src: &str) -> LexOutput {
        lex_with(src, &ParseOptions::relaxed())
    }

    fn strict(src: &str) -> LexOutput {
        lex_with(src, &ParseOptions::strict())
    }

    fn kinds(out: &LexOutput) -> Vec<K> {
        out.tokens.iter().map(|t| t.kind).collect()
    }

    fn codes(out: &LexOutput) -> Vec<&str> {
        out.diagnostics
            .iter()
            .filter_map(|d| d.code.as_deref())
            .collect()
    }

    fn texts<'a>(src: &'a str, out: &LexOutput) -> Vec<&'a str> {
        out.tokens
            .iter()
            .map(|t| &src[t.span.start as usize..t.span.end as usize])
            .collect()
    }

    fn sp(start: u32, end: u32) -> Span {
        Span::new(SourceId::ROOT, start, end)
    }

    #[test]
    fn all_token_kinds() {
        let src = "OPENQASM include qreg creg gate opaque U CX measure reset barrier if \
                   pi sin cos tan exp ln sqrt ; , ( ) [ ] { } -> == + - * / ^ \
                   abc 42 3.5 \"s\" @";
        let out = relaxed(src);
        let expected = vec![
            K::KwOpenQasm,
            K::KwInclude,
            K::KwQReg,
            K::KwCReg,
            K::KwGate,
            K::KwOpaque,
            K::KwU,
            K::KwCx,
            K::KwMeasure,
            K::KwReset,
            K::KwBarrier,
            K::KwIf,
            K::KwPi,
            K::KwSin,
            K::KwCos,
            K::KwTan,
            K::KwExp,
            K::KwLn,
            K::KwSqrt,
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
        assert_eq!(expected.len(), 40);
        assert_eq!(kinds(&out), expected);
        assert_eq!(codes(&out), vec!["Q2L008"]);
        assert!(expected[..19].iter().all(|k| k.is_keyword()));
        assert!(expected[19..].iter().all(|k| !k.is_keyword()));
    }

    #[test]
    fn spans_and_eof() {
        let src = "qreg q[2];";
        let out = relaxed(src);
        assert_eq!(texts(src, &out), vec!["qreg", "q", "[", "2", "]", ";", ""]);
        assert_eq!(out.tokens[0].span, sp(0, 4));
        assert_eq!(out.tokens.last().unwrap().span, sp(10, 10));
        assert!(out.diagnostics.is_empty());
        assert_eq!(kinds(&relaxed("")), vec![K::Eof]);
    }

    #[test]
    fn source_id_is_propagated() {
        let id = SourceId::new(3);
        let out = lex(id, "x", &ParseOptions::default());
        assert!(out.tokens.iter().all(|t| t.span.source == id));
    }

    #[test]
    fn identifiers_and_keywords() {
        let src = "id exp exp2 cx u3 sqrt_x if0 OPENQASM U CX";
        let out = relaxed(src);
        assert_eq!(
            kinds(&out),
            vec![
                K::Ident,
                K::KwExp,
                K::Ident,
                K::Ident,
                K::Ident,
                K::Ident,
                K::Ident,
                K::KwOpenQasm,
                K::KwU,
                K::KwCx,
                K::Eof
            ]
        );
        assert!(out.diagnostics.is_empty());
    }

    #[test]
    fn q2l001_invalid_identifier_start() {
        let src = "Foo _bar Ux CX1 OPENQASM2";
        let out = relaxed(src);
        assert_eq!(
            kinds(&out),
            vec![K::Ident; 5]
                .into_iter()
                .chain([K::Eof])
                .collect::<Vec<_>>()
        );
        assert_eq!(codes(&out), vec!["Q2L001"; 5]);
        assert_eq!(out.diagnostics[0].primary_span(), Some(sp(0, 3)));
        assert_eq!(out.diagnostics[1].primary_span(), Some(sp(4, 8)));
        assert_eq!(out.diagnostics[0].message, "invalid identifier `Foo`");
    }

    #[test]
    fn numbers_valid() {
        let src = "0 7 10 0.5 0. .5 1.25e-3 2.E+4 0e1 00.5";
        let out = strict(src);
        assert_eq!(
            kinds(&out),
            vec![
                K::Integer,
                K::Integer,
                K::Integer,
                K::Real,
                K::Real,
                K::Real,
                K::Real,
                K::Real,
                K::Real,
                K::Real,
                K::Eof
            ]
        );
        assert_eq!(texts(src, &out)[6], "1.25e-3");
        // `0e1` has no decimal point, so strict mode reports Q2L003 only for it.
        assert_eq!(codes(&out), vec!["Q2L003"]);
    }

    #[test]
    fn signs_are_separate_tokens() {
        let out = relaxed("-1+2.0");
        assert_eq!(
            kinds(&out),
            vec![K::Minus, K::Integer, K::Plus, K::Real, K::Eof]
        );
    }

    #[test]
    fn q2l002_leading_zero() {
        let src = "01 00 007";
        let out = relaxed(src);
        assert_eq!(
            kinds(&out),
            vec![K::Integer, K::Integer, K::Integer, K::Eof]
        );
        assert_eq!(codes(&out), vec!["Q2L002"; 3]);
        assert_eq!(out.diagnostics[2].primary_span(), Some(sp(6, 9)));
    }

    #[test]
    fn q2l003_exponent_without_decimal() {
        let src = "1e-5 2E3";
        let r = relaxed(src);
        assert_eq!(kinds(&r), vec![K::Real, K::Real, K::Eof]);
        assert!(r.diagnostics.is_empty());
        let s = strict(src);
        assert_eq!(kinds(&s), vec![K::Real, K::Real, K::Eof]);
        assert_eq!(codes(&s), vec!["Q2L003", "Q2L003"]);
        assert_eq!(s.diagnostics[0].notes, vec!["write `1.0e-5` instead"]);
        assert_eq!(s.diagnostics[1].primary_span(), Some(sp(5, 8)));
    }

    #[test]
    fn q2l004_missing_exponent_digits() {
        let src = "1.0e 1e+ 2.5E-;";
        let out = strict(src);
        assert_eq!(
            kinds(&out),
            vec![K::Real, K::Real, K::Real, K::Semi, K::Eof]
        );
        assert_eq!(texts(src, &out)[..3], ["1.0e", "1e+", "2.5E-"]);
        // Q2L004 takes precedence over Q2L003 for `1e+`.
        assert_eq!(codes(&out), vec!["Q2L004"; 3]);
    }

    #[test]
    fn q2l005_single_quoted_string() {
        let src = "include 'qelib1.inc';";
        let r = relaxed(src);
        assert_eq!(kinds(&r), vec![K::KwInclude, K::String, K::Semi, K::Eof]);
        assert!(r.diagnostics.is_empty());
        let s = strict(src);
        assert_eq!(kinds(&s), kinds(&r));
        assert_eq!(codes(&s), vec!["Q2L005"]);
        assert_eq!(s.diagnostics[0].primary_span(), Some(sp(8, 20)));
    }

    #[test]
    fn strings_have_no_escapes() {
        let src = r#""a\"b" 'x"y'"#;
        let out = relaxed(src);
        // `"a\"` closes at the escaped quote; the rest re-pairs the quotes.
        assert_eq!(
            texts(src, &out),
            vec![r#""a\""#, "b", r#"" 'x""#, "y", "'", ""]
        );
        assert_eq!(codes(&out), vec!["Q2L006"]);
    }

    #[test]
    fn q2l006_unterminated_string() {
        let src = "include \"abc\nqreg q[1];";
        let out = relaxed(src);
        assert_eq!(
            kinds(&out)[..4],
            [K::KwInclude, K::String, K::KwQReg, K::Ident]
        );
        assert_eq!(codes(&out), vec!["Q2L006"]);
        assert_eq!(out.tokens[1].span, sp(8, 12));
        let eof = relaxed("'abc");
        assert_eq!(kinds(&eof), vec![K::String, K::Eof]);
        assert_eq!(codes(&eof), vec!["Q2L006"]);
        let crlf = strict("\"a\r\n;");
        assert_eq!(kinds(&crlf), vec![K::String, K::Semi, K::Eof]);
        assert_eq!(crlf.tokens[0].span, sp(0, 2));
    }

    #[test]
    fn q2l007_block_comment() {
        let src = "qreg /* x */ q; /* open";
        let out = relaxed(src);
        assert_eq!(kinds(&out), vec![K::KwQReg, K::Ident, K::Semi, K::Eof]);
        assert_eq!(codes(&out), vec!["Q2L007", "Q2L007"]);
        assert_eq!(out.diagnostics[0].primary_span(), Some(sp(5, 12)));
        assert_eq!(out.diagnostics[1].primary_span(), Some(sp(16, 23)));
        assert_eq!(out.diagnostics[1].notes.len(), 2);
        assert!(out.comments.is_empty());
    }

    #[test]
    fn q2l008_unknown_and_qasm3_numbers() {
        let src = "0x1F 0b10 0o7 1_000 1.0_5 . @# é = !;";
        let out = relaxed(src);
        assert_eq!(
            texts(src, &out),
            vec![
                "0x1F", "0b10", "0o7", "1_000", "1.0_5", ".", "@#", "é", "=", "!", ";", ""
            ]
        );
        assert!(kinds(&out)[..10].iter().all(|&k| k == K::Unknown));
        assert_eq!(codes(&out), vec!["Q2L008"; 10]);
        assert!(out.diagnostics[0].notes[0].contains("OpenQASM 3"));
        assert_eq!(out.diagnostics[6].message, "unrecognized characters `@#`");
        assert_eq!(out.diagnostics[8].notes, vec!["use `==` for comparison"]);
    }

    #[test]
    fn q2l008_underscored_reals_and_coalesced_runs() {
        let src = "1_000.5 1_000e-3 1.0_5e-3 1_000. != ... =! 0x1e-3;";
        let out = relaxed(src);
        assert_eq!(
            texts(src, &out),
            vec![
                "1_000.5", "1_000e-3", "1.0_5e-3", "1_000.", "!=", "...", "=!", "0x1e", "-", "3",
                ";", ""
            ]
        );
        assert!(kinds(&out)[..8].iter().all(|&k| k == K::Unknown));
        assert_eq!(kinds(&out)[8..], [K::Minus, K::Integer, K::Semi, K::Eof]);
        assert_eq!(codes(&out), vec!["Q2L008"; 8]);
        assert!(out.diagnostics[4].notes.is_empty());
        assert!(out.diagnostics[6].notes.is_empty());

        let strict_unterm = strict("'abc");
        assert_eq!(kinds(&strict_unterm), vec![K::String, K::Eof]);
        assert_eq!(codes(&strict_unterm), vec!["Q2L005", "Q2L006"]);

        let leading_zero_exp = strict("01e2");
        assert_eq!(kinds(&leading_zero_exp), vec![K::Real, K::Eof]);
        assert_eq!(codes(&leading_zero_exp), vec!["Q2L003"]);
    }

    #[test]
    fn q2l009_size_check() {
        assert!(source_len_fits(0));
        assert!(source_len_fits(u32::MAX as usize));
        if let Ok(over) = usize::try_from(u64::from(u32::MAX) + 1) {
            assert!(!source_len_fits(over));
        }
        let d = too_large(usize::MAX, sp(0, 0));
        assert_eq!(d.code.as_deref(), Some("Q2L009"));
        assert!(d.is_error());
    }

    #[test]
    fn double_star_is_two_stars() {
        assert_eq!(
            kinds(&relaxed("2**3")),
            vec![K::Integer, K::Star, K::Star, K::Integer, K::Eof]
        );
    }

    #[test]
    fn comments_are_collected() {
        let src = "// head\r\nqreg q[1]; // tail\n//eof";
        let out = relaxed(src);
        assert_eq!(
            out.comments,
            vec![
                Comment {
                    text: "// head".into(),
                    span: sp(0, 7)
                },
                Comment {
                    text: "// tail".into(),
                    span: sp(20, 27)
                },
                Comment {
                    text: "//eof".into(),
                    span: sp(28, 33)
                },
            ]
        );
        assert_eq!(kinds(&out)[0], K::KwQReg);
        assert!(out.diagnostics.is_empty());
    }

    #[test]
    fn slash_and_arrow() {
        assert_eq!(
            kinds(&relaxed("a/b->c - >")),
            vec![
                K::Ident,
                K::Slash,
                K::Ident,
                K::Arrow,
                K::Ident,
                K::Minus,
                K::Unknown,
                K::Eof
            ]
        );
    }

    #[test]
    fn typical_program() {
        let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\n\
                   h q[0];\ncx q[0],q[1];\nmeasure q -> c;\nif(c==3) U(pi/2,0,-pi) q[0];\n";
        let out = strict(src);
        assert!(out.diagnostics.is_empty(), "{:?}", out.diagnostics);
        assert_eq!(out.tokens.len(), 63);
    }

    #[test]
    fn arbitrary_input_never_panics_and_advances() {
        // Deterministic pseudo-random bytes, made valid UTF-8 lossily.
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for len in [0usize, 1, 7, 64, 513] {
            for _ in 0..50 {
                let bytes: Vec<u8> = (0..len)
                    .map(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        (state >> 24) as u8
                    })
                    .collect();
                let src = String::from_utf8_lossy(&bytes);
                for options in [ParseOptions::relaxed(), ParseOptions::strict()] {
                    let out = lex_with(&src, &options);
                    assert_eq!(out.tokens.last().map(|t| t.kind), Some(K::Eof));
                    let mut prev_end = 0;
                    for t in &out.tokens {
                        assert!(t.span.start >= prev_end);
                        assert!(t.span.end as usize <= src.len());
                        assert!(src.is_char_boundary(t.span.start as usize));
                        assert!(src.is_char_boundary(t.span.end as usize));
                        if t.kind != K::Eof {
                            assert!(t.span.end > t.span.start);
                        }
                        prev_end = t.span.end;
                    }
                }
            }
        }
    }

    #[test]
    fn long_invalid_lexemes_are_truncated_in_diagnostic_messages() {
        let exact = format!("A{}", "a".repeat(MAX_DIAGNOSTIC_SNIPPET_CHARS - 1));
        let exact_out = strict(&exact);
        assert_eq!(exact_out.diagnostics.len(), 1);
        assert!(exact_out.diagnostics[0].message.contains(&exact));
        assert!(!exact_out.diagnostics[0].message.ends_with("...`"));

        let long_ident = format!("A{}", "a".repeat(200));
        let ident_out = strict(&long_ident);
        assert_eq!(ident_out.tokens[0].span, Span::new(SourceId::ROOT, 0, 201));
        assert!(ident_out.diagnostics[0].message.ends_with("...`"));
        assert!(ident_out.diagnostics[0].message.len() < 120);

        let long_num = format!("0x{}", "f".repeat(200));
        let num_out = strict(&long_num);
        assert_eq!(num_out.tokens[0].span, Span::new(SourceId::ROOT, 0, 202));
        assert!(num_out.diagnostics[0].message.ends_with("...`"));
        assert!(num_out.diagnostics[0].message.len() < 120);

        let long_nuls = "\0".repeat(200);
        let nul_out = strict(&long_nuls);
        assert_eq!(nul_out.tokens[0].span, Span::new(SourceId::ROOT, 0, 200));
        assert!(nul_out.diagnostics[0].message.ends_with("...`"));
        assert!(nul_out.diagnostics[0].message.len() < 450);
    }
}
