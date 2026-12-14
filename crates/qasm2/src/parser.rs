//! Hand-written recursive-descent and Pratt parser for OpenQASM 2.
//!
//! Parsing never panics on malformed input: diagnostics are collected and
//! synchronized to delimiter or statement boundaries with strict cursor
//! progress. Angle expressions enforce both actual constructed tree depth and
//! total node count limits so downstream recursive traversals stay bounded.

use qasmkit_common::{SourceId, Span, Version};

use crate::ast::{
    Argument, BinaryOp, CxGateOp, Expr, GateCallOp, GateDecl, GateOp, Ident, IfCondition,
    IncludeParseOutput, IntLiteral, MathFunc, OpaqueDecl, ParseOutput, Program, QOp, RealLiteral,
    Stmt, UGateOp, UnaryOp, VersionHeader,
};
use crate::diagnostic::{self as diag, error, error_labeled};
use crate::lexer;
use crate::options::ParseOptions;
use crate::token::{Token, TokenKind};

/// Right binding power of prefix unary operators (`-` and lenient `+`).
pub(crate) const PREFIX_UNARY_R_BP: u8 = 5;

/// Returns the `(left_bp, right_bp)` Pratt binding powers for a binary operator.
pub(crate) const fn binary_binding_power(op: BinaryOp) -> (u8, u8) {
    match op {
        BinaryOp::Add | BinaryOp::Sub => (1, 2),
        BinaryOp::Mul | BinaryOp::Div => (3, 4),
        BinaryOp::Pow => (7, 6),
    }
}

/// Parses a main OpenQASM 2 program registered as `source_id`.
pub(crate) fn parse_program(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
    limit: usize,
) -> (ParseOutput, Vec<Token>, usize) {
    let (lexed, remaining) = lexer::scan(source_id, source, options, limit);
    let Some(remaining) = remaining else {
        let span = Span::new(source_id, 0, 0);
        return (
            ParseOutput {
                program: Program {
                    version: None,
                    statements: Vec::new(),
                    span,
                },
                comments: Vec::new(),
                diagnostics: lexed.diagnostics,
            },
            lexed.tokens,
            0,
        );
    };
    let mut parser = Parser {
        src: source,
        tokens: lexed.tokens,
        pos: 0,
        options,
        diagnostics: lexer::ParseDiagnostics {
            entries: lexed.diagnostics,
            limit,
        },
        last_expect_error_pos: None,
    };
    let program = parser.parse_main();
    (
        ParseOutput {
            program,
            comments: lexed.comments,
            diagnostics: parser.diagnostics.entries,
        },
        parser.tokens,
        remaining,
    )
}

/// Parses an included OpenQASM 2 file (`statement*`) registered as `source_id`.
pub(crate) fn parse_include(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
) -> IncludeParseOutput {
    parse_include_with_limit(source_id, source, options, usize::MAX).0
}

pub(crate) fn parse_include_with_limit(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
    limit: usize,
) -> (IncludeParseOutput, Option<usize>) {
    let (lexed, remaining) = lexer::scan(source_id, source, options, limit);
    let mut parser = Parser {
        src: source,
        tokens: lexed.tokens,
        pos: 0,
        options,
        diagnostics: lexer::ParseDiagnostics {
            entries: lexed.diagnostics,
            limit,
        },
        last_expect_error_pos: None,
    };
    let statements = parser.parse_stmt_list(StmtContext::Include);
    (
        IncludeParseOutput {
            statements,
            comments: lexed.comments,
            diagnostics: parser.diagnostics.entries,
        },
        remaining,
    )
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum StmtContext {
    MainWithVersion,
    MainWithoutVersion,
    Include,
}

enum ArgOutcome {
    Ok(Argument),
    DisallowedIndex,
    Invalid,
}

struct ListResult<T> {
    items: Vec<T>,
    ok: bool,
    syntax_error: bool,
}

#[derive(Copy, Clone)]
enum LimitKind {
    Depth,
    Nodes,
}

struct ExprBudget {
    start_pos: usize,
    start_span: Span,
    max_depth: u32,
    max_nodes: usize,
    node_count: usize,
    open_parens: usize,
    overflowed: bool,
}

struct Parser<'a> {
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    options: &'a ParseOptions,
    diagnostics: lexer::ParseDiagnostics,
    last_expect_error_pos: Option<usize>,
}

impl<'a> Parser<'a> {
    fn parse_main(&mut self) -> Program {
        let version = if self.at(TokenKind::KwOpenQasm) {
            Some(self.parse_version_header())
        } else {
            if !self.options.allow_missing_version {
                self.diagnostics.push(error(
                    diag::Q2P001,
                    "missing `OPENQASM 2.0;` version header",
                    self.current().span,
                ));
            }
            None
        };

        let initial_ctx = if version.is_some() {
            StmtContext::MainWithVersion
        } else {
            StmtContext::MainWithoutVersion
        };
        let statements = self.parse_stmt_list(initial_ctx);
        let eof = self.eof_span();
        if !self.options.allow_empty_program
            && !statements
                .iter()
                .any(|stmt| !matches!(stmt, Stmt::Empty(_)))
        {
            self.diagnostics.push(error(
                diag::Q2P005,
                "program must contain at least one statement",
                eof,
            ));
        }

        let first = version
            .as_ref()
            .map(|v| v.span)
            .or_else(|| statements.first().map(Stmt::span));
        let last = statements
            .last()
            .map(Stmt::span)
            .or_else(|| version.as_ref().map(|v| v.span));
        let span = match (first, last) {
            (Some(start), Some(end)) => start.merge_or_self(end),
            _ => eof,
        };

        Program {
            version,
            statements,
            span,
        }
    }

    fn parse_stmt_list(&mut self, mut ctx: StmtContext) -> Vec<Stmt> {
        let mut statements = Vec::new();
        while !self.at_eof() {
            let start_pos = self.pos;
            statements.push(self.parse_stmt(&mut ctx));
            debug_assert!(self.pos > start_pos, "statement parser must advance");
        }
        statements
    }

    fn parse_version_header(&mut self) -> VersionHeader {
        let start_pos = self.pos;
        let kw = self.advance();
        let (raw, version, missing_version) = match self.kind() {
            TokenKind::Real => {
                let tok = self.advance();
                let raw = self.slice(tok.span).to_owned();
                let parsed = self.validate_real_version(&raw, tok.span);
                (raw, parsed, false)
            }
            TokenKind::Integer => {
                let tok = self.advance();
                let raw = self.slice(tok.span).to_owned();
                let parsed = self.validate_int_version(&raw, tok.span);
                (raw, parsed, false)
            }
            TokenKind::Unknown => {
                self.advance();
                (String::new(), None, false)
            }
            other => {
                self.diagnostics.push(error(
                    diag::Q2P009,
                    format!("expected version number, found {other}"),
                    self.current().span,
                ));
                (String::new(), None, true)
            }
        };

        if self.eat(TokenKind::Semi).is_none() {
            if !missing_version && !self.at(TokenKind::Unknown) {
                self.expect_error("`;`");
            }
            if !self.at_newline_ident() {
                self.sync_top_after_error();
            }
        }

        VersionHeader {
            raw,
            version,
            span: self.span_since(start_pos, kw.span),
        }
    }

    fn validate_real_version(&mut self, raw: &str, span: Span) -> Option<Version> {
        let preview = lexer::format_diagnostic_snippet(raw, false);
        let Some(ver) = parse_strict_real_version(raw) else {
            self.diagnostics.push(
                error(
                    diag::Q2P003,
                    format!("invalid or unsupported OpenQASM version `{preview}`"),
                    span,
                )
                .with_note("expected `2.0`"),
            );
            return None;
        };
        if ver.major != 2 || ver.minor != Some(0) {
            self.diagnostics.push(
                error(
                    diag::Q2P003,
                    format!("unsupported OpenQASM version `{preview}`"),
                    span,
                )
                .with_note("only OpenQASM 2.0 is supported"),
            );
        }
        Some(ver)
    }

    fn validate_int_version(&mut self, raw: &str, span: Span) -> Option<Version> {
        if !is_canonical_uint(raw) {
            // Leading-zero integers already carry `Q2L002` from the lexer.
            return None;
        }
        let preview = lexer::format_diagnostic_snippet(raw, false);
        let Ok(major) = raw.parse::<u32>() else {
            self.diagnostics.push(
                error(
                    diag::Q2P003,
                    format!("invalid or unsupported OpenQASM version `{preview}`"),
                    span,
                )
                .with_note("expected `2.0`"),
            );
            return None;
        };
        let ver = Version::major_only(major);
        if major != 2 {
            self.diagnostics.push(
                error(
                    diag::Q2P003,
                    format!("unsupported OpenQASM version `{preview}`"),
                    span,
                )
                .with_note("only OpenQASM 2.0 is supported"),
            );
        } else if !self.options.allow_integer_version {
            self.diagnostics.push(
                error(
                    diag::Q2P002,
                    "integer OpenQASM version number is not allowed",
                    span,
                )
                .with_note("write `OPENQASM 2.0;` instead"),
            );
        }
        Some(ver)
    }

    fn parse_stmt(&mut self, ctx: &mut StmtContext) -> Stmt {
        let start_pos = self.pos;
        let start_tok = self.current();
        match start_tok.kind {
            TokenKind::Semi => {
                self.advance();
                if !self.options.allow_empty_statements {
                    self.diagnostics.push(error(
                        diag::Q2P006,
                        "empty statement is not allowed",
                        start_tok.span,
                    ));
                }
                Stmt::Empty(start_tok.span)
            }
            TokenKind::KwOpenQasm => {
                self.advance();
                let message = match *ctx {
                    StmtContext::Include => "version header is not allowed in an included file",
                    StmtContext::MainWithVersion => "duplicate `OPENQASM` version header",
                    StmtContext::MainWithoutVersion => {
                        *ctx = StmtContext::MainWithVersion;
                        "version header must appear at the start of the program"
                    }
                };
                self.diagnostics
                    .push(error(diag::Q2P004, message, start_tok.span));
                self.sync_top_after_error();
                Stmt::Error(self.span_since(start_pos, start_tok.span))
            }
            TokenKind::KwInclude => self.parse_include_stmt(),
            TokenKind::KwQReg => self.parse_reg_decl(true),
            TokenKind::KwCReg => self.parse_reg_decl(false),
            TokenKind::KwGate => self.parse_gate_decl(),
            TokenKind::KwOpaque => self.parse_opaque_decl(),
            TokenKind::KwU => Stmt::QOp(self.parse_u_qop()),
            TokenKind::KwCx => Stmt::QOp(self.parse_cx_qop()),
            TokenKind::Ident => Stmt::QOp(self.parse_gate_call_qop()),
            TokenKind::KwMeasure => Stmt::QOp(self.parse_measure()),
            TokenKind::KwReset => Stmt::QOp(self.parse_reset()),
            TokenKind::KwBarrier => self.parse_top_barrier(),
            TokenKind::KwIf => self.parse_if_stmt(),
            TokenKind::Unknown => {
                self.advance();
                self.sync_top_after_error();
                Stmt::Error(self.span_since(start_pos, start_tok.span))
            }
            other => {
                self.diagnostics.push(error(
                    diag::Q2P009,
                    format!("expected statement, found {other}"),
                    start_tok.span,
                ));
                self.advance();
                self.sync_top_after_error();
                Stmt::Error(self.span_since(start_pos, start_tok.span))
            }
        }
    }

    fn parse_include_stmt(&mut self) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        let (path, path_span) = match self.kind() {
            TokenKind::String => {
                let tok = self.advance();
                (unquote_string(self.slice(tok.span)), tok.span)
            }
            TokenKind::Unknown => {
                self.advance();
                self.sync_top_after_error();
                return Stmt::Error(self.span_since(start_pos, kw.span));
            }
            _ => {
                self.expect_error("include path string literal");
                self.sync_top_after_error();
                return Stmt::Error(self.span_since(start_pos, kw.span));
            }
        };
        if self.finish_stmt_semi(false, true) {
            Stmt::Include {
                path,
                path_span,
                span: self.span_since(start_pos, kw.span),
            }
        } else {
            Stmt::Error(self.span_since(start_pos, kw.span))
        }
    }

    fn parse_reg_decl(&mut self, is_quantum: bool) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        let Some(name) = self.expect_ident("register name") else {
            self.sync_top_after_error();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        };
        if !self.expect(TokenKind::LBracket) {
            self.sync_top_after_error();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        }
        let Some(size) = self.expect_int("register size") else {
            self.sync_top_after_error();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        };
        if !self.expect(TokenKind::RBracket) {
            self.sync_top_after_error();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        }
        if !self.finish_stmt_semi(false, true) {
            return Stmt::Error(self.span_since(start_pos, kw.span));
        }
        let span = self.span_since(start_pos, kw.span);
        if is_quantum {
            Stmt::QReg { name, size, span }
        } else {
            Stmt::CReg { name, size, span }
        }
    }

    fn parse_gate_decl(&mut self) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        let Some(name) = self.expect_ident("gate name") else {
            self.sync_top_decl_or_block();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        };
        let (params, has_param_parens, params_ok) = self.parse_opt_param_list();
        let (qubits, qubits_ok) = if !params_ok
            && (self.at(TokenKind::LBrace) || self.at_list_hard_stop(TokenKind::LBrace, false))
        {
            (Vec::new(), false)
        } else {
            let res = self.parse_ident_list("qubit parameter", false, TokenKind::LBrace, false);
            (res.items, res.ok)
        };
        let open_brace = match self.eat(TokenKind::LBrace) {
            Some(tok) => tok,
            None => {
                if qubits_ok && !self.at(TokenKind::Unknown) {
                    self.expect_error("`{`");
                }
                self.sync_top_decl_or_block();
                return Stmt::Error(self.span_since(start_pos, kw.span));
            }
        };

        let mut body = Vec::new();
        while !self.at(TokenKind::RBrace) && !self.at_eof() {
            let iter_start = self.pos;
            body.push(self.parse_gate_op());
            debug_assert!(self.pos > iter_start, "gate body parser must advance");
        }

        let body_closed = if self.eat(TokenKind::RBrace).is_some() {
            true
        } else {
            self.diagnostics.push(
                error_labeled(
                    diag::Q2P009,
                    "expected `}` to close gate body, found end of file",
                    self.current().span,
                    "missing closing `}`",
                )
                .with_secondary_label(open_brace.span, "gate body opened here"),
            );
            false
        };

        let span = self.span_since(start_pos, kw.span);
        if params_ok && qubits_ok && body_closed {
            Stmt::Gate(GateDecl {
                name,
                params,
                has_param_parens,
                qubits,
                body,
                span,
            })
        } else {
            Stmt::Error(span)
        }
    }

    fn parse_opaque_decl(&mut self) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        let Some(name) = self.expect_ident("opaque gate name") else {
            self.sync_top_after_error();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        };
        let (params, has_param_parens, params_ok) = self.parse_opt_param_list();
        let (qubits, qubits_ok, qubits_syntax_error) = if !params_ok
            && (self.at(TokenKind::Semi) || self.at_list_hard_stop(TokenKind::Semi, false))
        {
            (Vec::new(), false, true)
        } else {
            let res = self.parse_ident_list("qubit parameter", false, TokenKind::Semi, false);
            (res.items, res.ok, res.syntax_error)
        };
        let semi_ok = self.finish_stmt_semi(false, !qubits_syntax_error);
        let span = self.span_since(start_pos, kw.span);
        if params_ok && qubits_ok && semi_ok {
            Stmt::Opaque(OpaqueDecl {
                name,
                params,
                has_param_parens,
                qubits,
                span,
            })
        } else {
            Stmt::Error(span)
        }
    }

    fn parse_opt_param_list(&mut self) -> (Vec<Ident>, bool, bool) {
        if self.eat(TokenKind::LParen).is_none() {
            return (Vec::new(), false, true);
        }
        let params = self.parse_ident_list("parameter name", true, TokenKind::RParen, false);
        let closed = self.eat(TokenKind::RParen).is_some();
        if !closed && params.ok && !self.at(TokenKind::Unknown) {
            self.expect_error("`)`");
        }
        (params.items, true, params.ok && closed)
    }

    fn parse_gate_op(&mut self) -> GateOp {
        let start_pos = self.pos;
        let start_tok = self.current();
        match start_tok.kind {
            TokenKind::KwU => match self.parse_u_op(false) {
                Some(op) => GateOp::UGate(op),
                None => GateOp::Error(self.span_since(start_pos, start_tok.span)),
            },
            TokenKind::KwCx => match self.parse_cx_op(false) {
                Some(op) => GateOp::CxGate(op),
                None => GateOp::Error(self.span_since(start_pos, start_tok.span)),
            },
            TokenKind::Ident => match self.parse_gate_call_op(false) {
                Some(op) => GateOp::GateCall(op),
                None => GateOp::Error(self.span_since(start_pos, start_tok.span)),
            },
            TokenKind::KwBarrier => self.parse_gate_barrier(),
            TokenKind::KwMeasure
            | TokenKind::KwReset
            | TokenKind::KwIf
            | TokenKind::KwInclude
            | TokenKind::KwQReg
            | TokenKind::KwCReg
            | TokenKind::KwGate
            | TokenKind::KwOpaque
            | TokenKind::KwOpenQasm => {
                self.diagnostics.push(error(
                    diag::Q2P011,
                    format!("{} is not allowed inside a gate body", start_tok.kind),
                    start_tok.span,
                ));
                self.advance();
                if start_tok.kind == TokenKind::KwIf {
                    self.sync_gate_after_disallowed_if();
                } else {
                    self.sync_gate_after_disallowed(start_tok.kind);
                }
                GateOp::Error(self.span_since(start_pos, start_tok.span))
            }
            TokenKind::Semi => {
                self.diagnostics.push(error(
                    diag::Q2P009,
                    "empty statement `;` is not allowed inside a gate body",
                    start_tok.span,
                ));
                self.advance();
                GateOp::Error(start_tok.span)
            }
            TokenKind::Unknown => {
                self.advance();
                self.sync_gate_after_error();
                GateOp::Error(self.span_since(start_pos, start_tok.span))
            }
            other => {
                self.diagnostics.push(error(
                    diag::Q2P009,
                    format!("expected gate operation, found {other}"),
                    start_tok.span,
                ));
                self.advance();
                self.sync_gate_after_error();
                GateOp::Error(self.span_since(start_pos, start_tok.span))
            }
        }
    }

    fn parse_u_qop(&mut self) -> QOp {
        let start_pos = self.pos;
        let start_span = self.current().span;
        match self.parse_u_op(true) {
            Some(op) => QOp::UGate(op),
            None => QOp::Error(self.span_since(start_pos, start_span)),
        }
    }

    fn parse_cx_qop(&mut self) -> QOp {
        let start_pos = self.pos;
        let start_span = self.current().span;
        match self.parse_cx_op(true) {
            Some(op) => QOp::CxGate(op),
            None => QOp::Error(self.span_since(start_pos, start_span)),
        }
    }

    fn parse_gate_call_qop(&mut self) -> QOp {
        let start_pos = self.pos;
        let start_span = self.current().span;
        match self.parse_gate_call_op(true) {
            Some(op) => QOp::GateCall(op),
            None => QOp::Error(self.span_since(start_pos, start_span)),
        }
    }

    fn parse_u_op(&mut self, allow_index: bool) -> Option<UGateOp> {
        let in_gate = !allow_index;
        let start_pos = self.pos;
        let kw = self.advance();
        if !self.expect(TokenKind::LParen) {
            self.sync_after_error(in_gate);
            return None;
        }
        let (params, params_ok) = self.parse_exp_list(false);
        if !self.expect_closing_paren(params_ok) {
            self.sync_after_error(in_gate);
            return None;
        }
        let target = match self.parse_argument("qubit argument", allow_index) {
            ArgOutcome::Ok(arg) => Some(arg),
            ArgOutcome::DisallowedIndex => None,
            ArgOutcome::Invalid => {
                self.sync_after_error(in_gate);
                return None;
            }
        };
        let semi_ok = self.finish_stmt_semi(in_gate, true);
        if params_ok && semi_ok {
            target.map(|target| UGateOp {
                params,
                target,
                span: self.span_since(start_pos, kw.span),
            })
        } else {
            None
        }
    }

    fn parse_cx_op(&mut self, allow_index: bool) -> Option<CxGateOp> {
        let in_gate = !allow_index;
        let start_pos = self.pos;
        let kw = self.advance();
        let mut ok = true;
        if self.at(TokenKind::LParen) {
            self.diagnostics.push(
                error(
                    diag::Q2P009,
                    "`CX` does not accept parameter parentheses",
                    self.current().span,
                )
                .with_note("remove the `(...)` parameter list"),
            );
            let _ = self.skip_balanced_parens();
            ok = false;
        }
        let control = match self.parse_argument("control qubit argument", allow_index) {
            ArgOutcome::Ok(arg) => Some(arg),
            ArgOutcome::DisallowedIndex => {
                ok = false;
                None
            }
            ArgOutcome::Invalid => {
                self.sync_after_error(in_gate);
                return None;
            }
        };
        if !self.expect(TokenKind::Comma) {
            self.sync_after_error(in_gate);
            return None;
        }
        let target = match self.parse_argument("target qubit argument", allow_index) {
            ArgOutcome::Ok(arg) => Some(arg),
            ArgOutcome::DisallowedIndex => {
                ok = false;
                None
            }
            ArgOutcome::Invalid => {
                self.sync_after_error(in_gate);
                return None;
            }
        };
        if self.at(TokenKind::Comma) {
            self.diagnostics.push(error(
                diag::Q2P009,
                "`CX` expects exactly two qubit arguments",
                self.current().span,
            ));
            self.sync_after_error(in_gate);
            return None;
        }
        let semi_ok = self.finish_stmt_semi(in_gate, true);
        if ok && semi_ok {
            Some(CxGateOp {
                control: control?,
                target: target?,
                span: self.span_since(start_pos, kw.span),
            })
        } else {
            None
        }
    }

    fn parse_gate_call_op(&mut self, allow_index: bool) -> Option<GateCallOp> {
        let in_gate = !allow_index;
        let start_pos = self.pos;
        let name_tok = self.advance();
        let name = Ident {
            name: self.slice(name_tok.span).to_owned(),
            span: name_tok.span,
        };
        let (params, has_param_parens, params_ok) = if self.eat(TokenKind::LParen).is_some() {
            let (params, list_ok) = self.parse_exp_list(true);
            if !self.expect_closing_paren(list_ok) {
                self.sync_after_error(in_gate);
                return None;
            }
            (params, true, list_ok)
        } else {
            (Vec::new(), false, true)
        };
        let qubits = self.parse_arg_list(false, allow_index);
        let semi_ok = self.finish_stmt_semi(in_gate, !qubits.syntax_error);
        if params_ok && qubits.ok && semi_ok {
            Some(GateCallOp {
                name,
                params,
                has_param_parens,
                qubits: qubits.items,
                span: self.span_since(start_pos, name_tok.span),
            })
        } else {
            None
        }
    }

    fn parse_measure(&mut self) -> QOp {
        let start_pos = self.pos;
        let kw = self.advance();
        let ArgOutcome::Ok(qubit) = self.parse_argument("qubit argument", true) else {
            self.sync_top_after_error();
            return QOp::Error(self.span_since(start_pos, kw.span));
        };
        if !self.expect(TokenKind::Arrow) {
            self.sync_top_after_error();
            return QOp::Error(self.span_since(start_pos, kw.span));
        }
        let ArgOutcome::Ok(clbit) = self.parse_argument("classical argument", true) else {
            self.sync_top_after_error();
            return QOp::Error(self.span_since(start_pos, kw.span));
        };
        let semi_ok = self.finish_stmt_semi(false, true);
        let span = self.span_since(start_pos, kw.span);
        if semi_ok {
            QOp::Measure { qubit, clbit, span }
        } else {
            QOp::Error(span)
        }
    }

    fn parse_reset(&mut self) -> QOp {
        let start_pos = self.pos;
        let kw = self.advance();
        let ArgOutcome::Ok(target) = self.parse_argument("qubit argument", true) else {
            self.sync_top_after_error();
            return QOp::Error(self.span_since(start_pos, kw.span));
        };
        let semi_ok = self.finish_stmt_semi(false, true);
        let span = self.span_since(start_pos, kw.span);
        if semi_ok {
            QOp::Reset { target, span }
        } else {
            QOp::Error(span)
        }
    }

    fn parse_top_barrier(&mut self) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        let qubits = self.parse_arg_list(true, true);
        let semi_ok = self.finish_stmt_semi(false, !qubits.syntax_error);
        let span = self.span_since(start_pos, kw.span);
        if !qubits.ok || !semi_ok {
            return Stmt::Error(span);
        }
        if qubits.items.is_empty() && !self.options.allow_empty_barrier {
            self.diagnostics.push(error(
                diag::Q2P008,
                "`barrier` without qubit arguments is not allowed",
                span,
            ));
        }
        Stmt::Barrier {
            qubits: qubits.items,
            span,
        }
    }

    fn parse_gate_barrier(&mut self) -> GateOp {
        let start_pos = self.pos;
        let kw = self.advance();
        let qubits = self.parse_ident_list("qubit parameter", true, TokenKind::Semi, true);
        let semi_ok = self.finish_stmt_semi(true, !qubits.syntax_error);
        let span = self.span_since(start_pos, kw.span);
        if !qubits.ok || !semi_ok {
            return GateOp::Error(span);
        }
        if qubits.items.is_empty() && !self.options.allow_empty_barrier {
            self.diagnostics.push(error(
                diag::Q2P008,
                "`barrier` without qubit arguments is not allowed",
                span,
            ));
        }
        GateOp::Barrier {
            qubits: qubits.items,
            span,
        }
    }

    fn parse_if_stmt(&mut self) -> Stmt {
        let start_pos = self.pos;
        let kw = self.advance();
        if !self.expect(TokenKind::LParen) {
            self.sync_top_decl_or_block();
            return Stmt::Error(self.span_since(start_pos, kw.span));
        }

        let mut cond_ok = true;
        let register = self.expect_ident("classical register name");
        if let Some(reg) = &register {
            if self.at(TokenKind::LBracket) {
                let end = self.consume_disallowed_index(reg.span, true);
                self.diagnostics.push(
                    error(
                        diag::Q2P012,
                        "cannot index a classical register in an `if` condition",
                        reg.span.merge_or_self(end),
                    )
                    .with_note("OpenQASM 2 compares an entire classical register"),
                );
                cond_ok = false;
            }
        } else {
            cond_ok = false;
        }

        let mut can_read_value = cond_ok;
        if self.eat(TokenKind::EqEq).is_some() {
            can_read_value = true;
        } else if self.at_single_equals() {
            // The lexer already emitted `Q2L008` hinting at `==`.
            self.advance();
            cond_ok = false;
            can_read_value = true;
        } else if cond_ok || (register.is_some() && self.at(TokenKind::Integer)) {
            if !self.at(TokenKind::Unknown) {
                self.expect_error("`==`");
            }
            cond_ok = false;
            can_read_value = self.at(TokenKind::Integer);
        }

        let value = if can_read_value {
            match self.expect_int("non-negative integer") {
                Some(lit) => Some(lit),
                None => {
                    cond_ok = false;
                    None
                }
            }
        } else {
            None
        };

        let rparen_ok = if self.eat(TokenKind::RParen).is_some() {
            true
        } else {
            if cond_ok && !self.at(TokenKind::Unknown) {
                self.expect_error("`)`");
            }
            cond_ok = false;
            self.sync_to_if_rparen()
        };
        if !rparen_ok {
            self.eat(TokenKind::Semi);
            return Stmt::Error(self.span_since(start_pos, kw.span));
        }

        let op = match self.kind() {
            TokenKind::KwU => Some(self.parse_u_qop()),
            TokenKind::KwCx => Some(self.parse_cx_qop()),
            TokenKind::Ident => Some(self.parse_gate_call_qop()),
            TokenKind::KwMeasure => Some(self.parse_measure()),
            TokenKind::KwReset => Some(self.parse_reset()),
            TokenKind::KwIf => {
                self.diagnostics.push(error(
                    diag::Q2P012,
                    "nested `if` statements are not allowed",
                    self.current().span,
                ));
                // Drain chained `if (...)` prefixes iteratively to avoid stack growth.
                while self.eat(TokenKind::KwIf).is_some() {
                    if self.at(TokenKind::LParen) {
                        let _ = self.skip_balanced_parens();
                    }
                }
                self.recover_invalid_if_body();
                None
            }
            TokenKind::LBrace => {
                self.diagnostics.push(error(
                    diag::Q2P012,
                    "`if` body must be a single quantum operation, not a block",
                    self.current().span,
                ));
                self.skip_balanced_braces();
                None
            }
            TokenKind::KwBarrier
            | TokenKind::KwInclude
            | TokenKind::KwQReg
            | TokenKind::KwCReg
            | TokenKind::KwGate
            | TokenKind::KwOpaque
            | TokenKind::KwOpenQasm => {
                self.diagnostics.push(error(
                    diag::Q2P012,
                    format!(
                        "{} is not allowed as the body of an `if` statement",
                        self.kind()
                    ),
                    self.current().span,
                ));
                self.advance();
                self.sync_top_decl_or_block();
                None
            }
            TokenKind::Semi => {
                self.diagnostics.push(error(
                    diag::Q2P012,
                    "`if` body must be a quantum operation, found `;`",
                    self.current().span,
                ));
                self.advance();
                None
            }
            TokenKind::Unknown => {
                self.advance();
                self.sync_top_after_error();
                None
            }
            other => {
                self.diagnostics.push(error(
                    diag::Q2P012,
                    format!("expected quantum operation after `if` condition, found {other}"),
                    self.current().span,
                ));
                if !self.at_eof() && !self.at(TokenKind::RBrace) {
                    self.advance();
                    self.sync_top_after_error();
                }
                None
            }
        };

        let span = self.span_since(start_pos, kw.span);
        if cond_ok && let (Some(register), Some(value), Some(op)) = (register, value, op) {
            let cond_span = register.span.merge_or_self(value.span);
            Stmt::If {
                condition: IfCondition {
                    register,
                    value,
                    span: cond_span,
                },
                op: Box::new(op),
                span,
            }
        } else {
            Stmt::Error(span)
        }
    }

    fn recover_invalid_if_body(&mut self) {
        if self.at(TokenKind::LBrace) {
            self.skip_balanced_braces();
        } else if self.at_top_stmt_start() && !self.at_eof() {
            self.advance();
            self.sync_top_decl_or_block();
        } else {
            self.sync_top_after_error();
        }
    }

    fn parse_argument(&mut self, expected: &str, allow_index: bool) -> ArgOutcome {
        let Some(name) = self.expect_ident(expected) else {
            return ArgOutcome::Invalid;
        };
        if !self.at(TokenKind::LBracket) {
            return ArgOutcome::Ok(Argument::Register {
                span: name.span,
                name,
            });
        }
        if !allow_index {
            let end = self.consume_disallowed_index(name.span, false);
            self.diagnostics.push(error(
                diag::Q2P010,
                "indexed qubit argument is not allowed inside a gate body",
                name.span.merge_or_self(end),
            ));
            return ArgOutcome::DisallowedIndex;
        }
        self.advance();
        let Some(index) = self.expect_int("bit index") else {
            return ArgOutcome::Invalid;
        };
        let Some(close) = self.eat(TokenKind::RBracket) else {
            if !self.at(TokenKind::Unknown) {
                self.expect_error("`]`");
            }
            return ArgOutcome::Invalid;
        };
        let span = name.span.merge_or_self(close.span);
        ArgOutcome::Ok(Argument::Indexed { name, index, span })
    }

    fn consume_disallowed_index(&mut self, fallback: Span, stop_at_rparen: bool) -> Span {
        let start_pos = self.pos;
        let open = self.advance();
        let mut depth = 1usize;
        while !self.at_eof() {
            match self.kind() {
                TokenKind::LBracket => {
                    depth = depth.saturating_add(1);
                    self.advance();
                }
                TokenKind::RBracket => {
                    let close = self.advance();
                    depth -= 1;
                    if depth == 0 {
                        return close.span;
                    }
                }
                TokenKind::RParen if stop_at_rparen => {
                    self.expect_error("`]`");
                    break;
                }
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => {
                    self.expect_error("`]`");
                    break;
                }
                _ if self.at_top_stmt_start() || self.at_newline_gate_call() => {
                    self.expect_error("`]`");
                    break;
                }
                _ => {
                    self.advance();
                }
            }
        }
        if self.at_eof() {
            self.expect_error("`]`");
        }
        self.span_since(start_pos, open.span.merge_or_self(fallback))
    }

    fn parse_ident_list(
        &mut self,
        item_desc: &str,
        allow_empty: bool,
        closing: TokenKind,
        disallow_index: bool,
    ) -> ListResult<Ident> {
        let mut items = Vec::new();
        if self.at(closing) {
            if allow_empty {
                return ListResult {
                    items,
                    ok: true,
                    syntax_error: false,
                };
            }
            self.expect_error(item_desc);
            return ListResult {
                items,
                ok: false,
                syntax_error: true,
            };
        }
        let mut ok = true;
        let mut syntax_error = false;
        loop {
            let iter_start = self.pos;
            if self.at(TokenKind::Comma) {
                self.expect_error(item_desc);
                ok = false;
                syntax_error = true;
                self.advance();
                if self.at(closing) || self.at_list_hard_stop(closing, disallow_index) {
                    break;
                }
                continue;
            }
            match self.expect_ident(item_desc) {
                Some(ident) => {
                    if disallow_index && self.at(TokenKind::LBracket) {
                        let end = self.consume_disallowed_index(ident.span, false);
                        self.diagnostics.push(error(
                            diag::Q2P010,
                            "indexed qubit argument is not allowed inside a gate body",
                            ident.span.merge_or_self(end),
                        ));
                        ok = false;
                    } else {
                        items.push(ident);
                    }
                }
                None => {
                    ok = false;
                    syntax_error = true;
                    self.sync_in_simple_list(closing, disallow_index);
                    if self.eat(TokenKind::Comma).is_some()
                        && !self.at(closing)
                        && !self.at_list_hard_stop(closing, disallow_index)
                    {
                        debug_assert!(self.pos > iter_start, "list recovery must advance");
                        continue;
                    }
                    break;
                }
            }
            if let Some(comma) = self.eat(TokenKind::Comma) {
                if self.at(closing) {
                    self.check_trailing_comma(comma.span);
                    break;
                }
                if self.at_list_hard_stop(closing, disallow_index) {
                    self.expect_error(item_desc);
                    ok = false;
                    syntax_error = true;
                    break;
                }
            } else if self.at(closing)
                || self.at_list_hard_stop(closing, disallow_index)
                || (closing == TokenKind::Semi && self.at_newline_ident())
            {
                break;
            } else {
                if !self.at(TokenKind::Unknown) {
                    self.expect_error(&format!("`,` or {closing}"));
                }
                ok = false;
                syntax_error = true;
                if self.at(TokenKind::Ident) {
                    debug_assert!(self.pos > iter_start, "ident list parser must advance");
                    continue;
                }
                self.sync_in_simple_list(closing, disallow_index);
                if self.eat(TokenKind::Comma).is_some()
                    && !self.at(closing)
                    && !self.at_list_hard_stop(closing, disallow_index)
                {
                    debug_assert!(self.pos > iter_start, "ident list recovery must advance");
                    continue;
                }
                break;
            }
            debug_assert!(self.pos > iter_start, "ident list parser must advance");
        }
        ListResult {
            items,
            ok,
            syntax_error,
        }
    }

    fn parse_arg_list(&mut self, allow_empty: bool, allow_index: bool) -> ListResult<Argument> {
        let in_gate = !allow_index;
        let closing = TokenKind::Semi;
        let mut items = Vec::new();
        if self.at(closing) {
            if allow_empty {
                return ListResult {
                    items,
                    ok: true,
                    syntax_error: false,
                };
            }
            self.expect_error("qubit argument");
            return ListResult {
                items,
                ok: false,
                syntax_error: true,
            };
        }
        let mut ok = true;
        let mut syntax_error = false;
        loop {
            let iter_start = self.pos;
            if self.at(TokenKind::Comma) {
                self.expect_error("qubit argument");
                ok = false;
                syntax_error = true;
                self.advance();
                if self.at(closing) || self.at_list_hard_stop(closing, in_gate) {
                    break;
                }
                continue;
            }
            match self.parse_argument("qubit argument", allow_index) {
                ArgOutcome::Ok(arg) => items.push(arg),
                ArgOutcome::DisallowedIndex => ok = false,
                ArgOutcome::Invalid => {
                    ok = false;
                    syntax_error = true;
                    self.sync_in_simple_list(closing, in_gate);
                    if self.eat(TokenKind::Comma).is_some()
                        && !self.at(closing)
                        && !self.at_list_hard_stop(closing, in_gate)
                    {
                        debug_assert!(self.pos > iter_start, "arg list recovery must advance");
                        continue;
                    }
                    break;
                }
            }
            if let Some(comma) = self.eat(TokenKind::Comma) {
                if self.at(closing) {
                    self.check_trailing_comma(comma.span);
                    break;
                }
                if self.at_list_hard_stop(closing, in_gate) {
                    self.expect_error("qubit argument");
                    ok = false;
                    syntax_error = true;
                    break;
                }
            } else if self.at(closing)
                || self.at_list_hard_stop(closing, in_gate)
                || self.at_newline_ident()
            {
                break;
            } else {
                if !self.at(TokenKind::Unknown) {
                    self.expect_error("`,` or `;`");
                }
                ok = false;
                syntax_error = true;
                if self.at(TokenKind::Ident) {
                    debug_assert!(self.pos > iter_start, "arg list parser must advance");
                    continue;
                }
                self.sync_in_simple_list(closing, in_gate);
                if self.eat(TokenKind::Comma).is_some()
                    && !self.at(closing)
                    && !self.at_list_hard_stop(closing, in_gate)
                {
                    debug_assert!(self.pos > iter_start, "arg list recovery must advance");
                    continue;
                }
                break;
            }
            debug_assert!(self.pos > iter_start, "arg list parser must advance");
        }
        ListResult {
            items,
            ok,
            syntax_error,
        }
    }

    fn parse_exp_list(&mut self, allow_empty: bool) -> (Vec<Expr>, bool) {
        let mut items = Vec::new();
        if self.at(TokenKind::RParen) {
            if allow_empty {
                return (items, true);
            }
            self.expect_error("expression");
            return (items, false);
        }
        let mut ok = true;
        loop {
            let iter_start = self.pos;
            if self.at(TokenKind::Comma) {
                self.expect_error("expression");
                ok = false;
                self.advance();
                if self.at(TokenKind::RParen) || self.at_expr_hard_stop() {
                    break;
                }
                continue;
            }
            let expr_start = self.pos;
            items.push(self.parse_expr());
            let expr_advanced = self.pos > expr_start;
            if let Some(comma) = self.eat(TokenKind::Comma) {
                if !expr_advanced {
                    ok = false;
                }
                if self.at(TokenKind::RParen) {
                    self.check_trailing_comma(comma.span);
                    break;
                }
                if self.at_expr_hard_stop() {
                    self.expect_error("expression");
                    ok = false;
                    break;
                }
            } else if self.at(TokenKind::RParen) || self.at_expr_hard_stop() {
                if !expr_advanced {
                    ok = false;
                }
                break;
            } else {
                if expr_advanced && !self.at(TokenKind::Unknown) {
                    self.expect_error("`,` or `)`");
                }
                ok = false;
                self.skip_to_expr_delimiter();
                if self.eat(TokenKind::Comma).is_some()
                    && !self.at(TokenKind::RParen)
                    && !self.at_expr_hard_stop()
                {
                    debug_assert!(self.pos > iter_start, "expr list recovery must advance");
                    continue;
                }
                break;
            }
            debug_assert!(self.pos > iter_start, "expr list parser must advance");
        }
        (items, ok)
    }

    fn parse_expr(&mut self) -> Expr {
        let start_pos = self.pos;
        let start_span = self.current().span;
        let mut budget = ExprBudget {
            start_pos,
            start_span,
            max_depth: self.options.max_expr_depth,
            max_nodes: self.options.max_expr_nodes,
            node_count: 0,
            open_parens: 0,
            overflowed: false,
        };
        let (expr, _) = self.parse_expr_bp(0, 1, &mut budget);
        if budget.overflowed {
            Expr::Error(self.span_since(budget.start_pos, budget.start_span))
        } else {
            expr
        }
    }

    fn parse_expr_bp(
        &mut self,
        min_bp: u8,
        call_depth: u32,
        budget: &mut ExprBudget,
    ) -> (Expr, u32) {
        if budget.overflowed {
            return (Expr::Error(budget.start_span), 1);
        }
        if call_depth > budget.max_depth {
            self.trip_limit(budget, LimitKind::Depth, self.current().span);
            return (Expr::Error(budget.start_span), 1);
        }
        let lhs_start_pos = self.pos;
        let (mut lhs, mut lhs_depth) = self.parse_prefix_expr(call_depth, budget);
        loop {
            if budget.overflowed {
                return (Expr::Error(budget.start_span), 1);
            }
            let Some((op, l_bp, r_bp, is_double_star)) = self.peek_infix_op() else {
                break;
            };
            if l_bp < min_bp {
                break;
            }
            let op_tok = self.current();
            if lhs_depth >= budget.max_depth {
                self.trip_limit(budget, LimitKind::Depth, op_tok.span);
                return (Expr::Error(budget.start_span), 1);
            }
            if !self.reserve_node(budget, op_tok.span) {
                return (Expr::Error(budget.start_span), 1);
            }
            self.advance();
            if is_double_star {
                let second = self.advance();
                let op_span = op_tok.span.merge_or_self(second.span);
                self.diagnostics.push(
                    error(
                        diag::Q2P013,
                        "exponentiation operator is `^`, not `**`",
                        op_span,
                    )
                    .with_note("replace `**` with `^`"),
                );
            }
            let Some(next_call_depth) = call_depth.checked_add(1) else {
                self.trip_limit(budget, LimitKind::Depth, op_tok.span);
                return (Expr::Error(budget.start_span), 1);
            };
            let (rhs, rhs_depth) = self.parse_expr_bp(r_bp, next_call_depth, budget);
            if budget.overflowed {
                return (Expr::Error(budget.start_span), 1);
            }
            let Some(next_depth) = lhs_depth
                .max(rhs_depth)
                .checked_add(1)
                .filter(|&d| d <= budget.max_depth)
            else {
                self.trip_limit(budget, LimitKind::Depth, op_tok.span);
                return (Expr::Error(budget.start_span), 1);
            };
            let span = self.span_since(lhs_start_pos, lhs.span());
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                span,
            };
            lhs_depth = next_depth;
        }
        (lhs, lhs_depth)
    }

    fn parse_prefix_expr(&mut self, call_depth: u32, budget: &mut ExprBudget) -> (Expr, u32) {
        let start_pos = self.pos;
        let tok = self.current();
        if !self.reserve_node(budget, tok.span) {
            return (Expr::Error(budget.start_span), 1);
        }
        match tok.kind {
            TokenKind::Real => {
                self.advance();
                (
                    Expr::Real(RealLiteral {
                        raw: self.slice(tok.span).to_owned(),
                        span: tok.span,
                    }),
                    1,
                )
            }
            TokenKind::Integer => {
                self.advance();
                (
                    Expr::Int(IntLiteral {
                        raw: self.slice(tok.span).to_owned(),
                        span: tok.span,
                    }),
                    1,
                )
            }
            TokenKind::KwPi => {
                self.advance();
                (Expr::Pi(tok.span), 1)
            }
            TokenKind::Ident => {
                self.advance();
                (
                    Expr::Ident(Ident {
                        name: self.slice(tok.span).to_owned(),
                        span: tok.span,
                    }),
                    1,
                )
            }
            TokenKind::Minus | TokenKind::Plus => {
                self.advance();
                let op = if tok.kind == TokenKind::Minus {
                    UnaryOp::Neg
                } else {
                    if !self.options.allow_unary_plus {
                        self.diagnostics.push(error(
                            diag::Q2P015,
                            "unary `+` operator is not allowed",
                            tok.span,
                        ));
                    }
                    UnaryOp::Pos
                };
                let Some(next_call_depth) = call_depth.checked_add(1) else {
                    self.trip_limit(budget, LimitKind::Depth, tok.span);
                    return (Expr::Error(budget.start_span), 1);
                };
                let (operand, op_depth) =
                    self.parse_expr_bp(PREFIX_UNARY_R_BP, next_call_depth, budget);
                if budget.overflowed {
                    return (Expr::Error(budget.start_span), 1);
                }
                let Some(next_depth) = op_depth.checked_add(1).filter(|&d| d <= budget.max_depth)
                else {
                    self.trip_limit(budget, LimitKind::Depth, tok.span);
                    return (Expr::Error(budget.start_span), 1);
                };
                let span = self.span_since(start_pos, tok.span);
                (
                    Expr::Unary {
                        op,
                        operand: Box::new(operand),
                        span,
                    },
                    next_depth,
                )
            }
            TokenKind::LParen => {
                self.advance();
                budget.open_parens = budget.open_parens.saturating_add(1);
                if self.eat(TokenKind::RParen).is_some() {
                    budget.open_parens -= 1;
                    let span = self.span_since(start_pos, tok.span);
                    self.diagnostics.push(error(
                        diag::Q2P009,
                        "expected expression, found `)`",
                        span,
                    ));
                    return (Expr::Error(span), 1);
                }
                let Some(next_call_depth) = call_depth.checked_add(1) else {
                    self.trip_limit(budget, LimitKind::Depth, tok.span);
                    return (Expr::Error(budget.start_span), 1);
                };
                let (inner, inner_depth) = self.parse_expr_bp(0, next_call_depth, budget);
                if budget.overflowed {
                    return (Expr::Error(budget.start_span), 1);
                }
                if self.eat(TokenKind::RParen).is_none() && !self.at(TokenKind::Unknown) {
                    self.expect_error("`)`");
                }
                budget.open_parens = budget.open_parens.saturating_sub(1);
                let Some(next_depth) = inner_depth
                    .checked_add(1)
                    .filter(|&d| d <= budget.max_depth)
                else {
                    self.trip_limit(budget, LimitKind::Depth, tok.span);
                    return (Expr::Error(budget.start_span), 1);
                };
                let span = self.span_since(start_pos, tok.span);
                (
                    Expr::Group {
                        expr: Box::new(inner),
                        span,
                    },
                    next_depth,
                )
            }
            TokenKind::KwSin => self.parse_math_call(MathFunc::Sin, start_pos, call_depth, budget),
            TokenKind::KwCos => self.parse_math_call(MathFunc::Cos, start_pos, call_depth, budget),
            TokenKind::KwTan => self.parse_math_call(MathFunc::Tan, start_pos, call_depth, budget),
            TokenKind::KwExp => self.parse_math_call(MathFunc::Exp, start_pos, call_depth, budget),
            TokenKind::KwLn => self.parse_math_call(MathFunc::Ln, start_pos, call_depth, budget),
            TokenKind::KwSqrt => {
                self.parse_math_call(MathFunc::Sqrt, start_pos, call_depth, budget)
            }
            TokenKind::Unknown => {
                self.advance();
                (Expr::Error(tok.span), 1)
            }
            _ => {
                self.expect_error("expression");
                let empty = Span::new(tok.span.source, tok.span.start, tok.span.start);
                (Expr::Error(empty), 1)
            }
        }
    }

    fn parse_math_call(
        &mut self,
        func: MathFunc,
        start_pos: usize,
        call_depth: u32,
        budget: &mut ExprBudget,
    ) -> (Expr, u32) {
        let tok = self.current();
        self.advance();
        if self.eat(TokenKind::LParen).is_none() {
            if !self.at(TokenKind::Unknown) && self.last_expect_error_pos != Some(self.pos) {
                self.last_expect_error_pos = Some(self.pos);
                self.diagnostics.push(error(
                    diag::Q2P009,
                    format!("expected `(` after {}, found {}", tok.kind, self.kind()),
                    self.current().span,
                ));
            }
            return (Expr::Error(tok.span), 1);
        }
        budget.open_parens = budget.open_parens.saturating_add(1);
        if self.eat(TokenKind::RParen).is_some() {
            budget.open_parens -= 1;
            let span = self.span_since(start_pos, tok.span);
            self.diagnostics
                .push(error(diag::Q2P009, "expected expression, found `)`", span));
            return (Expr::Error(span), 1);
        }
        let Some(next_call_depth) = call_depth.checked_add(1) else {
            self.trip_limit(budget, LimitKind::Depth, tok.span);
            return (Expr::Error(budget.start_span), 1);
        };
        let (arg, arg_depth) = self.parse_expr_bp(0, next_call_depth, budget);
        if budget.overflowed {
            return (Expr::Error(budget.start_span), 1);
        }
        if self.eat(TokenKind::RParen).is_none() {
            if self.at(TokenKind::Comma) {
                self.diagnostics.push(error(
                    diag::Q2P009,
                    format!("{} expects exactly one argument", tok.kind),
                    self.current().span,
                ));
                self.skip_to_matching_rparen();
            } else if !self.at(TokenKind::Unknown) {
                self.expect_error("`)`");
            }
        }
        budget.open_parens = budget.open_parens.saturating_sub(1);
        let Some(next_depth) = arg_depth.checked_add(1).filter(|&d| d <= budget.max_depth) else {
            self.trip_limit(budget, LimitKind::Depth, tok.span);
            return (Expr::Error(budget.start_span), 1);
        };
        let span = self.span_since(start_pos, tok.span);
        (
            Expr::MathCall {
                func,
                arg: Box::new(arg),
                span,
            },
            next_depth,
        )
    }

    fn peek_infix_op(&self) -> Option<(BinaryOp, u8, u8, bool)> {
        let first = self.current();
        let (op, is_double_star) = match first.kind {
            TokenKind::Plus => (BinaryOp::Add, false),
            TokenKind::Minus => (BinaryOp::Sub, false),
            TokenKind::Star => {
                let second = self.peek(1);
                if second.kind == TokenKind::Star && first.span.end == second.span.start {
                    (BinaryOp::Pow, true)
                } else {
                    (BinaryOp::Mul, false)
                }
            }
            TokenKind::Slash => (BinaryOp::Div, false),
            TokenKind::Caret => (BinaryOp::Pow, false),
            _ => return None,
        };
        let (l_bp, r_bp) = binary_binding_power(op);
        Some((op, l_bp, r_bp, is_double_star))
    }

    fn reserve_node(&mut self, budget: &mut ExprBudget, span: Span) -> bool {
        match budget.node_count.checked_add(1) {
            Some(next) if next <= budget.max_nodes => {
                budget.node_count = next;
                true
            }
            _ => {
                self.trip_limit(budget, LimitKind::Nodes, span);
                false
            }
        }
    }

    fn trip_limit(&mut self, budget: &mut ExprBudget, kind: LimitKind, span: Span) {
        if budget.overflowed {
            return;
        }
        budget.overflowed = true;
        let diagnostic = match kind {
            LimitKind::Depth => error(diag::Q2P014, "expression exceeds maximum depth", span)
                .with_note(format!(
                    "maximum allowed expression depth is {}",
                    budget.max_depth
                )),
            LimitKind::Nodes => error(diag::Q2P014, "expression exceeds maximum node count", span)
                .with_note(format!(
                    "maximum allowed expression node count is {}",
                    budget.max_nodes
                )),
        };
        self.diagnostics.push(diagnostic);
        self.skip_expr_rest(budget);
    }

    fn skip_expr_rest(&mut self, budget: &mut ExprBudget) {
        while !self.at_eof() {
            match self.kind() {
                TokenKind::LParen => {
                    budget.open_parens = budget.open_parens.saturating_add(1);
                    self.advance();
                }
                TokenKind::RParen => {
                    if budget.open_parens == 0 {
                        break;
                    }
                    budget.open_parens -= 1;
                    self.advance();
                }
                TokenKind::Comma if budget.open_parens == 0 => break,
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => break,
                _ if self.at_expr_stmt_boundary() => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn check_trailing_comma(&mut self, span: Span) {
        if !self.options.allow_trailing_commas {
            self.diagnostics
                .push(error(diag::Q2P007, "trailing comma is not allowed", span));
        }
    }

    fn expect_closing_paren(&mut self, prior_ok: bool) -> bool {
        if self.eat(TokenKind::RParen).is_some() {
            return true;
        }
        if prior_ok && !self.at(TokenKind::Unknown) {
            self.expect_error("`)`");
        }
        false
    }

    /// Consumes a trailing `;`. Returns `true` when `;` was present or simply
    /// omitted right before a statement anchor so the completed node is kept;
    /// returns `false` after skipping unexpected trailing tokens.
    fn finish_stmt_semi(&mut self, in_gate: bool, prior_ok: bool) -> bool {
        if self.eat(TokenKind::Semi).is_some() {
            return true;
        }
        if prior_ok && !self.at(TokenKind::Unknown) {
            self.expect_error("`;`");
        }
        if self.at_newline_ident() {
            return true;
        }
        let before = self.pos;
        self.sync_after_error(in_gate);
        self.pos == before
    }

    fn expect(&mut self, kind: TokenKind) -> bool {
        if self.eat(kind).is_some() {
            return true;
        }
        if !self.at(TokenKind::Unknown) {
            self.expect_error(kind.describe());
        }
        false
    }

    fn expect_ident(&mut self, expected: &str) -> Option<Ident> {
        match self.kind() {
            TokenKind::Ident => {
                let tok = self.advance();
                Some(Ident {
                    name: self.slice(tok.span).to_owned(),
                    span: tok.span,
                })
            }
            TokenKind::Unknown => {
                self.advance();
                None
            }
            _ => {
                self.expect_error(expected);
                None
            }
        }
    }

    fn expect_int(&mut self, expected: &str) -> Option<IntLiteral> {
        match self.kind() {
            TokenKind::Integer => {
                let tok = self.advance();
                Some(IntLiteral {
                    raw: self.slice(tok.span).to_owned(),
                    span: tok.span,
                })
            }
            TokenKind::Unknown => {
                self.advance();
                None
            }
            _ => {
                self.expect_error(expected);
                None
            }
        }
    }

    fn expect_error(&mut self, expected: &str) {
        if self.last_expect_error_pos == Some(self.pos) {
            return;
        }
        self.last_expect_error_pos = Some(self.pos);
        let tok = self.current();
        self.diagnostics.push(error(
            diag::Q2P009,
            format!("expected {expected}, found {}", tok.kind),
            tok.span,
        ));
    }

    fn sync_after_error(&mut self, in_gate: bool) {
        if in_gate {
            self.sync_gate_after_error();
        } else {
            self.sync_top_after_error();
        }
    }

    fn sync_top_after_error(&mut self) {
        while !self.at_eof() {
            if self.eat(TokenKind::Semi).is_some() {
                break;
            }
            if self.at(TokenKind::RBrace) || self.at_top_stmt_start() || self.at_newline_gate_call()
            {
                break;
            }
            self.advance();
        }
    }

    fn sync_top_decl_or_block(&mut self) {
        while !self.at_eof() {
            if self.eat(TokenKind::Semi).is_some() {
                break;
            }
            if self.at(TokenKind::LBrace) {
                self.skip_balanced_braces();
                break;
            }
            if self.at(TokenKind::RBrace) || self.at_top_stmt_start() || self.at_newline_gate_call()
            {
                break;
            }
            self.advance();
        }
    }

    fn sync_gate_after_error(&mut self) {
        while !self.at_eof() {
            if self.eat(TokenKind::Semi).is_some() {
                break;
            }
            if self.at(TokenKind::RBrace)
                || self.at_gate_stmt_start()
                || self.at_newline_gate_call()
            {
                break;
            }
            self.advance();
        }
    }

    fn sync_gate_after_disallowed(&mut self, kw: TokenKind) {
        let may_have_block = kw == TokenKind::KwGate;
        while !self.at_eof() {
            if self.eat(TokenKind::Semi).is_some() {
                break;
            }
            if may_have_block && self.at(TokenKind::LBrace) {
                self.skip_balanced_braces();
                break;
            }
            if self.at(TokenKind::RBrace)
                || self.at_gate_stmt_start()
                || self.at_newline_gate_call()
            {
                break;
            }
            self.advance();
        }
    }

    fn sync_gate_after_disallowed_if(&mut self) {
        // Even a missing or truncated condition can guard the next operation.
        // Only a terminator or block boundary is a safe recovery point.
        while !self.at_eof() {
            if self.eat(TokenKind::Semi).is_some() {
                break;
            }
            if self.at(TokenKind::LBrace) {
                self.skip_balanced_braces();
                break;
            }
            if self.at(TokenKind::RBrace) {
                break;
            }
            self.advance();
        }
    }

    fn sync_to_if_rparen(&mut self) -> bool {
        while !self.at_eof() {
            if self.eat(TokenKind::RParen).is_some() {
                return true;
            }
            if matches!(
                self.kind(),
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace
            ) || self.at_top_stmt_start()
                || self.at_newline_ident()
            {
                break;
            }
            self.advance();
        }
        false
    }

    fn sync_in_simple_list(&mut self, closing: TokenKind, in_gate: bool) {
        while !self.at_eof() {
            if self.at(TokenKind::Comma)
                || self.at(closing)
                || self.at_list_hard_stop(closing, in_gate)
            {
                break;
            }
            self.advance();
        }
    }

    fn skip_to_expr_delimiter(&mut self) {
        let mut depth = 0usize;
        while !self.at_eof() {
            match self.kind() {
                TokenKind::LParen => {
                    depth = depth.saturating_add(1);
                    self.advance();
                }
                TokenKind::RParen => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    self.advance();
                }
                TokenKind::Comma if depth == 0 => break,
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => break,
                _ if self.at_expr_stmt_boundary() => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn skip_to_matching_rparen(&mut self) {
        let mut depth = 0usize;
        while !self.at_eof() {
            match self.kind() {
                TokenKind::LParen => {
                    depth = depth.saturating_add(1);
                    self.advance();
                }
                TokenKind::RParen => {
                    self.advance();
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => break,
                _ if self.at_expr_stmt_boundary() => break,
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn skip_balanced_parens(&mut self) -> bool {
        if self.eat(TokenKind::LParen).is_none() {
            return false;
        }
        let mut depth = 1usize;
        while !self.at_eof() && depth > 0 {
            match self.kind() {
                TokenKind::LParen => {
                    depth = depth.saturating_add(1);
                    self.advance();
                }
                TokenKind::RParen => {
                    depth -= 1;
                    self.advance();
                }
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => break,
                _ if self.at_expr_stmt_boundary() => break,
                _ => {
                    self.advance();
                }
            }
        }
        depth == 0
    }

    fn skip_balanced_braces(&mut self) {
        if self.eat(TokenKind::LBrace).is_none() {
            return;
        }
        let mut depth = 1usize;
        while !self.at_eof() && depth > 0 {
            match self.kind() {
                TokenKind::LBrace => {
                    depth = depth.saturating_add(1);
                    self.advance();
                }
                TokenKind::RBrace => {
                    depth -= 1;
                    self.advance();
                }
                _ => {
                    self.advance();
                }
            }
        }
    }

    fn at_top_stmt_start(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::KwOpenQasm
                | TokenKind::KwInclude
                | TokenKind::KwQReg
                | TokenKind::KwCReg
                | TokenKind::KwGate
                | TokenKind::KwOpaque
                | TokenKind::KwU
                | TokenKind::KwCx
                | TokenKind::KwMeasure
                | TokenKind::KwReset
                | TokenKind::KwBarrier
                | TokenKind::KwIf
        )
    }

    fn at_gate_stmt_start(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::KwU | TokenKind::KwCx | TokenKind::KwBarrier
        )
    }

    fn at_list_hard_stop(&self, closing: TokenKind, in_gate: bool) -> bool {
        let k = self.kind();
        if k == closing {
            return false;
        }
        matches!(
            k,
            TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof
        ) || self.at_newline_gate_call()
            || if in_gate {
                self.at_gate_stmt_start()
            } else {
                self.at_top_stmt_start()
            }
    }

    fn at_expr_hard_stop(&self) -> bool {
        matches!(
            self.kind(),
            TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof
        ) || self.at_expr_stmt_boundary()
    }

    fn at_expr_stmt_boundary(&self) -> bool {
        (self.at_top_stmt_start()
            && !matches!(self.peek(1).kind, TokenKind::Comma | TokenKind::RParen))
            || self.at_newline_gate_call()
    }

    /// Returns `true` when positioned at a line-leading identifier whose next
    /// token begins a custom gate call (`id id` or `id(`), which cannot occur
    /// inside an OpenQASM 2 expression, index, or parenthesized header clause.
    fn at_newline_gate_call(&self) -> bool {
        self.at_newline_ident() && matches!(self.peek(1).kind, TokenKind::Ident | TokenKind::LParen)
    }

    fn at_newline_ident(&self) -> bool {
        if !self.at(TokenKind::Ident) {
            return false;
        }
        let Some(prev) = self.pos.checked_sub(1).and_then(|i| self.tokens.get(i)) else {
            return false;
        };
        let prev_end = prev.span.end as usize;
        let cur_start = self.current().span.start as usize;
        self.src
            .get(prev_end..cur_start)
            .is_some_and(|gap| gap.bytes().any(|b| b == b'\n' || b == b'\r'))
    }

    fn at_single_equals(&self) -> bool {
        self.at(TokenKind::Unknown) && self.slice(self.current().span) == "="
    }

    fn eof_span(&self) -> Span {
        self.tokens.last().map_or(Span::DUMMY, |t| t.span)
    }

    fn current(&self) -> Token {
        self.tokens.get(self.pos).copied().unwrap_or(Token {
            kind: TokenKind::Eof,
            span: self.eof_span(),
        })
    }

    fn peek(&self, offset: usize) -> Token {
        self.pos
            .checked_add(offset)
            .and_then(|i| self.tokens.get(i))
            .copied()
            .unwrap_or(Token {
                kind: TokenKind::Eof,
                span: self.eof_span(),
            })
    }

    fn kind(&self) -> TokenKind {
        self.current().kind
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.kind() == kind
    }

    fn at_eof(&self) -> bool {
        self.kind() == TokenKind::Eof
    }

    fn advance(&mut self) -> Token {
        let tok = self.current();
        if tok.kind != TokenKind::Eof {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: TokenKind) -> Option<Token> {
        if self.at(kind) {
            Some(self.advance())
        } else {
            None
        }
    }

    fn slice(&self, span: Span) -> &'a str {
        self.src
            .get(span.start as usize..span.end as usize)
            .unwrap_or("")
    }

    fn span_since(&self, start_pos: usize, fallback: Span) -> Span {
        if self.pos > start_pos {
            let first = self.tokens.get(start_pos).map_or(fallback, |t| t.span);
            let last = self.tokens.get(self.pos - 1).map_or(first, |t| t.span);
            first.merge_or_self(last)
        } else {
            fallback
        }
    }
}

pub(crate) fn parse_strict_real_version(raw: &str) -> Option<Version> {
    let (major_str, minor_str) = raw.split_once('.')?;
    if !is_canonical_uint(major_str)
        || minor_str.is_empty()
        || !minor_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let major = major_str.parse::<u32>().ok()?;
    let minor = minor_str.parse::<u32>().ok()?;
    Some(Version::new(major, minor))
}

pub(crate) fn is_canonical_uint(raw: &str) -> bool {
    match raw.as_bytes() {
        [b'0'] => true,
        [b'1'..=b'9', rest @ ..] => rest.iter().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

fn unquote_string(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let Some(&quote) = bytes.first() else {
        return String::new();
    };
    if !matches!(quote, b'"' | b'\'') {
        return raw.to_owned();
    }
    let rest = &raw[1..];
    if rest.as_bytes().last() == Some(&quote) {
        rest[..rest.len() - 1].to_owned()
    } else {
        rest.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_limit_preserves_recovery_and_lex_then_parse_order() {
        let source = "OPENQASM 2.0; @ @ OPENQASM 2.0; qreg q[1];";
        let options = ParseOptions::strict();
        let full = parse_include(SourceId::ROOT, source, &options);
        assert!(full.diagnostics.len() >= 4);
        for limit in 0..=full.diagnostics.len() {
            let limited = parse_include_with_limit(SourceId::ROOT, source, &options, limit).0;
            assert_eq!(limited.diagnostics, full.diagnostics[..limit]);
            assert_eq!(limited.statements, full.statements);
        }
    }

    #[test]
    fn unquote_handles_closed_empty_and_unterminated() {
        assert_eq!(unquote_string("\"qelib1.inc\""), "qelib1.inc");
        assert_eq!(unquote_string("'qelib1.inc'"), "qelib1.inc");
        assert_eq!(unquote_string("\"\""), "");
        assert_eq!(unquote_string("\""), "");
        assert_eq!(unquote_string("'abc"), "abc");
        assert_eq!(unquote_string(""), "");
    }

    #[test]
    fn strict_real_version_rejects_non_canonical_spellings() {
        assert_eq!(parse_strict_real_version("2.0"), Some(Version::new(2, 0)));
        assert_eq!(parse_strict_real_version("2.00"), Some(Version::new(2, 0)));
        assert_eq!(parse_strict_real_version("0.0"), Some(Version::new(0, 0)));
        assert_eq!(parse_strict_real_version("02.0"), None);
        assert_eq!(parse_strict_real_version("2.0e0"), None);
        assert_eq!(parse_strict_real_version("2.0E0"), None);
        assert_eq!(parse_strict_real_version("2."), None);
        assert_eq!(parse_strict_real_version(".0"), None);
        assert_eq!(parse_strict_real_version("2"), None);
        assert_eq!(parse_strict_real_version("4294967296.0"), None);
        assert_eq!(parse_strict_real_version("2.4294967296"), None);
    }
}
