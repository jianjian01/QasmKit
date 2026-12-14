//! Single-file recursive descent and Pratt parsing.

use qasmkit_common::{Diagnostic, Label, SourceId, Span};

use crate::{
    ParseOptions,
    ast::*,
    lexer::{self, Token, TokenKind},
};

mod expr;
pub(crate) use expr::precedence;
mod stmt;
#[cfg(test)]
mod tests;

/// A recoverable syntax tree together with the original token stream.
#[derive(Clone, Debug)]
pub struct ParseOutput {
    /// Includes complete statements recovered after malformed input.
    pub program: Program,
    /// Includes comments and whitespace, in source order.
    pub tokens: Vec<Token>,
    /// Lexical and syntax diagnostics, subject to the shared diagnostic limit.
    pub diagnostics: Vec<Diagnostic>,
    /// Records errors even when no diagnostic can be stored.
    pub failed: bool,
    /// Some input, syntax or diagnostics were omitted due to a resource limit.
    pub truncated: bool,
}

impl ParseOutput {
    /// Returns `true` if parsing failed or emitted any error diagnostic.
    pub fn has_errors(&self) -> bool {
        self.failed
            || self
                .diagnostics
                .iter()
                .any(|d| d.severity == qasmkit_common::Severity::Error)
    }
}

/// Parse a standalone file using the default version and budgets.
pub fn parse(source: &str) -> ParseOutput {
    parse_with_options(source, &ParseOptions::default())
}

/// Parse a standalone file with the specified version policy and budgets.
pub fn parse_with_options(source: &str, options: &ParseOptions) -> ParseOutput {
    parse_in_source(source, SourceId::ROOT, options)
}

/// Parse a standalone file, using `id` for all locations.
pub fn parse_in_source(source: &str, id: SourceId, options: &ParseOptions) -> ParseOutput {
    run(source, id, options, false)
}

/// Parse a headerless include fragment inheriting `options.default_version`.
pub fn parse_include(source: &str, id: SourceId, options: &ParseOptions) -> ParseOutput {
    run(source, id, options, true)
}

type Parsed<T> = Result<T, ()>;

struct Parser<'a> {
    source: &'a str,
    options: &'a ParseOptions,
    output: ParseOutput,
    eof: Span,
    pos: usize,
    end: usize,
    nodes: usize,
    heights: Vec<usize>,
    steps: usize,
    halted: bool,
}

impl<'a> Parser<'a> {
    fn token(&self) -> Option<Token> {
        self.output.tokens.get(self.pos).copied()
    }

    fn span(&self) -> Span {
        self.token().map_or(self.eof, |t| t.span)
    }

    fn insertion(&self) -> Span {
        let span = self.span();
        Span {
            end: span.start,
            ..span
        }
    }

    fn text(&self) -> &'a str {
        self.source
            .get(self.span().byte_range())
            .unwrap_or_default()
    }

    fn is(&self, kind: TokenKind) -> bool {
        self.token().is_some_and(|t| t.kind == kind)
    }

    fn report(&mut self, code: &str, span: Span, message: &str, open: Option<Span>) {
        self.output.failed = true;
        let diagnostics = &mut self.output.diagnostics;
        if diagnostics.len() >= self.options.max_diagnostics || diagnostics.try_reserve(1).is_err()
        {
            self.output.truncated = true;
            return;
        }
        let mut error = Diagnostic::error(message)
            .with_code(code)
            .with_label(Label::primary(span));
        if let Some(open) = open {
            error = error.with_secondary_label(
                open,
                if code == "Q3V001" {
                    "version declared here"
                } else {
                    "opened here"
                },
            );
        }
        diagnostics.push(error);
    }

    fn limit(&mut self, message: &str) {
        if !self.halted {
            self.report("Q3R001", self.span(), message, None);
            self.halted = true;
            self.output.truncated = true;
        }
    }

    fn step(&mut self) -> Parsed<()> {
        if self.steps >= self.options.max_steps || self.halted {
            self.limit("parser step limit exceeded");
            return Err(());
        }
        self.steps += 1;
        Ok(())
    }

    fn trivia(&mut self) -> Parsed<()> {
        while self.token().is_some_and(Token::is_trivia) {
            self.step()?;
            self.pos += 1;
        }
        Ok(())
    }

    fn bump(&mut self) -> Parsed<Span> {
        let token = self.token().ok_or(())?;
        self.step()?;
        self.pos += 1;
        self.end = self.pos;
        self.trivia()?;
        Ok(token.span)
    }

    fn eat(&mut self, text: &str) -> Parsed<bool> {
        if self.text() != text {
            return Ok(false);
        }
        self.bump()?;
        Ok(true)
    }

    fn expect(&mut self, text: &str) -> Parsed<Span> {
        if self.text() == text {
            self.bump()
        } else {
            self.report(
                "Q3P002",
                self.insertion(),
                &format!("expected `{text}`"),
                None,
            );
            Err(())
        }
    }

    fn close(&mut self, open: Span, text: &str) -> Parsed<()> {
        if !self.eat(text)? {
            self.report(
                "Q3P001",
                self.insertion(),
                &format!("expected `{text}`"),
                Some(open),
            );
        }
        Ok(())
    }

    fn ident(&mut self) -> Parsed<Span> {
        if self.is(TokenKind::Identifier) {
            self.bump()
        } else {
            self.report("Q3P003", self.insertion(), "expected identifier", None);
            Err(())
        }
    }

    fn node(&mut self) -> Parsed<()> {
        if self.nodes >= self.options.max_nodes {
            self.limit("syntax node limit exceeded");
            return Err(());
        }
        self.nodes += 1;
        Ok(())
    }

    fn push<T>(&mut self, list: &mut Vec<T>, item: T) -> Parsed<()> {
        list.try_reserve(1)
            .map_err(|_| self.limit("syntax allocation failed"))?;
        list.push(item);
        Ok(())
    }
}

fn run(source: &str, id: SourceId, options: &ParseOptions, fragment: bool) -> ParseOutput {
    let lex = lexer::scan(source, id, options, fragment);
    let end = lex.tokens.last().map_or(0, |t| t.span.end);
    let mut parser = Parser {
        source,
        options,
        eof: Span::new(id, end, end),
        pos: 0,
        end: 0,
        nodes: 0,
        steps: 0,
        halted: false,
        heights: Vec::new(),
        output: ParseOutput {
            program: Program {
                version: lex.version,
                header: None,
                roots: Vec::new(),
                stmts: Vec::new(),
                exprs: Vec::new(),
            },
            tokens: lex.tokens,
            diagnostics: lex.diagnostics,
            failed: lex.failed,
            truncated: lex.truncated,
        },
    };
    let _ = parser.file();
    parser.output
}

impl Parser<'_> {
    fn file(&mut self) -> Parsed<()> {
        self.trivia()?;
        if self.text() == "OPENQASM" {
            let start = self.pos;
            self.bump()?;
            if self.is(TokenKind::Version) || self.is(TokenKind::Error) {
                self.bump()?;
            }
            let _ = self.expect(";");
            self.output.program.header = Some(self.range(start));
        }
        while self.token().is_some() {
            let id = self.statement(0)?;
            self.output
                .program
                .roots
                .try_reserve(1)
                .map_err(|_| self.limit("syntax allocation failed"))?;
            self.output.program.roots.push(id);
        }
        Ok(())
    }

    fn range(&self, start: usize) -> Span {
        if self.end <= start {
            return self.insertion();
        }
        Span::new(
            self.eof.source,
            self.output.tokens[start].span.start,
            self.output.tokens[self.end - 1].span.end,
        )
    }

    fn name(&mut self) -> Parsed<Name> {
        let text = self.text();
        let span = self.ident()?;
        Ok(Name {
            text: text.to_owned(),
            span,
        })
    }

    fn depth(&mut self, depth: usize) -> Parsed<()> {
        // Keep a stack bound even when the caller disables the configurable limit.
        if depth >= self.options.max_depth.min(48) {
            self.report("Q3R001", self.span(), "parser nesting limit exceeded", None);
            self.output.truncated = true;
            return Err(());
        }
        Ok(())
    }
}
