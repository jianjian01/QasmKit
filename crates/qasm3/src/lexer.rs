//! Lossless OpenQASM 3 tokenization. Token text lives in the input source.

mod unicode;
use crate::ParseOptions;
use TokenKind::*;
use qasmkit_common::{Diagnostic, Label, SourceId, Span, Version};

/// Lexical category. Read the original spelling from the token's span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// A user or built-in name.
    Identifier,
    /// A reserved word, including boolean literals.
    Keyword,
    /// An unsigned integer in any supported radix.
    Integer,
    /// A decimal real literal.
    Float,
    /// A number with an imaginary suffix.
    Imaginary,
    /// A number with a duration unit.
    Timing,
    /// A double-quoted sequence of bits.
    BitString,
    /// A quoted path or calibration grammar name.
    String,
    /// A physical address such as `$42`.
    HardwareQubit,
    /// The numeric part of an OpenQASM header.
    Version,
    /// Punctuation or an operator.
    Symbol,
    /// Annotation name including its leading at sign.
    Annotation,
    /// Raw pragma or annotation payload after initial horizontal whitespace.
    LineContent,
    /// Spaces or tabs.
    Whitespace,
    /// A run of CR or LF characters.
    Newline,
    /// A comment excluding the line terminator.
    LineComment,
    /// A delimited comment.
    BlockComment,
    /// Raw calibration body including its outer braces.
    CalibrationBlock,
    /// Malformed input consumed during recovery.
    Error,
}

/// A byte range in a single source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    /// Lexical category.
    pub kind: TokenKind,
    /// Exact source range, including delimiters.
    pub span: Span,
}

impl Token {
    /// Returns true for whitespace and comments.
    pub fn is_trivia(self) -> bool {
        matches!(self.kind, Whitespace | Newline | LineComment | BlockComment)
    }
}

/// Tokenization result, including partial output on failure.
#[derive(Clone, Debug)]
pub struct LexOutput {
    /// Tokens in source order including trivia, without an EOF sentinel.
    pub tokens: Vec<Token>,
    /// Effective version used to classify tokens during scanning and recovery.
    pub version: Version,
    /// Lexical, header and budget diagnostics.
    pub diagnostics: Vec<Diagnostic>,
    /// Any error, even when diagnostic output is disabled.
    pub failed: bool,
    /// The token stream or diagnostic list was cut short by a limit.
    pub truncated: bool,
}

/// Tokenizes a standalone file with default options.
pub fn lex(source: &str) -> LexOutput {
    lex_with_options(source, &ParseOptions::default())
}

/// Tokenizes a standalone file, assigning it the root source ID.
pub fn lex_with_options(source: &str, options: &ParseOptions) -> LexOutput {
    scan(source, SourceId::ROOT, options, false)
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Header { select: bool },
    Path,
    Line,
    CalHead,
}

struct Scanner<'a> {
    source: &'a str,
    id: SourceId,
    options: &'a ParseOptions,
    fragment: bool,
    pos: usize,
    mode: Mode,
    first: bool,
    out: LexOutput,
}

pub(crate) fn scan(
    source: &str,
    id: SourceId,
    options: &ParseOptions,
    fragment: bool,
) -> LexOutput {
    let mut s = Scanner {
        source,
        id,
        options,
        fragment,
        pos: 0,
        mode: Mode::Normal,
        first: true,
        out: LexOutput {
            tokens: Vec::new(),
            version: options.default_version,
            diagnostics: Vec::new(),
            failed: false,
            truncated: false,
        },
    };
    if source.len() > options.max_bytes.min(u32::MAX as usize) {
        s.stop("source byte limit exceeded");
        return s.out;
    }
    if !s.out.version_supported() {
        s.error(0, 0, "Q3V002", "unsupported default OpenQASM version");
        s.out.version = Version::new(3, 0);
    } else if s.out.version.minor.is_none() {
        s.out.version = Version::new(3, 0);
    }
    while s.pos < source.len() {
        if s.out.tokens.len() >= options.max_tokens || s.out.tokens.try_reserve(1).is_err() {
            s.stop("token limit exceeded");
            return s.out;
        }
        let start = s.pos;
        let mut kind = s.next();
        debug_assert!(s.pos > start);
        if matches!(
            kind,
            Integer
                | Float
                | Imaginary
                | Timing
                | BitString
                | String
                | HardwareQubit
                | TokenKind::Version
                | LineContent
        ) && s.pos - start > options.max_literal_bytes
        {
            s.literal_error(start, start, s.pos, "Q3R002", "literal byte limit exceeded");
            kind = Error;
        }
        let token = Token {
            kind,
            span: s.span(start, s.pos),
        };
        if !token.is_trivia() && s.first {
            if &source[start..s.pos] != "OPENQASM" {
                s.missing_header(start);
            }
            s.first = false;
        }
        s.out.tokens.push(token);
    }
    if s.first {
        s.missing_header(s.pos);
    }
    if matches!(s.mode, Mode::Header { .. }) {
        s.error(s.pos, s.pos, "Q3V003", "expected version number");
    }
    s.out
}

impl LexOutput {
    fn version_supported(&self) -> bool {
        self.version.major == 3 && self.version.minor.unwrap_or(0) <= 1
    }
}

impl Scanner<'_> {
    // The file length is checked against u32::MAX before scanning.
    fn span(&self, start: usize, end: usize) -> Span {
        Span::new(self.id, start as u32, end as u32)
    }
    fn stop(&mut self, message: &str) {
        self.out.truncated = true;
        self.error(self.pos, self.pos, "Q3R001", message);
    }
    fn missing_header(&mut self, at: usize) {
        if !self.fragment && self.options.require_header {
            self.error(at, at, "Q3V004", "expected an OPENQASM header");
        }
    }
    fn error(&mut self, start: usize, end: usize, code: &str, message: &str) {
        self.out.failed = true;
        if self.out.diagnostics.len() >= self.options.max_diagnostics
            || self.out.diagnostics.try_reserve(1).is_err()
        {
            self.out.truncated = true;
            return;
        }
        self.out.diagnostics.push(
            Diagnostic::error(message)
                .with_code(code)
                .with_label(Label::primary(self.span(start, end))),
        );
    }
    fn literal_error(&mut self, start: usize, at: usize, end: usize, code: &str, message: &str) {
        let raw = &self.source[start..self.pos];
        let preview = &raw[..raw.floor_char_boundary(32.min(raw.len()))];
        self.error(at, end, code, &format!("{message}: {preview:?}"));
    }
    fn rest(&self) -> &str {
        &self.source[self.pos..]
    }
    fn take(&mut self, predicate: impl Fn(char) -> bool) {
        self.pos += self
            .rest()
            .find(|c| !predicate(c))
            .unwrap_or(self.rest().len());
    }
    fn next(&mut self) -> TokenKind {
        let start = self.pos;
        let rest = &self.source[start..];
        let Some(c) = rest.chars().next() else {
            return Error;
        };
        if matches!(c, ' ' | '\t') {
            self.take(|c| matches!(c, ' ' | '\t'));
            return Whitespace;
        }
        if matches!(c, '\r' | '\n') {
            if self.mode == Mode::Line {
                self.mode = Mode::Normal;
            }
            self.take(|c| matches!(c, '\r' | '\n'));
            return Newline;
        }
        if self.mode == Mode::Line {
            self.take(|c| !matches!(c, '\r' | '\n'));
            self.mode = Mode::Normal;
            return LineContent;
        }
        if rest.starts_with("//") {
            self.take(|c| !matches!(c, '\r' | '\n'));
            return LineComment;
        }
        if let Some(body) = rest.strip_prefix("/*") {
            if let Some(len) = body.find("*/") {
                self.pos += len + 4;
                return BlockComment;
            }
            self.pos = self.source.len();
            self.error(start, self.pos, "Q3L002", "unterminated block comment");
            return Error;
        }
        let mode = if self.mode == Mode::CalHead {
            if c == '{' {
                self.mode = Mode::Normal;
                return self.calibration_block();
            }
            if c == ';' {
                self.mode = Mode::Normal;
            }
            Mode::CalHead
        } else {
            std::mem::replace(&mut self.mode, Mode::Normal)
        };
        if let Mode::Header { select } = mode {
            if c.is_ascii_digit() {
                return self.version(select);
            }
            self.error(start, start, "Q3V003", "expected version number");
        }
        if c.is_ascii_digit()
            || (c == '.' && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        {
            return self.number();
        }
        self.pos += c.len_utf8();
        if is_start(c) {
            self.take(is_continue);
            let word = &self.source[start..self.pos];
            match word {
                "OPENQASM" => {
                    if self.fragment || !self.first {
                        self.error(
                            start,
                            self.pos,
                            "Q3V005",
                            if self.fragment {
                                "version header in include fragment"
                            } else {
                                "version header must occur once at the beginning"
                            },
                        );
                    }
                    self.mode = Mode::Header {
                        select: self.first && !self.fragment,
                    };
                }
                "include" | "defcalgrammar" => self.mode = Mode::Path,
                "pragma" => self.mode = Mode::Line,
                "cal" | "defcal" => self.mode = Mode::CalHead,
                _ => {}
            }
            return if keyword(word, self.out.version) {
                Keyword
            } else {
                Identifier
            };
        }
        match c {
            '"' | '\'' => self.quoted(c, mode == Mode::Path),
            '$' => {
                self.take(|c| c.is_ascii_digit());
                if self.pos == start + 1 {
                    self.error(start, self.pos, "Q3L003", "expected hardware qubit number");
                    Error
                } else {
                    HardwareQubit
                }
            }
            '@' if self.rest().starts_with(is_start) => {
                self.take(is_continue);
                self.mode = Mode::Line;
                Annotation
            }
            '#' if rest.starts_with("#dim") && !rest[4..].starts_with(is_continue) => {
                self.pos = start + 4;
                Keyword
            }
            '#' if rest.starts_with("#pragma") && !rest[7..].starts_with(is_continue) => {
                self.pos = start + 7;
                self.mode = Mode::Line;
                Keyword
            }
            _ if "[]{}():;.,=+-*/%|&^@~!><".contains(c) => {
                for op in OPERATORS {
                    if rest.starts_with(op) {
                        self.pos = start + op.len();
                        break;
                    }
                }
                Symbol
            }
            _ => {
                self.error(start, self.pos, "Q3L004", "invalid character");
                Error
            }
        }
    }
    fn version(&mut self, select: bool) -> TokenKind {
        let start = self.pos;
        self.take(|c| c.is_ascii_digit() || matches!(c, '.' | '_'));
        let raw = &self.source[start..self.pos];
        let (major, minor) = raw.split_once('.').unwrap_or((raw, "0"));
        if raw.len() <= self.options.max_literal_bytes {
            match (major.parse::<u32>(), minor.parse::<u32>()) {
                (Ok(3), Ok(minor @ 0..=1)) => {
                    if select {
                        self.out.version = Version::new(3, minor);
                    }
                }
                _ => self.literal_error(
                    start,
                    start,
                    self.pos,
                    "Q3V002",
                    "invalid or unsupported OpenQASM version",
                ),
            }
        }
        TokenKind::Version
    }

    fn quoted(&mut self, quote: char, path: bool) -> TokenKind {
        let inside = self.pos;
        self.take(|c| c != quote && !matches!(c, '\r' | '\n'));
        let end = self.pos;
        if !self.rest().starts_with(quote) {
            self.error(inside - 1, end, "Q3L005", "unterminated quoted literal");
            return Error;
        }
        self.pos += 1;
        let text = &self.source[inside..end];
        if path && !text.is_empty() && !text.contains('\t') {
            return String;
        }
        if !path && quote == '"' && bad_digit(text, 2).is_none() {
            return BitString;
        }
        self.literal_error(
            inside - 1,
            inside,
            end,
            "Q3L006",
            if path {
                "invalid quoted path"
            } else {
                "invalid bit string"
            },
        );
        Error
    }

    fn digits(&mut self, start: usize, radix: u32) -> bool {
        let begin = self.pos;
        self.take(|c| c == '_' || c.is_ascii_digit() || (radix != 10 && c.is_ascii_alphabetic()));
        if let Some(offset) = bad_digit(&self.source[begin..self.pos], radix) {
            let at = begin + offset;
            self.literal_error(
                start,
                at,
                self.pos.min(at.saturating_add(1)),
                "Q3L001",
                "invalid or missing digit",
            );
            return false;
        }
        true
    }

    fn number(&mut self) -> TokenKind {
        let start = self.pos;
        let radix = match self.rest().as_bytes() {
            [b'0', b'b' | b'B', ..] => 2,
            [b'0', b'o', ..] => 8,
            [b'0', b'x' | b'X', ..] => 16,
            _ => 10,
        };
        if radix != 10 {
            self.pos += 2;
            return if self.digits(start, radix) {
                Integer
            } else {
                Error
            };
        }
        let mut kind = Integer;
        if !self.rest().starts_with('.') && !self.digits(start, 10) {
            return Error;
        }
        if self.rest().starts_with('.') {
            self.pos += 1;
            kind = Float;
            if self
                .rest()
                .starts_with(|c: char| c.is_ascii_digit() || c == '_')
                && !self.digits(start, 10)
            {
                return Error;
            }
        }
        if self.rest().starts_with(['e', 'E']) {
            self.pos += 1;
            if self.rest().starts_with(['+', '-']) {
                self.pos += 1;
            }
            if !self.digits(start, 10) {
                return Error;
            }
            kind = Float;
        }
        let modern = self.out.version.minor == Some(1);
        let rest = self.rest();
        let suffix = if modern {
            rest.trim_start_matches([' ', '\t'])
        } else {
            rest.trim_start_matches(' ')
        };
        let space = rest.len() - suffix.len();
        if suffix.starts_with("im") && !suffix[2..].starts_with(is_continue) {
            self.pos += space + 2;
            return Imaginary;
        }
        if modern || space == 0 {
            for unit in ["dt", "ns", "us", "µs", "ms", "s"] {
                if suffix.starts_with(unit) && !suffix[unit.len()..].starts_with(is_continue) {
                    self.pos += space + unit.len();
                    return Timing;
                }
            }
        }
        kind
    }

    fn calibration_block(&mut self) -> TokenKind {
        let start = self.pos;
        let bytes = self.source.as_bytes();
        let len = bytes.len();
        let max_depth = self.options.max_depth.clamp(1, 256);
        let mut depth = 0usize;
        let mut i = start;
        while i < len {
            let b = bytes[i];
            match b {
                b'{' => {
                    depth += 1;
                    if depth > max_depth {
                        self.pos = i + 1;
                        self.error(
                            start,
                            self.pos,
                            "Q3R001",
                            "calibration block nesting limit exceeded",
                        );
                        self.out.truncated = true;
                        return Error;
                    }
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        self.pos = i;
                        return CalibrationBlock;
                    }
                }
                b'"' | b'\'' => {
                    let quote = b;
                    i += 1;
                    while i < len {
                        if bytes[i] == b'\\' && i + 1 < len {
                            i += 2;
                            continue;
                        }
                        if bytes[i] == quote {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
                b'/' if i + 1 < len && bytes[i + 1] == b'/' => {
                    i += 2;
                    while i < len && !matches!(bytes[i], b'\r' | b'\n') {
                        i += 1;
                    }
                }
                b'/' if i + 1 < len && bytes[i + 1] == b'*' => {
                    i += 2;
                    while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                        i += 1;
                    }
                    i = (i + 2).min(len);
                }
                _ => i += 1,
            }
        }
        self.pos = len;
        self.error(start, len, "Q3L007", "unterminated calibration block");
        Error
    }
}

// The callers supply ASCII digit runs or arbitrary quoted text. Inspect bytes
// here only to validate the run, never to split a quoted UTF-8 string.
fn bad_digit(text: &str, radix: u32) -> Option<usize> {
    if text.is_empty() {
        return Some(0);
    }
    let digit = |b: u8| (b as char).is_digit(radix);
    let bytes = text.as_bytes();
    bytes.iter().enumerate().position(|(i, &b)| {
        let valid_sep = b == b'_'
            && i > 0
            && digit(bytes[i - 1])
            && bytes.get(i + 1).is_some_and(|&next| digit(next));
        !(digit(b) || valid_sep)
    })
}

fn is_start(c: char) -> bool {
    if c.is_ascii() {
        c == '_' || c.is_ascii_alphabetic()
    } else {
        unicode::is_letter(c)
    }
}

fn is_continue(c: char) -> bool {
    c.is_ascii_digit() || is_start(c)
}

// spec/v3.0.0 and spec/v3.1.0, source/grammar/qasm3Lexer.g4.
const OPERATORS: &[&str] = &[
    "<<=", ">>=", "**=", "->", "++", "**", "||", "&&", "==", "!=", "+=", "-=", "*=", "/=", "&=",
    "|=", "~=", "^=", "%=", ">=", "<=", ">>", "<<",
];

fn keyword(word: &str, version: Version) -> bool {
    match word {
        "switch" | "case" | "default" => version.minor == Some(1),
        "OPENQASM" | "include" | "defcalgrammar" | "def" | "cal" | "defcal" | "gate" | "extern"
        | "box" | "let" | "break" | "continue" | "if" | "else" | "end" | "return" | "for"
        | "while" | "in" | "pragma" | "input" | "output" | "const" | "readonly" | "mutable"
        | "qreg" | "qubit" | "creg" | "bool" | "bit" | "int" | "uint" | "float" | "angle"
        | "complex" | "array" | "void" | "duration" | "stretch" | "gphase" | "inv" | "pow"
        | "ctrl" | "negctrl" | "durationof" | "delay" | "reset" | "measure" | "barrier"
        | "true" | "false" | "im" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
