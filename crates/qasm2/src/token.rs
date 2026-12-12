//! Token definitions of the OpenQASM 2 lexer.

use std::fmt;

use qasmkit_common::{
    Diagnostic, RenderOptions, Severity, SourceMap, Span, render_diagnostics_with,
};

/// Kind of a lexical token produced by the OpenQASM 2 lexer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TokenKind {
    // Keywords and built-in words.
    /// `OPENQASM` version header keyword.
    KwOpenQasm,
    /// `include` directive keyword.
    KwInclude,
    /// `qreg` quantum register declaration keyword.
    KwQReg,
    /// `creg` classical register declaration keyword.
    KwCReg,
    /// `gate` declaration keyword.
    KwGate,
    /// `opaque` gate declaration keyword.
    KwOpaque,
    /// Built-in single-qubit gate `U`.
    KwU,
    /// Built-in controlled-NOT gate `CX`.
    KwCx,
    /// `measure` operation keyword.
    KwMeasure,
    /// `reset` operation keyword.
    KwReset,
    /// `barrier` operation keyword.
    KwBarrier,
    /// `if` classical condition keyword.
    KwIf,
    /// Built-in mathematical constant `pi`.
    KwPi,
    /// Built-in unary math function `sin`.
    KwSin,
    /// Built-in unary math function `cos`.
    KwCos,
    /// Built-in unary math function `tan`.
    KwTan,
    /// Built-in unary math function `exp`.
    KwExp,
    /// Built-in unary math function `ln`.
    KwLn,
    /// Built-in unary math function `sqrt`.
    KwSqrt,
    // Delimiters.
    /// Semicolon `;`.
    Semi,
    /// Comma `,`.
    Comma,
    /// Left parenthesis `(`.
    LParen,
    /// Right parenthesis `)`.
    RParen,
    /// Left square bracket `[`.
    LBracket,
    /// Right square bracket `]`.
    RBracket,
    /// Left curly brace `{`.
    LBrace,
    /// Right curly brace `}`.
    RBrace,
    // Two-character symbols.
    /// Measurement arrow `->`.
    Arrow,
    /// Equality comparison operator `==`.
    EqEq,
    // Arithmetic operators.
    /// Addition or unary plus operator `+`.
    Plus,
    /// Subtraction or unary negation operator `-`.
    Minus,
    /// Multiplication operator `*`.
    Star,
    /// Division operator `/`.
    Slash,
    /// Exponentiation operator `^`.
    Caret,
    // Variable-length terminals.
    /// User-defined identifier (`[a-z][A-Za-z0-9_]*`).
    Ident,
    /// Non-negative decimal integer literal.
    Integer,
    /// Floating-point literal.
    Real,
    /// String literal (double-quoted, or single-quoted under lenient options).
    String,
    // Sentinels.
    /// Unrecognized or malformed lexical token preserved for recovery.
    Unknown,
    /// End-of-file sentinel token (always the last token in [`LexOutput::tokens`]).
    Eof,
}

impl TokenKind {
    /// Returns the keyword kind for an exact spelling, if any.
    ///
    /// Note that `id` is not a keyword while `exp` is.
    pub fn keyword(text: &str) -> Option<Self> {
        Some(match text {
            "OPENQASM" => Self::KwOpenQasm,
            "include" => Self::KwInclude,
            "qreg" => Self::KwQReg,
            "creg" => Self::KwCReg,
            "gate" => Self::KwGate,
            "opaque" => Self::KwOpaque,
            "U" => Self::KwU,
            "CX" => Self::KwCx,
            "measure" => Self::KwMeasure,
            "reset" => Self::KwReset,
            "barrier" => Self::KwBarrier,
            "if" => Self::KwIf,
            "pi" => Self::KwPi,
            "sin" => Self::KwSin,
            "cos" => Self::KwCos,
            "tan" => Self::KwTan,
            "exp" => Self::KwExp,
            "ln" => Self::KwLn,
            "sqrt" => Self::KwSqrt,
            _ => return None,
        })
    }

    /// Returns `true` for keywords and built-in words.
    pub const fn is_keyword(self) -> bool {
        matches!(
            self,
            Self::KwOpenQasm
                | Self::KwInclude
                | Self::KwQReg
                | Self::KwCReg
                | Self::KwGate
                | Self::KwOpaque
                | Self::KwU
                | Self::KwCx
                | Self::KwMeasure
                | Self::KwReset
                | Self::KwBarrier
                | Self::KwIf
                | Self::KwPi
                | Self::KwSin
                | Self::KwCos
                | Self::KwTan
                | Self::KwExp
                | Self::KwLn
                | Self::KwSqrt
        )
    }

    /// Returns a short human-readable description used in diagnostics.
    pub const fn describe(self) -> &'static str {
        match self {
            Self::KwOpenQasm => "`OPENQASM`",
            Self::KwInclude => "`include`",
            Self::KwQReg => "`qreg`",
            Self::KwCReg => "`creg`",
            Self::KwGate => "`gate`",
            Self::KwOpaque => "`opaque`",
            Self::KwU => "`U`",
            Self::KwCx => "`CX`",
            Self::KwMeasure => "`measure`",
            Self::KwReset => "`reset`",
            Self::KwBarrier => "`barrier`",
            Self::KwIf => "`if`",
            Self::KwPi => "`pi`",
            Self::KwSin => "`sin`",
            Self::KwCos => "`cos`",
            Self::KwTan => "`tan`",
            Self::KwExp => "`exp`",
            Self::KwLn => "`ln`",
            Self::KwSqrt => "`sqrt`",
            Self::Semi => "`;`",
            Self::Comma => "`,`",
            Self::LParen => "`(`",
            Self::RParen => "`)`",
            Self::LBracket => "`[`",
            Self::RBracket => "`]`",
            Self::LBrace => "`{`",
            Self::RBrace => "`}`",
            Self::Arrow => "`->`",
            Self::EqEq => "`==`",
            Self::Plus => "`+`",
            Self::Minus => "`-`",
            Self::Star => "`*`",
            Self::Slash => "`/`",
            Self::Caret => "`^`",
            Self::Ident => "identifier",
            Self::Integer => "integer literal",
            Self::Real => "real literal",
            Self::String => "string literal",
            Self::Unknown => "unknown token",
            Self::Eof => "end of file",
        }
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.describe())
    }
}

/// A token; variable-length text is recovered by slicing the source with `span`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    /// Lexical category of the token.
    pub kind: TokenKind,
    /// Source byte span covering the token.
    pub span: Span,
}

/// A `//` line comment, collected out of band for tooling.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Comment {
    /// Raw text including the `//` prefix and excluding the line terminator.
    pub text: String,
    /// Source byte span covering the comment (excluding the line terminator).
    pub span: Span,
}

/// Result of lexing a single source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexOutput {
    /// Tokens in source order, always terminated by a single `Eof` token.
    pub tokens: Vec<Token>,
    /// `//` line comments collected out of band in source order.
    pub comments: Vec<Comment>,
    /// Lexical diagnostics emitted while scanning.
    pub diagnostics: Vec<Diagnostic>,
}

impl LexOutput {
    /// Returns `true` if any diagnostic has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Renders all diagnostics as plain text for a single root source (`SourceId::ROOT`).
    ///
    /// Callers who lexed with a non-root [`qasmkit_common::SourceId`] via
    /// [`crate::lex_in_source`] should render against their shared [`SourceMap`]
    /// using [`qasmkit_common::render_diagnostics_with`].
    pub fn render_diagnostics(&self, source_name: &str, source: &str) -> String {
        self.render_diagnostics_with(source_name, source, &RenderOptions::plain())
    }

    /// Renders all diagnostics with `options` for a single root source (`SourceId::ROOT`).
    pub fn render_diagnostics_with(
        &self,
        source_name: &str,
        source: &str,
        options: &RenderOptions,
    ) -> String {
        let mut sources = SourceMap::new();
        let _ = sources.add_file(source_name, source);
        render_diagnostics_with(&self.diagnostics, &sources, options)
    }
}
