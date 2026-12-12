//! Verifiable strict OpenQASM 2.0 source emitter.
//!
//! Whenever [`emit`], [`emit_program`], or [`emit_resolved`] returns `Ok(text)`,
//! `text` is normalized to canonical strict OpenQASM 2.0 syntax accepted by
//! [`crate::parse_with_options`] under [`crate::ParseOptions::strict`], provided
//! its length does not exceed `u32::MAX` bytes (`Q2L009`) and its expressions
//! already fit within the parser's depth and node budgets. Nested unary
//! negations are space-separated (`- -x`) instead of wrapped in extra
//! parentheses so strict inputs that fit inside the parser budgets stay inside
//! the same budgets when re-parsed.
//!
//! Expression printing is iterative so deep or long chains cannot overflow the
//! call stack, and all writes are guarded by [`EmitOptions::max_output_bytes`]
//! plus fallible `String::try_reserve`.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;

use qasmkit_common::Span;

use crate::ast::{
    Argument, BinaryOp, CxGateOp, Expr, GateCallOp, GateDecl, GateOp, Ident, MathFunc, OpaqueDecl,
    Program, QOp, Stmt, UGateOp, UnaryOp,
};
use crate::lexer::format_diagnostic_snippet;
use crate::options::{CustomBuiltinEmit, EmitOptions};
use crate::parser;
use crate::resolved::{
    ClbitRef, ConstAngle, GateExpr, GateId, GateKind, GateQubitId, QubitRef, ResolvedConstExpr,
    ResolvedGateOp, ResolvedOp, ResolvedProgram, VerifiedProgram,
};
use crate::semantic;

/// Error returned when an AST or verified program cannot be emitted as strict OpenQASM 2.0.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmitError {
    /// An `Error` recovery placeholder (or invalid internal handle) was encountered.
    ContainsErrorNode {
        /// Span of the error node or offending operation.
        span: Span,
    },
    /// No non-empty OpenQASM 2.0 statements remain to emit.
    EmptyProgram {
        /// Span of the program.
        span: Span,
    },
    /// A `barrier` statement has an empty target list in unexpanded AST emission.
    EmptyBarrier {
        /// Span of the empty `barrier` statement.
        span: Span,
    },
    /// A gate/opaque declaration, gate call, or `U` operation has an empty required list.
    EmptyArgumentList {
        /// Span of the offending declaration or operation.
        span: Span,
    },
    /// An identifier does not satisfy `[a-z][A-Za-z0-9_]*` or names a reserved keyword.
    InvalidIdentifier {
        /// Offending identifier text.
        name: String,
        /// Span of the identifier.
        span: Span,
    },
    /// An integer literal does not satisfy `0|[1-9][0-9]*`.
    InvalidIntLiteral {
        /// Offending integer literal text.
        raw: String,
        /// Span of the integer literal.
        span: Span,
    },
    /// A real literal does not match OpenQASM 2 real literal syntax.
    InvalidRealLiteral {
        /// Offending real literal text.
        raw: String,
        /// Span of the real literal.
        span: Span,
    },
    /// An `include` path contains `"`, `\r`, or `\n` and cannot be written in the
    /// escape-free double-quoted literal grammar.
    ///
    /// Empty paths (`""`) and paths containing NUL (`\0`) are valid double-quoted
    /// lexer tokens and are left for [`crate::expand()`] (and resolvers) to reject
    /// with `Q2I001`.
    InvalidIncludePath {
        /// Offending unquoted include path.
        path: String,
        /// Span of the include path or statement.
        span: Span,
    },
    /// A `gate` declaration body contains an indexed register operand.
    InvalidGateOperand {
        /// Span of the indexed operand inside the gate body.
        span: Span,
    },
    /// An explicit `OPENQASM` version header is unsupported, malformed, or its
    /// `raw` text disagrees with its parsed `version` field.
    InvalidVersion {
        /// Raw version header text.
        raw: String,
        /// Span of the version header.
        span: Span,
    },
    /// [`EmitOptions::indent`] contains a character other than ASCII space (` `) or tab (`\t`).
    InvalidIndent {
        /// Rejected indentation string.
        indent: String,
    },
    /// Emitted output would exceed [`EmitOptions::max_output_bytes`] or fail allocation reservation.
    ///
    /// When `max_output_bytes` is `None` and reservation fails, `limit` is reported as `usize::MAX`.
    OutputTooLarge {
        /// Configured byte limit (or `usize::MAX` if uncapped allocation failed).
        limit: usize,
    },
    /// A custom built-in gate was referenced under [`CustomBuiltinEmit::Reject`].
    UnemittableCustomBuiltin {
        /// Name of the referenced custom built-in gate.
        name: String,
        /// Earliest source span referencing the custom built-in gate.
        span: Span,
    },
}

impl EmitError {
    /// Returns the source span associated with this error, if applicable.
    ///
    /// Configuration and output-capacity errors ([`Self::InvalidIndent`] and
    /// [`Self::OutputTooLarge`]) are not tied to a single node and return `None`.
    pub const fn span(&self) -> Option<Span> {
        match self {
            Self::ContainsErrorNode { span }
            | Self::EmptyProgram { span }
            | Self::EmptyBarrier { span }
            | Self::EmptyArgumentList { span }
            | Self::InvalidIdentifier { span, .. }
            | Self::InvalidIntLiteral { span, .. }
            | Self::InvalidRealLiteral { span, .. }
            | Self::InvalidIncludePath { span, .. }
            | Self::InvalidGateOperand { span }
            | Self::InvalidVersion { span, .. }
            | Self::UnemittableCustomBuiltin { span, .. } => Some(*span),
            Self::InvalidIndent { .. } | Self::OutputTooLarge { .. } => None,
        }
    }
}

impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ContainsErrorNode { .. } => f.write_str("cannot emit AST containing error node"),
            Self::EmptyProgram { .. } => {
                f.write_str("strict OpenQASM 2.0 program must contain at least one statement")
            }
            Self::EmptyBarrier { .. } => {
                f.write_str("strict OpenQASM 2.0 `barrier` requires at least one qubit argument")
            }
            Self::EmptyArgumentList { .. } => f.write_str("required argument list cannot be empty"),
            Self::InvalidIdentifier { name, .. } => write!(
                f,
                "invalid OpenQASM 2.0 identifier `{}`",
                format_diagnostic_snippet(name, true)
            ),
            Self::InvalidIntLiteral { raw, .. } => write!(
                f,
                "invalid OpenQASM 2.0 integer literal `{}`",
                format_diagnostic_snippet(raw, true)
            ),
            Self::InvalidRealLiteral { raw, .. } => write!(
                f,
                "invalid OpenQASM 2.0 real literal `{}`",
                format_diagnostic_snippet(raw, true)
            ),
            Self::InvalidIncludePath { path, .. } => write!(
                f,
                "include path `{}` cannot be represented in a double-quoted literal",
                format_diagnostic_snippet(path, true)
            ),
            Self::InvalidGateOperand { .. } => {
                f.write_str("indexed qubit operands are not allowed inside `gate` bodies")
            }
            Self::InvalidVersion { raw, .. } => write!(
                f,
                "unsupported, malformed, or mismatched OpenQASM 2.0 version header `{}`",
                format_diagnostic_snippet(raw, true)
            ),
            Self::InvalidIndent { indent } => write!(
                f,
                "emit indent `{}` may only contain ASCII spaces or tabs",
                format_diagnostic_snippet(indent, true)
            ),
            Self::OutputTooLarge { limit } => {
                write!(f, "emitted output exceeds maximum size of {limit} bytes")
            }
            Self::UnemittableCustomBuiltin { name, .. } => write!(
                f,
                "cannot emit program referencing custom built-in gate `{}`",
                format_diagnostic_snippet(name, true)
            ),
        }
    }
}

impl Error for EmitError {}

/// Splits an unsigned OpenQASM 2 decimal/scientific string so callers can emit
/// `prefix`, `".0"` whenever `suffix` is non-empty, and then `suffix`.
///
/// Returns `None` when `raw` contains neither `'.'` nor `'e'` / `'E'`.
pub(crate) fn strict_real_parts(raw: &str) -> Option<(&str, &str)> {
    if raw.contains('.') {
        Some((raw, ""))
    } else {
        raw.find(['e', 'E']).map(|idx| (&raw[..idx], &raw[idx..]))
    }
}

/// Emits `program` as canonical strict OpenQASM 2.0 using [`EmitOptions::default`].
///
/// When serializing the output of [`crate::parse`] or [`crate::parse_with_options`],
/// check `!output.has_errors()` first so statements synthesized during error recovery
/// (such as unterminated `include` strings, inferred semicolons, or `**` lowered to
/// `^`) are not silently exported as clean source. Prefer [`emit_resolved`] with a
/// one-shot [`VerifiedProgram`] when end-to-end validity is required.
pub fn emit(program: &Program) -> Result<String, EmitError> {
    emit_program(program, &EmitOptions::default())
}

/// Emits an unexpanded or expanded AST `program` as canonical strict OpenQASM 2.0.
///
/// Only inspects the AST itself; callers starting from [`crate::parse`] or
/// [`crate::parse_with_options`] should verify `!output.has_errors()` before emitting
/// to avoid silently exporting recovered syntax. If `program.version` is `Some`,
/// both `raw` and `version` must agree and encode a supported OpenQASM 2.0 header
/// (`2`, `2.0`, or `2.00`), otherwise [`EmitError::InvalidVersion`] is returned.
pub fn emit_program(program: &Program, options: &EmitOptions) -> Result<String, EmitError> {
    validate_indent(options)?;
    if let Some(header) = &program.version
        && !semantic::is_valid_version_header(header)
    {
        return Err(EmitError::InvalidVersion {
            raw: header.raw.clone(),
            span: header.span,
        });
    }

    let mut emitter = Emitter::new(options)?;
    for stmt in &program.statements {
        if matches!(stmt, Stmt::Empty(_)) {
            continue;
        }
        emitter.begin_stmt()?;
        emitter.write_stmt(stmt)?;
    }
    emitter.finish(program.span)
}

/// Emits a semantically verified program as canonical strict OpenQASM 2.0.
///
/// Declarations are emitted before operations (`qreg`, `creg`, then gates in
/// ascending [`GateId`] order). Empty `barrier;` statements that were fixed at
/// their original declaration position expand to those captured targets; any
/// top-level empty `barrier;` appearing before all `qreg` declarations has no
/// target registers and is omitted.
///
/// References to `SemanticOptions::custom_gates` are handled according to
/// [`EmitOptions::custom_builtins`]:
/// - [`CustomBuiltinEmit::Omit`]: omit declarations (re-analyzing requires matching `custom_gates`).
/// - [`CustomBuiltinEmit::EmitOpaque`]: emit `opaque` declarations with placeholder parameters
///   avoiding all declared gate and register names.
/// - [`CustomBuiltinEmit::Reject`]: fail before writing output with the referenced custom built-in
///   carrying the earliest `(span.source, span.start)` (deterministic across files, though cross-file
///   `include` interleaving order is not retained in [`ResolvedProgram`]).
///
/// Re-analyzing the emitted output semantically requires compatible `SemanticOptions`
/// (`custom_gates` when using `Omit`, `allow_zero_length_register`, `duplicate_barrier_qubit`,
/// `non_finite_expr`, and `impossible_if_condition`). Note that [`VerifiedProgram`] guarantees the
/// absence of upstream lex, parse, and `include`-expansion errors only when produced by
/// [`crate::analyze`] or [`crate::analyze_with_options`].
pub fn emit_resolved(
    program: &VerifiedProgram,
    options: &EmitOptions,
) -> Result<String, EmitError> {
    validate_indent(options)?;
    let resolved = program.as_resolved();
    let referenced = collect_referenced_gates(resolved);
    if options.custom_builtins == CustomBuiltinEmit::Reject
        && let Some(err) = first_rejected_custom_builtin(resolved, &referenced)
    {
        return Err(err);
    }
    let reserved_names: HashSet<&str> = if options.custom_builtins == CustomBuiltinEmit::EmitOpaque
    {
        resolved
            .gates()
            .iter()
            .map(|g| g.name())
            .chain(resolved.qregs().iter().map(|r| r.name()))
            .chain(resolved.cregs().iter().map(|r| r.name()))
            .collect()
    } else {
        HashSet::new()
    };

    let mut placeholders = OpaquePlaceholders {
        reserved: reserved_names,
        params: Vec::new(),
        qubits: Vec::new(),
        next_param: Some(0),
        next_qubit: Some(0),
    };
    let mut emitter = Emitter::new(options)?;
    for qreg in resolved.qregs() {
        emitter.begin_stmt()?;
        emitter.buf.push_str("qreg ")?;
        write_ident(&mut emitter.buf, qreg.name(), qreg.span())?;
        emitter.buf.push_char('[')?;
        emitter.buf.push_usize(qreg.size())?;
        emitter.buf.push_str("];")?;
    }
    for creg in resolved.cregs() {
        emitter.begin_stmt()?;
        emitter.buf.push_str("creg ")?;
        write_ident(&mut emitter.buf, creg.name(), creg.span())?;
        emitter.buf.push_char('[')?;
        emitter.buf.push_usize(creg.size())?;
        emitter.buf.push_str("];")?;
    }
    for gate in resolved.gates() {
        match gate.kind() {
            GateKind::User {
                params,
                qubits,
                body,
            } => {
                emitter.begin_stmt()?;
                emitter.write_resolved_gate_decl(
                    resolved,
                    gate.name(),
                    params,
                    qubits,
                    body,
                    gate.span(),
                )?;
            }
            GateKind::Opaque { params, qubits } => {
                emitter.begin_stmt()?;
                emitter.write_opaque_header(gate.name(), params, qubits, gate.span())?;
                emitter.buf.push_char(';')?;
            }
            GateKind::CustomBuiltin => {
                let Some(ref_span) = referenced.get(gate.id().index()).copied().flatten() else {
                    continue;
                };
                match options.custom_builtins {
                    CustomBuiltinEmit::Omit => {}
                    CustomBuiltinEmit::EmitOpaque => {
                        emitter.begin_stmt()?;
                        emitter.write_custom_builtin_opaque(
                            gate.name(),
                            gate.num_params(),
                            gate.num_qubits(),
                            gate.span(),
                            &mut placeholders,
                        )?;
                    }
                    CustomBuiltinEmit::Reject => {
                        return Err(EmitError::UnemittableCustomBuiltin {
                            name: gate.name().to_owned(),
                            span: ref_span,
                        });
                    }
                }
            }
        }
    }
    for op in resolved.operations() {
        if let ResolvedOp::Barrier { targets, .. } = op
            && targets.is_empty()
        {
            continue;
        }
        emitter.begin_stmt()?;
        emitter.write_resolved_op(resolved, op)?;
    }

    emitter.finish(Span::DUMMY)
}

fn validate_indent(options: &EmitOptions) -> Result<(), EmitError> {
    if !options.indent.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return Err(EmitError::InvalidIndent {
            indent: options.indent.clone(),
        });
    }
    Ok(())
}

const fn span_order(span: Span) -> (u32, u32) {
    (span.source.as_u32(), span.start)
}

fn record_ref(slot: &mut Option<Span>, span: Span) {
    if slot.is_none_or(|existing| span_order(span) < span_order(existing)) {
        *slot = Some(span);
    }
}

fn collect_referenced_gates(resolved: &ResolvedProgram) -> Vec<Option<Span>> {
    let mut refs = vec![None; resolved.gates().len()];
    for gate in resolved.gates() {
        if let GateKind::User { body, .. } = gate.kind() {
            for op in body {
                if let ResolvedGateOp::GateCall { gate, span, .. } = op
                    && let Some(slot) = refs.get_mut(gate.index())
                {
                    record_ref(slot, *span);
                }
            }
        }
    }
    for op in resolved.operations() {
        let mut inner = op;
        while let ResolvedOp::If { op: guarded, .. } = inner {
            inner = guarded;
        }
        if let ResolvedOp::GateCall { gate, span, .. } = inner
            && let Some(slot) = refs.get_mut(gate.index())
        {
            record_ref(slot, *span);
        }
    }
    refs
}

fn first_rejected_custom_builtin(
    resolved: &ResolvedProgram,
    referenced: &[Option<Span>],
) -> Option<EmitError> {
    let mut earliest: Option<(&str, Span)> = None;
    for gate in resolved.gates() {
        if !matches!(gate.kind(), GateKind::CustomBuiltin) {
            continue;
        }
        let Some(span) = referenced.get(gate.id().index()).copied().flatten() else {
            continue;
        };
        if earliest.is_none_or(|(_, prev)| span_order(span) < span_order(prev)) {
            earliest = Some((gate.name(), span));
        }
    }
    earliest.map(|(name, span)| EmitError::UnemittableCustomBuiltin {
        name: name.to_owned(),
        span,
    })
}

struct OutputBuf {
    out: String,
    max_bytes: Option<usize>,
}

impl OutputBuf {
    fn new(max_bytes: Option<usize>) -> Self {
        Self {
            out: String::new(),
            max_bytes,
        }
    }

    fn limit_value(&self) -> usize {
        self.max_bytes.unwrap_or(usize::MAX)
    }

    fn push_str(&mut self, s: &str) -> Result<(), EmitError> {
        let Some(next_len) = self.out.len().checked_add(s.len()) else {
            return Err(EmitError::OutputTooLarge {
                limit: self.limit_value(),
            });
        };
        if let Some(limit) = self.max_bytes
            && next_len > limit
        {
            return Err(EmitError::OutputTooLarge { limit });
        }
        if self.out.try_reserve(s.len()).is_err() {
            return Err(EmitError::OutputTooLarge {
                limit: self.limit_value(),
            });
        }
        self.out.push_str(s);
        Ok(())
    }

    fn push_char(&mut self, c: char) -> Result<(), EmitError> {
        let mut encoded = [0u8; 4];
        self.push_str(c.encode_utf8(&mut encoded))
    }

    fn push_usize(&mut self, mut value: usize) -> Result<(), EmitError> {
        let mut digits = [0u8; 39];
        let mut pos = digits.len();
        loop {
            pos -= 1;
            digits[pos] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let Ok(text) = std::str::from_utf8(&digits[pos..]) else {
            return Err(EmitError::OutputTooLarge {
                limit: self.limit_value(),
            });
        };
        self.push_str(text)
    }

    fn into_string(self) -> String {
        self.out
    }
}

struct Emitter<'a> {
    options: &'a EmitOptions,
    eol: &'static str,
    buf: OutputBuf,
    emitted_any: bool,
}

impl<'a> Emitter<'a> {
    fn new(options: &'a EmitOptions) -> Result<Self, EmitError> {
        let mut buf = OutputBuf::new(options.max_output_bytes);
        buf.push_str("OPENQASM 2.0;")?;
        Ok(Self {
            options,
            eol: options.line_ending.as_str(),
            buf,
            emitted_any: false,
        })
    }

    fn begin_stmt(&mut self) -> Result<(), EmitError> {
        self.buf.push_str(self.eol)?;
        self.emitted_any = true;
        Ok(())
    }

    fn finish(mut self, empty_span: Span) -> Result<String, EmitError> {
        if !self.emitted_any {
            return Err(EmitError::EmptyProgram { span: empty_span });
        }
        if self.options.ensure_trailing_newline {
            self.buf.push_str(self.eol)?;
        }
        Ok(self.buf.into_string())
    }

    fn write_stmt(&mut self, stmt: &Stmt) -> Result<(), EmitError> {
        match stmt {
            Stmt::Include {
                path, path_span, ..
            } => {
                if path.bytes().any(|b| matches!(b, b'"' | b'\r' | b'\n')) {
                    return Err(EmitError::InvalidIncludePath {
                        path: path.clone(),
                        span: *path_span,
                    });
                }
                self.buf.push_str("include \"")?;
                self.buf.push_str(path)?;
                self.buf.push_str("\";")
            }
            Stmt::QReg { name, size, .. } => {
                self.write_reg_decl("qreg", name, &size.raw, size.span)
            }
            Stmt::CReg { name, size, .. } => {
                self.write_reg_decl("creg", name, &size.raw, size.span)
            }
            Stmt::Gate(decl) => self.write_gate_decl(decl),
            Stmt::Opaque(decl) => self.write_opaque_decl(decl),
            Stmt::QOp(op) => self.write_qop(op),
            Stmt::If { condition, op, .. } => {
                self.buf.push_str("if (")?;
                write_ident(
                    &mut self.buf,
                    &condition.register.name,
                    condition.register.span,
                )?;
                self.buf.push_str(" == ")?;
                write_int_literal(&mut self.buf, &condition.value.raw, condition.value.span)?;
                self.buf.push_str(") ")?;
                self.write_qop(op)
            }
            Stmt::Barrier { qubits, span } => {
                if qubits.is_empty() {
                    return Err(EmitError::EmptyBarrier { span: *span });
                }
                self.buf.push_str("barrier ")?;
                self.write_arg_list(qubits, true)?;
                self.buf.push_char(';')
            }
            Stmt::Empty(_) => Ok(()),
            Stmt::Error(span) => Err(EmitError::ContainsErrorNode { span: *span }),
        }
    }

    fn write_reg_decl(
        &mut self,
        keyword: &str,
        name: &Ident,
        size_raw: &str,
        size_span: Span,
    ) -> Result<(), EmitError> {
        self.buf.push_str(keyword)?;
        self.buf.push_char(' ')?;
        write_ident(&mut self.buf, &name.name, name.span)?;
        self.buf.push_char('[')?;
        write_int_literal(&mut self.buf, size_raw, size_span)?;
        self.buf.push_str("];")
    }

    fn write_gate_decl(&mut self, decl: &GateDecl) -> Result<(), EmitError> {
        self.write_gate_header(
            "gate",
            &decl.name.name,
            decl.name.span,
            &decl.params,
            &decl.qubits,
            decl.span,
        )?;
        if decl.body.is_empty() {
            return self.buf.push_str(" {}");
        }
        self.buf.push_str(" {")?;
        for op in &decl.body {
            self.buf.push_str(self.eol)?;
            self.buf.push_str(&self.options.indent)?;
            self.write_gate_op(op)?;
        }
        self.buf.push_str(self.eol)?;
        self.buf.push_char('}')
    }

    fn write_opaque_decl(&mut self, decl: &OpaqueDecl) -> Result<(), EmitError> {
        self.write_gate_header(
            "opaque",
            &decl.name.name,
            decl.name.span,
            &decl.params,
            &decl.qubits,
            decl.span,
        )?;
        self.buf.push_char(';')
    }

    fn write_opaque_header(
        &mut self,
        name: &str,
        params: &[Ident],
        qubits: &[Ident],
        span: Span,
    ) -> Result<(), EmitError> {
        self.write_gate_header("opaque", name, span, params, qubits, span)
    }

    fn write_gate_header(
        &mut self,
        keyword: &str,
        name: &str,
        name_span: Span,
        params: &[Ident],
        qubits: &[Ident],
        decl_span: Span,
    ) -> Result<(), EmitError> {
        if qubits.is_empty() {
            return Err(EmitError::EmptyArgumentList { span: decl_span });
        }
        self.buf.push_str(keyword)?;
        self.buf.push_char(' ')?;
        write_ident(&mut self.buf, name, name_span)?;
        if !params.is_empty() || self.options.emit_empty_parens {
            self.buf.push_char('(')?;
            write_ident_list(&mut self.buf, params)?;
            self.buf.push_char(')')?;
        }
        self.buf.push_char(' ')?;
        write_ident_list(&mut self.buf, qubits)
    }

    fn write_qop(&mut self, op: &QOp) -> Result<(), EmitError> {
        match op {
            QOp::UGate(u) => self.write_u_op(u, true),
            QOp::CxGate(cx) => self.write_cx_op(cx, true),
            QOp::GateCall(call) => self.write_gate_call(call, true),
            QOp::Measure { qubit, clbit, .. } => {
                self.buf.push_str("measure ")?;
                self.write_arg(qubit, true)?;
                self.buf.push_str(" -> ")?;
                self.write_arg(clbit, true)?;
                self.buf.push_char(';')
            }
            QOp::Reset { target, .. } => {
                self.buf.push_str("reset ")?;
                self.write_arg(target, true)?;
                self.buf.push_char(';')
            }
            QOp::Error(span) => Err(EmitError::ContainsErrorNode { span: *span }),
        }
    }

    fn write_gate_op(&mut self, op: &GateOp) -> Result<(), EmitError> {
        match op {
            GateOp::UGate(u) => self.write_u_op(u, false),
            GateOp::CxGate(cx) => self.write_cx_op(cx, false),
            GateOp::GateCall(call) => self.write_gate_call(call, false),
            GateOp::Barrier { qubits, span } => {
                if qubits.is_empty() {
                    return Err(EmitError::EmptyBarrier { span: *span });
                }
                self.buf.push_str("barrier ")?;
                write_ident_list(&mut self.buf, qubits)?;
                self.buf.push_char(';')
            }
            GateOp::Error(span) => Err(EmitError::ContainsErrorNode { span: *span }),
        }
    }

    fn write_u_op(&mut self, op: &UGateOp, allow_index: bool) -> Result<(), EmitError> {
        if op.params.is_empty() {
            return Err(EmitError::EmptyArgumentList { span: op.span });
        }
        self.buf.push_str("U(")?;
        for (i, expr) in op.params.iter().enumerate() {
            if i > 0 {
                self.buf.push_str(", ")?;
            }
            write_expr_iter(&mut self.buf, ExprNode::Ast(expr))?;
        }
        self.buf.push_str(") ")?;
        self.write_arg(&op.target, allow_index)?;
        self.buf.push_char(';')
    }

    fn write_cx_op(&mut self, op: &CxGateOp, allow_index: bool) -> Result<(), EmitError> {
        self.buf.push_str("CX ")?;
        self.write_arg(&op.control, allow_index)?;
        self.buf.push_str(", ")?;
        self.write_arg(&op.target, allow_index)?;
        self.buf.push_char(';')
    }

    fn write_gate_call(&mut self, call: &GateCallOp, allow_index: bool) -> Result<(), EmitError> {
        if call.qubits.is_empty() {
            return Err(EmitError::EmptyArgumentList { span: call.span });
        }
        write_ident(&mut self.buf, &call.name.name, call.name.span)?;
        if !call.params.is_empty() || self.options.emit_empty_parens {
            self.buf.push_char('(')?;
            for (i, expr) in call.params.iter().enumerate() {
                if i > 0 {
                    self.buf.push_str(", ")?;
                }
                write_expr_iter(&mut self.buf, ExprNode::Ast(expr))?;
            }
            self.buf.push_char(')')?;
        }
        self.buf.push_char(' ')?;
        self.write_arg_list(&call.qubits, allow_index)?;
        self.buf.push_char(';')
    }

    fn write_arg_list(&mut self, args: &[Argument], allow_index: bool) -> Result<(), EmitError> {
        for (i, arg) in args.iter().enumerate() {
            if i > 0 {
                self.buf.push_str(", ")?;
            }
            self.write_arg(arg, allow_index)?;
        }
        Ok(())
    }

    fn write_arg(&mut self, arg: &Argument, allow_index: bool) -> Result<(), EmitError> {
        match arg {
            Argument::Register { name, .. } => write_ident(&mut self.buf, &name.name, name.span),
            Argument::Indexed { name, index, span } => {
                if !allow_index {
                    return Err(EmitError::InvalidGateOperand { span: *span });
                }
                write_ident(&mut self.buf, &name.name, name.span)?;
                self.buf.push_char('[')?;
                write_int_literal(&mut self.buf, &index.raw, index.span)?;
                self.buf.push_char(']')
            }
        }
    }

    fn write_custom_builtin_opaque(
        &mut self,
        name: &str,
        num_params: usize,
        num_qubits: usize,
        span: Span,
        names: &mut OpaquePlaceholders<'_>,
    ) -> Result<(), EmitError> {
        if num_qubits == 0 {
            return Err(EmitError::EmptyArgumentList { span });
        }
        self.buf.push_str("opaque ")?;
        write_ident(&mut self.buf, name, span)?;
        if num_params > 0 || self.options.emit_empty_parens {
            self.buf.push_char('(')?;
            for i in 0..num_params {
                if i > 0 {
                    self.buf.push_str(", ")?;
                }
                if i == names.params.len() {
                    names.params.push(synthesize_ident(
                        'p',
                        &mut names.next_param,
                        &names.reserved,
                        span,
                    )?);
                }
                self.buf.push_str(&names.params[i])?;
            }
            self.buf.push_char(')')?;
        }
        self.buf.push_char(' ')?;
        for i in 0..num_qubits {
            if i > 0 {
                self.buf.push_str(", ")?;
            }
            if i == names.qubits.len() {
                names.qubits.push(synthesize_ident(
                    'q',
                    &mut names.next_qubit,
                    &names.reserved,
                    span,
                )?);
            }
            self.buf.push_str(&names.qubits[i])?;
        }
        self.buf.push_char(';')
    }

    fn write_resolved_gate_decl(
        &mut self,
        resolved: &ResolvedProgram,
        name: &str,
        params: &[Ident],
        qubits: &[Ident],
        body: &[ResolvedGateOp],
        span: Span,
    ) -> Result<(), EmitError> {
        self.write_gate_header("gate", name, span, params, qubits, span)?;
        if body.is_empty() {
            return self.buf.push_str(" {}");
        }
        self.buf.push_str(" {")?;
        for op in body {
            self.buf.push_str(self.eol)?;
            self.buf.push_str(&self.options.indent)?;
            self.write_resolved_gate_op(resolved, params, qubits, op)?;
        }
        self.buf.push_str(self.eol)?;
        self.buf.push_char('}')
    }

    fn write_resolved_gate_op(
        &mut self,
        resolved: &ResolvedProgram,
        params: &[Ident],
        qubits: &[Ident],
        op: &ResolvedGateOp,
    ) -> Result<(), EmitError> {
        match op {
            ResolvedGateOp::UGate {
                theta,
                phi,
                lambda,
                target,
                span,
            } => {
                self.buf.push_str("U(")?;
                for (i, expr) in [theta, phi, lambda].into_iter().enumerate() {
                    if i > 0 {
                        self.buf.push_str(", ")?;
                    }
                    write_expr_iter(
                        &mut self.buf,
                        ExprNode::Gate {
                            expr,
                            params,
                            span: *span,
                        },
                    )?;
                }
                self.buf.push_str(") ")?;
                write_gate_qubit(&mut self.buf, qubits, *target, *span)?;
                self.buf.push_char(';')
            }
            ResolvedGateOp::CxGate {
                control,
                target,
                span,
            } => {
                self.buf.push_str("CX ")?;
                write_gate_qubit(&mut self.buf, qubits, *control, *span)?;
                self.buf.push_str(", ")?;
                write_gate_qubit(&mut self.buf, qubits, *target, *span)?;
                self.buf.push_char(';')
            }
            ResolvedGateOp::GateCall {
                gate,
                params: args,
                qubits: qargs,
                span,
            } => {
                if qargs.is_empty() {
                    return Err(EmitError::EmptyArgumentList { span: *span });
                }
                write_gate_name(&mut self.buf, resolved, *gate, *span)?;
                if !args.is_empty() || self.options.emit_empty_parens {
                    self.buf.push_char('(')?;
                    for (i, expr) in args.iter().enumerate() {
                        if i > 0 {
                            self.buf.push_str(", ")?;
                        }
                        write_expr_iter(
                            &mut self.buf,
                            ExprNode::Gate {
                                expr,
                                params,
                                span: *span,
                            },
                        )?;
                    }
                    self.buf.push_char(')')?;
                }
                self.buf.push_char(' ')?;
                for (i, &qid) in qargs.iter().enumerate() {
                    if i > 0 {
                        self.buf.push_str(", ")?;
                    }
                    write_gate_qubit(&mut self.buf, qubits, qid, *span)?;
                }
                self.buf.push_char(';')
            }
            ResolvedGateOp::Barrier { targets, span } => {
                if targets.is_empty() {
                    return Err(EmitError::EmptyBarrier { span: *span });
                }
                self.buf.push_str("barrier ")?;
                for (i, qid) in targets.iter().enumerate() {
                    if i > 0 {
                        self.buf.push_str(", ")?;
                    }
                    write_gate_qubit(&mut self.buf, qubits, qid, *span)?;
                }
                self.buf.push_char(';')
            }
        }
    }

    fn write_resolved_op(
        &mut self,
        resolved: &ResolvedProgram,
        op: &ResolvedOp,
    ) -> Result<(), EmitError> {
        let mut current = op;
        if let ResolvedOp::If {
            condition,
            op: inner,
            span,
        } = current
        {
            let Some(creg) = resolved.creg(condition.register) else {
                return Err(EmitError::ContainsErrorNode { span: *span });
            };
            self.buf.push_str("if (")?;
            write_ident(&mut self.buf, creg.name(), *span)?;
            self.buf.push_str(" == ")?;
            write_int_literal(&mut self.buf, condition.value.as_str(), *span)?;
            self.buf.push_str(") ")?;
            current = inner;
        }
        match current {
            ResolvedOp::UGate {
                theta,
                phi,
                lambda,
                target,
                span,
            } => {
                self.buf.push_str("U(")?;
                write_const_angle_list(&mut self.buf, &[theta, phi, lambda])?;
                self.buf.push_str(") ")?;
                write_qubit_ref(&mut self.buf, resolved, *target, *span)?;
                self.buf.push_char(';')
            }
            ResolvedOp::CxGate {
                control,
                target,
                span,
            } => {
                self.buf.push_str("CX ")?;
                write_qubit_ref(&mut self.buf, resolved, *control, *span)?;
                self.buf.push_str(", ")?;
                write_qubit_ref(&mut self.buf, resolved, *target, *span)?;
                self.buf.push_char(';')
            }
            ResolvedOp::GateCall {
                gate,
                params,
                qubits,
                span,
            } => {
                if qubits.is_empty() {
                    return Err(EmitError::EmptyArgumentList { span: *span });
                }
                write_gate_name(&mut self.buf, resolved, *gate, *span)?;
                if !params.is_empty() || self.options.emit_empty_parens {
                    self.buf.push_char('(')?;
                    for (i, angle) in params.iter().enumerate() {
                        if i > 0 {
                            self.buf.push_str(", ")?;
                        }
                        write_expr_iter(
                            &mut self.buf,
                            ExprNode::Const {
                                expr: &angle.expr,
                                span: angle.span,
                            },
                        )?;
                    }
                    self.buf.push_char(')')?;
                }
                self.buf.push_char(' ')?;
                for (i, &qref) in qubits.iter().enumerate() {
                    if i > 0 {
                        self.buf.push_str(", ")?;
                    }
                    write_qubit_ref(&mut self.buf, resolved, qref, *span)?;
                }
                self.buf.push_char(';')
            }
            ResolvedOp::Measure { qubit, clbit, span } => {
                self.buf.push_str("measure ")?;
                write_qubit_ref(&mut self.buf, resolved, *qubit, *span)?;
                self.buf.push_str(" -> ")?;
                write_clbit_ref(&mut self.buf, resolved, *clbit, *span)?;
                self.buf.push_char(';')
            }
            ResolvedOp::Reset { target, span } => {
                self.buf.push_str("reset ")?;
                write_qubit_ref(&mut self.buf, resolved, *target, *span)?;
                self.buf.push_char(';')
            }
            ResolvedOp::Barrier { targets, span } => {
                if targets.is_empty() {
                    return Err(EmitError::EmptyBarrier { span: *span });
                }
                self.buf.push_str("barrier ")?;
                for (i, qref) in targets.iter().enumerate() {
                    if i > 0 {
                        self.buf.push_str(", ")?;
                    }
                    write_qubit_ref(&mut self.buf, resolved, qref, *span)?;
                }
                self.buf.push_char(';')
            }
            ResolvedOp::If { span, .. } => Err(EmitError::ContainsErrorNode { span: *span }),
        }
    }
}

fn write_const_angle_list(buf: &mut OutputBuf, angles: &[&ConstAngle]) -> Result<(), EmitError> {
    for (i, angle) in angles.iter().enumerate() {
        if i > 0 {
            buf.push_str(", ")?;
        }
        write_expr_iter(
            buf,
            ExprNode::Const {
                expr: &angle.expr,
                span: angle.span,
            },
        )?;
    }
    Ok(())
}

fn write_gate_name(
    buf: &mut OutputBuf,
    resolved: &ResolvedProgram,
    id: GateId,
    span: Span,
) -> Result<(), EmitError> {
    let Some(gate) = resolved.gate(id) else {
        return Err(EmitError::ContainsErrorNode { span });
    };
    write_ident(buf, gate.name(), span)
}

fn write_gate_qubit(
    buf: &mut OutputBuf,
    qubits: &[Ident],
    id: GateQubitId,
    span: Span,
) -> Result<(), EmitError> {
    let Some(ident) = qubits.get(id.index()) else {
        return Err(EmitError::ContainsErrorNode { span });
    };
    write_ident(buf, &ident.name, ident.span)
}

fn write_qubit_ref(
    buf: &mut OutputBuf,
    resolved: &ResolvedProgram,
    qref: QubitRef,
    span: Span,
) -> Result<(), EmitError> {
    match qref {
        QubitRef::Register(reg) => {
            let Some(sym) = resolved.qreg(reg) else {
                return Err(EmitError::ContainsErrorNode { span });
            };
            write_ident(buf, sym.name(), span)
        }
        QubitRef::Bit(qubit) => {
            let Some(sym) = resolved.qreg(qubit.reg) else {
                return Err(EmitError::ContainsErrorNode { span });
            };
            write_ident(buf, sym.name(), span)?;
            buf.push_char('[')?;
            buf.push_usize(qubit.index)?;
            buf.push_char(']')
        }
    }
}

fn write_clbit_ref(
    buf: &mut OutputBuf,
    resolved: &ResolvedProgram,
    cref: ClbitRef,
    span: Span,
) -> Result<(), EmitError> {
    match cref {
        ClbitRef::Register(reg) => {
            let Some(sym) = resolved.creg(reg) else {
                return Err(EmitError::ContainsErrorNode { span });
            };
            write_ident(buf, sym.name(), span)
        }
        ClbitRef::Bit(clbit) => {
            let Some(sym) = resolved.creg(clbit.reg) else {
                return Err(EmitError::ContainsErrorNode { span });
            };
            write_ident(buf, sym.name(), span)?;
            buf.push_char('[')?;
            buf.push_usize(clbit.index)?;
            buf.push_char(']')
        }
    }
}

fn write_ident_list(buf: &mut OutputBuf, idents: &[Ident]) -> Result<(), EmitError> {
    for (i, ident) in idents.iter().enumerate() {
        if i > 0 {
            buf.push_str(", ")?;
        }
        write_ident(buf, &ident.name, ident.span)?;
    }
    Ok(())
}

fn write_ident(buf: &mut OutputBuf, name: &str, span: Span) -> Result<(), EmitError> {
    if !semantic::is_valid_ident(name) {
        return Err(EmitError::InvalidIdentifier {
            name: name.to_owned(),
            span,
        });
    }
    buf.push_str(name)
}

fn write_int_literal(buf: &mut OutputBuf, raw: &str, span: Span) -> Result<(), EmitError> {
    if !parser::is_canonical_uint(raw) {
        return Err(EmitError::InvalidIntLiteral {
            raw: raw.to_owned(),
            span,
        });
    }
    buf.push_str(raw)
}

fn write_real_literal(buf: &mut OutputBuf, raw: &str, span: Span) -> Result<(), EmitError> {
    if !semantic::is_valid_real_literal(raw) {
        return Err(EmitError::InvalidRealLiteral {
            raw: raw.to_owned(),
            span,
        });
    }
    let Some((prefix, suffix)) = strict_real_parts(raw) else {
        return Err(EmitError::InvalidRealLiteral {
            raw: raw.to_owned(),
            span,
        });
    };
    buf.push_str(prefix)?;
    if !suffix.is_empty() {
        buf.push_str(".0")?;
        buf.push_str(suffix)?;
    }
    Ok(())
}

// Formal arguments are local to each declaration. Reuse each conflict-free
// prefix and scan reserved suffixes only once across all opaque declarations.
struct OpaquePlaceholders<'a> {
    reserved: HashSet<&'a str>,
    params: Vec<String>,
    qubits: Vec<String>,
    next_param: Option<usize>,
    next_qubit: Option<usize>,
}

fn synthesize_ident(
    prefix: char,
    counter: &mut Option<usize>,
    reserved: &HashSet<&str>,
    span: Span,
) -> Result<String, EmitError> {
    while let Some(idx) = *counter {
        *counter = idx.checked_add(1);
        let candidate = format!("{prefix}{idx}");
        if !reserved.contains(candidate.as_str()) {
            return Ok(candidate);
        }
    }
    Err(EmitError::ContainsErrorNode { span })
}

const fn binary_op_str(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => " + ",
        BinaryOp::Sub => " - ",
        BinaryOp::Mul => " * ",
        BinaryOp::Div => " / ",
        BinaryOp::Pow => " ^ ",
    }
}

const fn math_func_str(func: MathFunc) -> &'static str {
    match func {
        MathFunc::Sin => "sin",
        MathFunc::Cos => "cos",
        MathFunc::Tan => "tan",
        MathFunc::Exp => "exp",
        MathFunc::Ln => "ln",
        MathFunc::Sqrt => "sqrt",
    }
}

#[derive(Copy, Clone)]
struct ExprCtx {
    min_l_bp: u8,
    min_r_bp: u8,
    space_before_unary_neg: bool,
}

impl ExprCtx {
    const ROOT: Self = Self {
        min_l_bp: 0,
        min_r_bp: 0,
        space_before_unary_neg: false,
    };

    const UNARY_NEG: Self = Self {
        min_l_bp: parser::PREFIX_UNARY_R_BP,
        min_r_bp: 0,
        space_before_unary_neg: true,
    };

    const fn lhs(op: BinaryOp) -> Self {
        let (l_bp, _) = parser::binary_binding_power(op);
        Self {
            min_l_bp: 0,
            min_r_bp: l_bp + 1,
            space_before_unary_neg: false,
        }
    }

    const fn rhs(op: BinaryOp) -> Self {
        let (_, r_bp) = parser::binary_binding_power(op);
        Self {
            min_l_bp: r_bp,
            min_r_bp: 0,
            space_before_unary_neg: false,
        }
    }
}

#[derive(Copy, Clone)]
enum ExprNode<'a> {
    Ast(&'a Expr),
    Const {
        expr: &'a ResolvedConstExpr,
        span: Span,
    },
    Gate {
        expr: &'a GateExpr,
        params: &'a [Ident],
        span: Span,
    },
}

enum StrippedExpr<'a> {
    Real(&'a str, Span),
    Int(&'a str, Span),
    Pi,
    Ident(&'a str, Span),
    UnaryNeg(ExprNode<'a>),
    Binary(BinaryOp, ExprNode<'a>, ExprNode<'a>),
    MathCall(MathFunc, ExprNode<'a>),
    Error(Span),
}

impl<'a> ExprNode<'a> {
    fn strip_transparent(self) -> StrippedExpr<'a> {
        match self {
            Self::Ast(mut expr) => loop {
                match expr {
                    Expr::Group { expr: inner, .. }
                    | Expr::Unary {
                        op: UnaryOp::Pos,
                        operand: inner,
                        ..
                    } => expr = inner,
                    Expr::Real(lit) => return StrippedExpr::Real(&lit.raw, lit.span),
                    Expr::Int(lit) => return StrippedExpr::Int(&lit.raw, lit.span),
                    Expr::Pi(_) => return StrippedExpr::Pi,
                    Expr::Ident(ident) => return StrippedExpr::Ident(&ident.name, ident.span),
                    Expr::Unary {
                        op: UnaryOp::Neg,
                        operand,
                        ..
                    } => return StrippedExpr::UnaryNeg(Self::Ast(operand)),
                    Expr::Binary { op, lhs, rhs, .. } => {
                        return StrippedExpr::Binary(*op, Self::Ast(lhs), Self::Ast(rhs));
                    }
                    Expr::MathCall { func, arg, .. } => {
                        return StrippedExpr::MathCall(*func, Self::Ast(arg));
                    }
                    Expr::Error(span) => return StrippedExpr::Error(*span),
                }
            },
            Self::Const { mut expr, span } => loop {
                match expr {
                    ResolvedConstExpr::Unary {
                        op: UnaryOp::Pos,
                        operand,
                    } => expr = operand,
                    ResolvedConstExpr::Real(raw) => return StrippedExpr::Real(raw, span),
                    ResolvedConstExpr::Int(value) => {
                        return StrippedExpr::Int(value.as_str(), span);
                    }
                    ResolvedConstExpr::Pi => return StrippedExpr::Pi,
                    ResolvedConstExpr::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    } => {
                        return StrippedExpr::UnaryNeg(Self::Const {
                            expr: operand,
                            span,
                        });
                    }
                    ResolvedConstExpr::Binary { op, lhs, rhs } => {
                        return StrippedExpr::Binary(
                            *op,
                            Self::Const { expr: lhs, span },
                            Self::Const { expr: rhs, span },
                        );
                    }
                    ResolvedConstExpr::MathCall { func, arg } => {
                        return StrippedExpr::MathCall(*func, Self::Const { expr: arg, span });
                    }
                }
            },
            Self::Gate {
                mut expr,
                params,
                span,
            } => loop {
                match expr {
                    GateExpr::Unary {
                        op: UnaryOp::Pos,
                        operand,
                    } => expr = operand,
                    GateExpr::Real(raw) => return StrippedExpr::Real(raw, span),
                    GateExpr::Int(value) => return StrippedExpr::Int(value.as_str(), span),
                    GateExpr::Pi => return StrippedExpr::Pi,
                    GateExpr::Param(id) => {
                        return match params.get(id.index()) {
                            Some(ident) => StrippedExpr::Ident(&ident.name, ident.span),
                            None => StrippedExpr::Error(span),
                        };
                    }
                    GateExpr::Unary {
                        op: UnaryOp::Neg,
                        operand,
                    } => {
                        return StrippedExpr::UnaryNeg(Self::Gate {
                            expr: operand,
                            params,
                            span,
                        });
                    }
                    GateExpr::Binary { op, lhs, rhs } => {
                        return StrippedExpr::Binary(
                            *op,
                            Self::Gate {
                                expr: lhs,
                                params,
                                span,
                            },
                            Self::Gate {
                                expr: rhs,
                                params,
                                span,
                            },
                        );
                    }
                    GateExpr::MathCall { func, arg } => {
                        return StrippedExpr::MathCall(
                            *func,
                            Self::Gate {
                                expr: arg,
                                params,
                                span,
                            },
                        );
                    }
                }
            },
        }
    }
}

fn needs_parens(expr: &StrippedExpr<'_>, ctx: ExprCtx) -> bool {
    match expr {
        StrippedExpr::UnaryNeg(_) => parser::PREFIX_UNARY_R_BP < ctx.min_r_bp,
        StrippedExpr::Binary(op, ..) => {
            let (l_bp, r_bp) = parser::binary_binding_power(*op);
            l_bp < ctx.min_l_bp || r_bp < ctx.min_r_bp
        }
        StrippedExpr::Real(..)
        | StrippedExpr::Int(..)
        | StrippedExpr::Pi
        | StrippedExpr::Ident(..)
        | StrippedExpr::MathCall(..)
        | StrippedExpr::Error(_) => false,
    }
}

enum ExprTask<'a> {
    Emit { node: ExprNode<'a>, ctx: ExprCtx },
    Text(&'static str),
}

fn write_expr_iter(buf: &mut OutputBuf, root: ExprNode<'_>) -> Result<(), EmitError> {
    let mut stack = vec![ExprTask::Emit {
        node: root,
        ctx: ExprCtx::ROOT,
    }];
    while let Some(task) = stack.pop() {
        match task {
            ExprTask::Text(text) => buf.push_str(text)?,
            ExprTask::Emit { node, ctx } => {
                let stripped = node.strip_transparent();
                let parens = needs_parens(&stripped, ctx);
                if parens {
                    buf.push_char('(')?;
                    stack.push(ExprTask::Text(")"));
                }
                match stripped {
                    StrippedExpr::Real(raw, span) => write_real_literal(buf, raw, span)?,
                    StrippedExpr::Int(raw, span) => write_int_literal(buf, raw, span)?,
                    StrippedExpr::Pi => buf.push_str("pi")?,
                    StrippedExpr::Ident(name, span) => write_ident(buf, name, span)?,
                    StrippedExpr::UnaryNeg(operand) => {
                        if !parens && ctx.space_before_unary_neg {
                            buf.push_char(' ')?;
                        }
                        buf.push_char('-')?;
                        stack.push(ExprTask::Emit {
                            node: operand,
                            ctx: ExprCtx::UNARY_NEG,
                        });
                    }
                    StrippedExpr::Binary(op, lhs, rhs) => {
                        stack.push(ExprTask::Emit {
                            node: rhs,
                            ctx: ExprCtx::rhs(op),
                        });
                        stack.push(ExprTask::Text(binary_op_str(op)));
                        stack.push(ExprTask::Emit {
                            node: lhs,
                            ctx: ExprCtx::lhs(op),
                        });
                    }
                    StrippedExpr::MathCall(func, arg) => {
                        buf.push_str(math_func_str(func))?;
                        buf.push_char('(')?;
                        stack.push(ExprTask::Text(")"));
                        stack.push(ExprTask::Emit {
                            node: arg,
                            ctx: ExprCtx::ROOT,
                        });
                    }
                    StrippedExpr::Error(span) => return Err(EmitError::ContainsErrorNode { span }),
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ParseOptions, parse_with_options};

    fn emit_single_expr(expr: &Expr) -> String {
        let mut buf = OutputBuf::new(None);
        write_expr_iter(&mut buf, ExprNode::Ast(expr)).expect("valid test expr");
        buf.into_string()
    }

    fn canonicalize(expr: &Expr) -> Expr {
        match expr {
            Expr::Group { expr: inner, .. }
            | Expr::Unary {
                op: UnaryOp::Pos,
                operand: inner,
                ..
            } => canonicalize(inner),
            Expr::Real(lit) => Expr::real_raw(lit.raw.clone()),
            Expr::Int(lit) => Expr::int_raw(lit.raw.clone()),
            Expr::Pi(_) => Expr::pi_lit(),
            Expr::Ident(ident) => Expr::ident(ident.name.clone()),
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => Expr::neg(canonicalize(operand)),
            Expr::Binary { op, lhs, rhs, .. } => Expr::Binary {
                op: *op,
                lhs: Box::new(canonicalize(lhs)),
                rhs: Box::new(canonicalize(rhs)),
                span: Span::DUMMY,
            },
            Expr::MathCall { func, arg, .. } => Expr::MathCall {
                func: *func,
                arg: Box::new(canonicalize(arg)),
                span: Span::DUMMY,
            },
            Expr::Error(_) => Expr::Error(Span::DUMMY),
        }
    }

    #[test]
    fn exhaustive_depth_three_expression_trees_round_trip() {
        let bin_ops = [
            BinaryOp::Add,
            BinaryOp::Sub,
            BinaryOp::Mul,
            BinaryOp::Div,
            BinaryOp::Pow,
        ];
        let mut d1 = vec![Expr::int(1), Expr::ident("a")];
        let mut d2 = Vec::new();
        for op in bin_ops {
            d2.push(Expr::Binary {
                op,
                lhs: Box::new(Expr::ident("a")),
                rhs: Box::new(Expr::ident("b")),
                span: Span::DUMMY,
            });
        }
        d2.push(Expr::neg(Expr::ident("a")));
        d2.push(Expr::Unary {
            op: UnaryOp::Pos,
            operand: Box::new(Expr::neg(Expr::ident("a"))),
            span: Span::DUMMY,
        });
        d1.extend(d2.iter().cloned());

        let mut cases = d1.clone();
        for inner in &d2 {
            cases.push(Expr::neg(inner.clone()));
            for op in bin_ops {
                cases.push(Expr::Binary {
                    op,
                    lhs: Box::new(inner.clone()),
                    rhs: Box::new(Expr::ident("c")),
                    span: Span::DUMMY,
                });
                cases.push(Expr::Binary {
                    op,
                    lhs: Box::new(Expr::ident("c")),
                    rhs: Box::new(inner.clone()),
                    span: Span::DUMMY,
                });
            }
        }
        for lhs in &d2 {
            for rhs in &d2 {
                for op in bin_ops {
                    cases.push(Expr::Binary {
                        op,
                        lhs: Box::new(lhs.clone()),
                        rhs: Box::new(rhs.clone()),
                        span: Span::DUMMY,
                    });
                }
            }
        }

        for expr in cases {
            let text = emit_single_expr(&expr);
            let src = format!("OPENQASM 2.0;\nU({text}, 0, 0) q[0];\n");
            let parsed = parse_with_options(&src, &ParseOptions::strict());
            assert!(
                parsed.diagnostics.is_empty(),
                "emitted `{text}` failed strict parse: {:?}",
                parsed.diagnostics
            );
            let Stmt::QOp(QOp::UGate(u)) = &parsed.program.statements[0] else {
                panic!("expected U gate statement");
            };
            assert_eq!(
                canonicalize(&u.params[0]),
                canonicalize(&expr),
                "round-trip mismatch for emitted `{text}`"
            );
        }
    }

    #[test]
    fn emit_error_display_truncates_and_escapes_long_payloads() {
        let huge = "\0".repeat(200);
        let err = EmitError::InvalidIncludePath {
            path: huge,
            span: Span::DUMMY,
        };
        let rendered = err.to_string();
        assert!(rendered.contains("..."));
        assert!(!rendered.contains('\0'));
        assert!(rendered.len() < 512);
    }

    #[test]
    fn push_usize_formats_zero_small_and_max() {
        for value in [0usize, 1, 9, 10, 42, 123_456_789, usize::MAX] {
            let mut buf = OutputBuf::new(None);
            buf.push_usize(value).expect("unbounded push_usize");
            assert_eq!(buf.into_string(), value.to_string());
        }
    }

    #[test]
    fn strict_real_parts_splits_expected_forms() {
        assert_eq!(strict_real_parts("0.5"), Some(("0.5", "")));
        assert_eq!(strict_real_parts(".5"), Some((".5", "")));
        assert_eq!(strict_real_parts("5."), Some(("5.", "")));
        assert_eq!(strict_real_parts("1.e3"), Some(("1.e3", "")));
        assert_eq!(strict_real_parts("1e-5"), Some(("1", "e-5")));
        assert_eq!(strict_real_parts("2E+3"), Some(("2", "E+3")));
        assert_eq!(strict_real_parts("42"), None);
        assert_eq!(strict_real_parts(""), None);
    }

    #[test]
    fn output_buf_counts_utf8_bytes_not_chars() {
        let s = "量子"; // 2 scalars, 6 UTF-8 bytes
        let mut ok_buf = OutputBuf::new(Some(6));
        ok_buf.push_str(s).expect("exact UTF-8 byte length fits");
        assert_eq!(ok_buf.into_string(), s);

        let mut small_buf = OutputBuf::new(Some(5));
        assert_eq!(
            small_buf.push_str(s),
            Err(EmitError::OutputTooLarge { limit: 5 })
        );

        let mut char_buf = OutputBuf::new(Some(2));
        assert_eq!(
            char_buf.push_char('量'),
            Err(EmitError::OutputTooLarge { limit: 2 })
        );
    }

    #[test]
    fn synthesize_ident_terminates_at_usize_max_without_wrapping() {
        let span = Span::DUMMY;
        let max_name = format!("p{}", usize::MAX);
        let empty = HashSet::new();
        let mut counter = Some(usize::MAX);
        assert_eq!(
            synthesize_ident('p', &mut counter, &empty, span),
            Ok(max_name.clone())
        );
        assert_eq!(counter, None);
        assert_eq!(
            synthesize_ident('p', &mut counter, &empty, span),
            Err(EmitError::ContainsErrorNode { span })
        );

        let mut reserved = HashSet::new();
        reserved.insert(max_name.as_str());
        let mut counter = Some(usize::MAX);
        assert_eq!(
            synthesize_ident('p', &mut counter, &reserved, span),
            Err(EmitError::ContainsErrorNode { span })
        );
    }

    #[test]
    fn write_resolved_op_rejects_nested_if_without_emitting_double_if() {
        let verified = crate::analyze("m.qasm", "OPENQASM 2.0;\nqreg q[1];\ncreg c[1];\n")
            .into_verified()
            .unwrap();
        let resolved = verified.as_resolved();
        let cond = crate::resolved::Condition {
            register: resolved.cregs()[0].id(),
            value: crate::UnsignedInt::from_decimal_str("1").unwrap(),
        };
        let inner_span = Span::new(qasmkit_common::SourceId::ROOT, 10, 20);
        let nested = ResolvedOp::If {
            condition: cond.clone(),
            op: Box::new(ResolvedOp::If {
                condition: cond,
                op: Box::new(ResolvedOp::Reset {
                    target: QubitRef::Register(resolved.qregs()[0].id()),
                    span: inner_span,
                }),
                span: inner_span,
            }),
            span: Span::new(qasmkit_common::SourceId::ROOT, 0, 20),
        };
        let opts = EmitOptions::default();
        let mut emitter = Emitter::new(&opts).unwrap();
        assert_eq!(
            emitter.write_resolved_op(resolved, &nested),
            Err(EmitError::ContainsErrorNode { span: inner_span })
        );
    }
}
