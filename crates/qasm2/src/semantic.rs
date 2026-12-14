//! Single-pass semantic analyzer and reusable raw AST legality predicates.
//!
//! Declarations share a single global namespace with strict declare-before-use
//! ordering. Malformed or errored statements are omitted from [`ResolvedProgram`]
//! while marking `complete = false`, so handle indices stay valid and incomplete
//! programs can never be wrapped in [`crate::VerifiedProgram`].

use std::collections::HashMap;

use qasmkit_common::{Diagnostic, DiagnosticPolicy, Severity, Span, Version};

use crate::ast::{
    Argument, CxGateOp, Expr, GateCallOp, GateDecl, GateOp, Ident, IfCondition, IntLiteral,
    OpaqueDecl, QOp, Stmt, UGateOp, VersionHeader,
};
use crate::bigint::UnsignedInt;
use crate::diagnostic::{self as diag, by_policy, error};
use crate::lexer;
use crate::options::SemanticOptions;
use crate::parser;
use crate::resolved::{
    AnalyzeOutput, BarrierTargets, Binding, CRegId, CRegSymbol, Clbit, ClbitRef, Condition,
    ConstAngle, ExprType, Expression, GateBarrierTargets, GateExpr, GateId, GateKind, GateQubitId,
    GateSymbol, ParamId, QRegId, QRegSymbol, Qubit, QubitRef, Reference, ResolvedConstExpr,
    ResolvedGateOp, ResolvedOp, ResolvedProgram,
};
use crate::token::TokenKind;

/// Returns `true` if `name` is a valid non-keyword OpenQASM 2 identifier (`[a-z][A-Za-z0-9_]*`).
pub(crate) fn is_valid_ident(name: &str) -> bool {
    let bytes = name.as_bytes();
    matches!(bytes.first(), Some(b'a'..=b'z'))
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && TokenKind::keyword(name).is_none()
}

/// Returns `true` if `raw` matches a syntactically valid OpenQASM 2 real literal
/// (strict form with `.` or relaxed exponent-without-decimal form such as `1e-5`).
pub(crate) fn is_valid_real_literal(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let has_int = i > int_start;
    let has_dot = if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        true
    } else {
        false
    };
    let frac_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let has_frac = i > frac_start;
    if !has_int && !has_frac {
        return false;
    }
    let has_exp = i < bytes.len() && matches!(bytes[i], b'e' | b'E');
    if has_exp {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len() && (has_dot || has_exp)
}

/// Returns `true` if `header` encodes a supported OpenQASM 2 version whose `raw`
/// token text and parsed `version` field agree.
///
/// Uses explicit component matching instead of the structural `Ord` on [`Version`].
pub(crate) fn is_valid_version_header(header: &VersionHeader) -> bool {
    if header.raw.contains('.') {
        matches!(
            parser::parse_strict_real_version(&header.raw),
            Some(v) if v.major == 2 && v.minor == Some(0) && header.version == Some(v)
        )
    } else if parser::is_canonical_uint(&header.raw) {
        matches!(
            header.raw.parse::<u32>(),
            Ok(2) if header.version == Some(Version::major_only(2))
        )
    } else {
        false
    }
}

fn name_snippet(raw: &str) -> String {
    lexer::format_diagnostic_snippet(raw, true)
}

fn num_snippet(raw: &str) -> String {
    lexer::format_diagnostic_snippet(raw, false)
}

/// Analyzes an already-expanded slice of top-level statements under `options`.
pub(crate) fn analyze_program(
    version: Option<&VersionHeader>,
    statements: &[Stmt],
    options: &SemanticOptions,
    embedded: &crate::expand::EmbeddedSources,
    diagnostic_limit: usize,
) -> AnalyzeOutput {
    let mut analyzer = Analyzer {
        embedded,
        options,
        condition_work: options.max_condition_bit_work,
        globals: HashMap::new(),
        qregs: Vec::new(),
        cregs: Vec::new(),
        gates: Vec::new(),
        operations: Vec::new(),
        references: Vec::new(),
        expressions: Vec::new(),
        diagnostics: Vec::new(),
        diagnostic_limit,
        has_error: false,
        complete: true,
    };

    let resolved_version = match version {
        None => None,
        Some(header) if is_valid_version_header(header) => header.version,
        Some(_) => {
            analyzer.complete = false;
            None
        }
    };

    analyzer.register_custom_gates();
    for stmt in statements {
        analyzer.analyze_stmt(stmt);
    }

    let program = ResolvedProgram::new(
        resolved_version,
        analyzer.qregs,
        analyzer.cregs,
        analyzer.gates,
        analyzer.operations,
        analyzer.references,
        analyzer.expressions,
    );
    AnalyzeOutput::new(program, analyzer.complete, analyzer.diagnostics)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum GlobalSymbol {
    QReg(QRegId),
    CReg(CRegId),
    Gate(GateId),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum LocalSymbol {
    Param(ParamId),
    Qubit(GateQubitId),
    /// Assigned when a classical parameter and a quantum parameter share the same name
    /// (already diagnosed with `Q2S008`) to suppress cascading `Q2S004` diagnostics.
    Ambiguous,
}

type GateLocals<'s> = HashMap<&'s str, (LocalSymbol, Span)>;

struct Analyzer<'a> {
    embedded: &'a crate::expand::EmbeddedSources,
    options: &'a SemanticOptions,
    condition_work: Option<usize>,
    globals: HashMap<String, GlobalSymbol>,
    qregs: Vec<QRegSymbol>,
    cregs: Vec<CRegSymbol>,
    gates: Vec<GateSymbol>,
    operations: Vec<ResolvedOp>,
    references: Vec<Reference>,
    expressions: Vec<Expression>,
    diagnostics: Vec<Diagnostic>,
    diagnostic_limit: usize,
    has_error: bool,
    complete: bool,
}

impl Analyzer<'_> {
    /// Single choke point for emitting semantic diagnostics.
    /// Any error automatically prevents upgrading to `VerifiedProgram`.
    fn emit(&mut self, diagnostic: Diagnostic) {
        if diagnostic.is_error() {
            self.complete = false;
        }
        if self.diagnostics.len() >= self.diagnostic_limit {
            // Keep the first error visible if earlier warnings filled the budget.
            if !diagnostic.is_error() || self.has_error {
                return;
            }
            self.diagnostics.pop();
        }
        self.has_error |= diagnostic.is_error();
        self.diagnostics.push(diagnostic);
    }

    fn emit_policy(&mut self, policy: DiagnosticPolicy, diagnostic: Option<Diagnostic>) -> bool {
        if let Some(d) = diagnostic {
            self.emit(d);
        }
        policy != DiagnosticPolicy::Error
    }

    fn register_custom_gates(&mut self) {
        for sig in &self.options.custom_gates {
            if !is_valid_ident(&sig.name) {
                self.emit(error(
                    diag::Q2S001,
                    format!("invalid custom gate name `{}`", name_snippet(&sig.name)),
                    Span::DUMMY,
                ));
                continue;
            }
            if sig.num_qubits == 0 {
                self.emit(error(
                    diag::Q2S001,
                    format!(
                        "custom gate `{}` must take at least one qubit",
                        name_snippet(&sig.name)
                    ),
                    Span::DUMMY,
                ));
                continue;
            }
            if self.globals.contains_key(&sig.name) {
                self.emit(error(
                    diag::Q2S001,
                    format!("duplicate custom gate `{}`", name_snippet(&sig.name)),
                    Span::DUMMY,
                ));
                continue;
            }
            let Ok(raw_id) = u32::try_from(self.gates.len()) else {
                self.complete = false;
                continue;
            };
            let id = GateId::new(raw_id);
            self.gates.push(GateSymbol::new(
                id,
                sig.name.clone(),
                sig.num_params,
                sig.num_qubits,
                GateKind::CustomBuiltin,
                Span::DUMMY,
                None,
            ));
            self.globals
                .insert(sig.name.clone(), GlobalSymbol::Gate(id));
        }
    }

    fn check_global_available(&mut self, name: &Ident) -> bool {
        let Some(&existing) = self.globals.get(&name.name) else {
            return true;
        };
        let (first_span, is_custom_builtin) = match existing {
            GlobalSymbol::QReg(id) => (
                self.qregs
                    .get(id.index())
                    .map_or(Span::DUMMY, QRegSymbol::span),
                false,
            ),
            GlobalSymbol::CReg(id) => (
                self.cregs
                    .get(id.index())
                    .map_or(Span::DUMMY, CRegSymbol::span),
                false,
            ),
            GlobalSymbol::Gate(id) => match self.gates.get(id.index()) {
                Some(sym) => (sym.span(), matches!(sym.kind(), GateKind::CustomBuiltin)),
                None => (Span::DUMMY, false),
            },
        };
        let preview = name_snippet(&name.name);
        let mut d = error(
            diag::Q2S002,
            format!("duplicate declaration of `{preview}`"),
            name.span,
        );
        if !first_span.source.is_synthetic() {
            d = d.with_secondary_label(first_span, "first declared here");
        } else if is_custom_builtin {
            d = d.with_note(format!(
                "`{preview}` was pre-registered as a custom built-in gate"
            ));
        }
        self.emit(d);
        false
    }

    fn parse_register_size(&mut self, size: &IntLiteral) -> Option<usize> {
        if !parser::is_canonical_uint(&size.raw) {
            self.complete = false;
            return None;
        }
        let Ok(len) = size.raw.parse::<usize>() else {
            let preview = num_snippet(&size.raw);
            self.emit(error(
                diag::Q2S005,
                format!("register length `{preview}` overflows platform size limit"),
                size.span,
            ));
            return None;
        };
        if len == 0 && !self.options.allow_zero_length_register {
            self.emit(error(
                diag::Q2S006,
                "zero-length register is not allowed",
                size.span,
            ));
            return None;
        }
        Some(len)
    }

    fn analyze_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Empty(_) => {}
            Stmt::Error(_) => {
                self.complete = false;
            }
            Stmt::Include { span, .. } => {
                self.emit(
                    error(diag::Q2S020, "unexpanded `include` statement", *span)
                        .with_note("run `expand` before semantic analysis"),
                );
            }
            Stmt::QReg { name, size, span } => self.analyze_qreg(name, size, *span),
            Stmt::CReg { name, size, span } => self.analyze_creg(name, size, *span),
            Stmt::Gate(decl) => self.analyze_gate_decl(decl),
            Stmt::Opaque(decl) => self.analyze_opaque_decl(decl),
            Stmt::QOp(op) => {
                if let Some(resolved) = self.resolve_top_qop(op) {
                    self.operations.push(resolved);
                } else {
                    self.complete = false;
                }
            }
            Stmt::If {
                condition,
                op,
                span,
            } => {
                let cond = self.resolve_if_condition(condition);
                let inner = self.resolve_top_qop(op);
                if let (Some(condition), Some(inner)) = (cond, inner) {
                    self.operations.push(ResolvedOp::If {
                        condition,
                        op: Box::new(inner),
                        span: *span,
                    });
                } else {
                    self.complete = false;
                }
            }
            Stmt::Barrier { qubits, span } => self.analyze_top_barrier(qubits, *span),
        }
    }

    fn analyze_qreg(&mut self, name: &Ident, size: &IntLiteral, span: Span) {
        if !is_valid_ident(&name.name) {
            self.complete = false;
            return;
        }
        let name_ok = self.check_global_available(name);
        let len = self.parse_register_size(size);
        let (true, Some(len)) = (name_ok, len) else {
            self.complete = false;
            return;
        };
        let Ok(raw_id) = u32::try_from(self.qregs.len()) else {
            self.complete = false;
            return;
        };
        let id = QRegId::new(raw_id);
        self.qregs
            .push(QRegSymbol::new(id, name.name.clone(), len, span));
        self.globals
            .insert(name.name.clone(), GlobalSymbol::QReg(id));
    }

    fn analyze_creg(&mut self, name: &Ident, size: &IntLiteral, span: Span) {
        if !is_valid_ident(&name.name) {
            self.complete = false;
            return;
        }
        let name_ok = self.check_global_available(name);
        let len = self.parse_register_size(size);
        let (true, Some(len)) = (name_ok, len) else {
            self.complete = false;
            return;
        };
        let Ok(raw_id) = u32::try_from(self.cregs.len()) else {
            self.complete = false;
            return;
        };
        let id = CRegId::new(raw_id);
        self.cregs
            .push(CRegSymbol::new(id, name.name.clone(), len, span));
        self.globals
            .insert(name.name.clone(), GlobalSymbol::CReg(id));
    }

    fn resolve_gate_header<'s>(
        &mut self,
        params: &'s [Ident],
        qubits: &'s [Ident],
    ) -> (GateLocals<'s>, u32, bool) {
        let mut locals: GateLocals<'s> =
            HashMap::with_capacity(params.len().saturating_add(qubits.len()));
        let mut ok = true;

        for (idx, ident) in params.iter().enumerate() {
            if !is_valid_ident(&ident.name) {
                self.complete = false;
                ok = false;
                continue;
            }
            if let Some(&(_, first_span)) = locals.get(ident.name.as_str()) {
                self.emit(
                    error(
                        diag::Q2S008,
                        format!("duplicate gate parameter `{}`", name_snippet(&ident.name)),
                        ident.span,
                    )
                    .with_secondary_label(first_span, "first declared here"),
                );
                ok = false;
                continue;
            }
            if !self.check_param_shadowing(ident) {
                ok = false;
            }
            let Ok(raw_id) = u32::try_from(idx) else {
                self.complete = false;
                ok = false;
                continue;
            };
            locals.insert(
                ident.name.as_str(),
                (LocalSymbol::Param(ParamId::new(raw_id)), ident.span),
            );
        }

        let mut qubit_count = 0u32;
        for (idx, ident) in qubits.iter().enumerate() {
            if !is_valid_ident(&ident.name) {
                self.complete = false;
                ok = false;
                continue;
            }
            if let Some(entry) = locals.get_mut(ident.name.as_str()) {
                let first_span = entry.1;
                if matches!(entry.0, LocalSymbol::Param(_)) {
                    entry.0 = LocalSymbol::Ambiguous;
                }
                self.emit(
                    error(
                        diag::Q2S008,
                        format!("duplicate gate parameter `{}`", name_snippet(&ident.name)),
                        ident.span,
                    )
                    .with_secondary_label(first_span, "first declared here"),
                );
                ok = false;
                continue;
            }
            if !self.check_param_shadowing(ident) {
                ok = false;
            }
            let Ok(raw_id) = u32::try_from(idx) else {
                self.complete = false;
                ok = false;
                continue;
            };
            qubit_count = raw_id.saturating_add(1);
            locals.insert(
                ident.name.as_str(),
                (LocalSymbol::Qubit(GateQubitId::new(raw_id)), ident.span),
            );
        }

        (locals, qubit_count, ok)
    }

    fn check_param_shadowing(&mut self, ident: &Ident) -> bool {
        if self.options.allow_gate_param_shadowing {
            return true;
        }
        let Some(&GlobalSymbol::Gate(gid)) = self.globals.get(&ident.name) else {
            return true;
        };
        let preview = name_snippet(&ident.name);
        let mut d = error(
            diag::Q2S009,
            format!("gate parameter `{preview}` shadows global gate"),
            ident.span,
        );
        if let Some(sym) = self.gates.get(gid.index()) {
            if !sym.span().source.is_synthetic() {
                d = d.with_secondary_label(sym.span(), "global gate declared here");
            } else if matches!(sym.kind(), GateKind::CustomBuiltin) {
                d = d.with_note(format!(
                    "`{preview}` was pre-registered as a custom built-in gate"
                ));
            }
        }
        self.emit(d);
        false
    }

    fn analyze_gate_decl(&mut self, decl: &GateDecl) {
        if !is_valid_ident(&decl.name.name) || decl.qubits.is_empty() {
            self.complete = false;
            return;
        }
        if !self.check_global_available(&decl.name) {
            return;
        }
        let (locals, qubit_count, header_ok) = self.resolve_gate_header(&decl.params, &decl.qubits);
        let first_reference = self.references.len();
        let mut body = Vec::with_capacity(decl.body.len());
        let mut body_ok = true;
        for op in &decl.body {
            if let Some(resolved) = self.resolve_gate_op(op, &decl.name.name, &locals, qubit_count)
            {
                body.push(resolved);
            } else {
                body_ok = false;
                self.complete = false;
            }
        }
        if !header_ok || !body_ok {
            self.references.truncate(first_reference);
            self.complete = false;
            return;
        }
        let Ok(raw_id) = u32::try_from(self.gates.len()) else {
            self.references.truncate(first_reference);
            self.complete = false;
            return;
        };
        let id = GateId::new(raw_id);
        self.gates.push(GateSymbol::new(
            id,
            decl.name.name.clone(),
            decl.params.len(),
            decl.qubits.len(),
            GateKind::User {
                params: decl.params.clone(),
                qubits: decl.qubits.clone(),
                body,
            },
            decl.span,
            self.embedded.get(decl.span.source),
        ));
        self.globals
            .insert(decl.name.name.clone(), GlobalSymbol::Gate(id));
    }

    fn analyze_opaque_decl(&mut self, decl: &OpaqueDecl) {
        if !is_valid_ident(&decl.name.name) || decl.qubits.is_empty() {
            self.complete = false;
            return;
        }
        if !self.check_global_available(&decl.name) {
            return;
        }
        let (_, _, header_ok) = self.resolve_gate_header(&decl.params, &decl.qubits);
        if !header_ok {
            self.complete = false;
            return;
        }
        let Ok(raw_id) = u32::try_from(self.gates.len()) else {
            self.complete = false;
            return;
        };
        let id = GateId::new(raw_id);
        self.gates.push(GateSymbol::new(
            id,
            decl.name.name.clone(),
            decl.params.len(),
            decl.qubits.len(),
            GateKind::Opaque {
                params: decl.params.clone(),
                qubits: decl.qubits.clone(),
            },
            decl.span,
            self.embedded.get(decl.span.source),
        ));
        self.globals
            .insert(decl.name.name.clone(), GlobalSymbol::Gate(id));
    }

    fn resolve_gate_op(
        &mut self,
        op: &GateOp,
        current_gate: &str,
        locals: &GateLocals<'_>,
        qubit_count: u32,
    ) -> Option<ResolvedGateOp> {
        match op {
            GateOp::Error(_) => {
                self.complete = false;
                None
            }
            GateOp::UGate(UGateOp {
                params,
                target,
                span,
            }) => {
                let mut resolved_params = Vec::with_capacity(params.len());
                let mut ok = self.check_u_arity(params.len(), *span);
                for expr in params {
                    if let Some(ge) = self.resolve_gate_expr(expr, locals) {
                        resolved_params.push(ge);
                    } else {
                        ok = false;
                    }
                }
                let target = self.resolve_gate_arg(target, locals);
                let (true, Some(target)) = (ok, target) else {
                    return None;
                };
                let [theta, phi, lambda]: [GateExpr; 3] = resolved_params.try_into().ok()?;
                Some(ResolvedGateOp::UGate {
                    theta,
                    phi,
                    lambda,
                    target,
                    span: *span,
                })
            }
            GateOp::CxGate(CxGateOp {
                control,
                target,
                span,
            }) => {
                let c = self.resolve_gate_arg(control, locals);
                let t = self.resolve_gate_arg(target, locals);
                let (Some(c), Some(t)) = (c, t) else {
                    return None;
                };
                if !self.check_gate_qubit_overlap(
                    &[(c, control.span()), (t, target.span())],
                    DiagnosticPolicy::Error,
                    diag::Q2S014,
                    "duplicate qubit in gate call",
                ) {
                    return None;
                }
                Some(ResolvedGateOp::CxGate {
                    control: c,
                    target: t,
                    span: *span,
                })
            }
            GateOp::GateCall(GateCallOp {
                name,
                params,
                qubits,
                span,
                ..
            }) => {
                let callee = self.resolve_gate_callee(name, Some((current_gate, locals)));
                let mut resolved_params = Vec::with_capacity(params.len());
                let mut ok = callee.is_some();
                for expr in params {
                    if let Some(ge) = self.resolve_gate_expr(expr, locals) {
                        resolved_params.push(ge);
                    } else {
                        ok = false;
                    }
                }
                let mut resolved_qubits = Vec::with_capacity(qubits.len());
                let mut qubits_ok = true;
                for arg in qubits {
                    if let Some(qid) = self.resolve_gate_arg(arg, locals) {
                        resolved_qubits.push((qid, arg.span()));
                    } else {
                        qubits_ok = false;
                    }
                }
                let mut qubits_arity_ok = true;
                if let Some(gid) = callee {
                    let (params_match, qubits_match) =
                        self.check_gate_arity(gid, params.len(), qubits.len(), *span);
                    ok &= params_match && qubits_match;
                    qubits_arity_ok = qubits_match;
                }
                if qubits_ok
                    && qubits_arity_ok
                    && !self.check_gate_qubit_overlap(
                        &resolved_qubits,
                        DiagnosticPolicy::Error,
                        diag::Q2S014,
                        "duplicate qubit in gate call",
                    )
                {
                    ok = false;
                }
                if !ok || !qubits_ok {
                    return None;
                }
                let gate = callee?;
                Some(ResolvedGateOp::GateCall {
                    gate,
                    params: resolved_params,
                    qubits: resolved_qubits.into_iter().map(|(id, _)| id).collect(),
                    span: *span,
                })
            }
            GateOp::Barrier { qubits, span } => {
                if qubits.is_empty() {
                    return Some(ResolvedGateOp::Barrier {
                        targets: GateBarrierTargets::AllParams(qubit_count),
                        span: *span,
                    });
                }
                let mut resolved = Vec::with_capacity(qubits.len());
                let mut all_ok = true;
                for ident in qubits {
                    if let Some(qid) = self.resolve_gate_qubit_ident(ident, locals) {
                        resolved.push((qid, ident.span));
                    } else {
                        all_ok = false;
                    }
                }
                if !all_ok {
                    return None;
                }
                if !self.check_gate_qubit_overlap(
                    &resolved,
                    self.options.duplicate_barrier_qubit,
                    diag::Q2S016,
                    "duplicate qubit in `barrier`",
                ) {
                    return None;
                }
                Some(ResolvedGateOp::Barrier {
                    targets: GateBarrierTargets::Explicit(
                        resolved.into_iter().map(|(id, _)| id).collect(),
                    ),
                    span: *span,
                })
            }
        }
    }

    fn resolve_gate_arg(&mut self, arg: &Argument, locals: &GateLocals<'_>) -> Option<GateQubitId> {
        match arg {
            Argument::Indexed { .. } => {
                // Parser already emits `Q2P010` for indexed gate-body operands; direct AST
                // callers still get `complete = false` without fabricating a duplicate code.
                self.complete = false;
                None
            }
            Argument::Register { name, .. } => self.resolve_gate_qubit_ident(name, locals),
        }
    }

    fn resolve_gate_qubit_ident(
        &mut self,
        ident: &Ident,
        locals: &GateLocals<'_>,
    ) -> Option<GateQubitId> {
        if !is_valid_ident(&ident.name) {
            self.complete = false;
            return None;
        }
        match locals.get(ident.name.as_str()).map(|(sym, _)| *sym) {
            Some(LocalSymbol::Qubit(id)) => {
                self.references.push(Reference {
                    span: ident.span,
                    target: Binding::Qubit(GateId::new(u32::try_from(self.gates.len()).ok()?), id),
                });
                Some(id)
            }
            Some(LocalSymbol::Ambiguous) => None,
            Some(LocalSymbol::Param(_)) => {
                self.emit(error(
                    diag::Q2S004,
                    format!(
                        "expected qubit parameter, found angle parameter `{}`",
                        name_snippet(&ident.name)
                    ),
                    ident.span,
                ));
                None
            }
            None => {
                let mut d = error(
                    diag::Q2S003,
                    format!("undeclared qubit parameter `{}`", name_snippet(&ident.name)),
                    ident.span,
                );
                if matches!(
                    self.globals.get(&ident.name),
                    Some(GlobalSymbol::QReg(_) | GlobalSymbol::CReg(_))
                ) {
                    d = d.with_note("global registers are not in scope inside `gate` bodies");
                }
                self.emit(d);
                None
            }
        }
    }

    fn resolve_gate_callee(
        &mut self,
        name: &Ident,
        gate_ctx: Option<(&str, &GateLocals<'_>)>,
    ) -> Option<GateId> {
        if !is_valid_ident(&name.name) {
            self.complete = false;
            return None;
        }
        let preview = name_snippet(&name.name);
        if let Some((current_gate, _)) = gate_ctx
            && name.name == current_gate
        {
            self.emit(error(
                diag::Q2S010,
                format!("recursive call to gate `{preview}` is not allowed"),
                name.span,
            ));
            return None;
        }
        match self.globals.get(&name.name).copied() {
            Some(GlobalSymbol::Gate(id)) => {
                self.references.push(Reference {
                    span: name.span,
                    target: Binding::Gate(id),
                });
                Some(id)
            }
            Some(GlobalSymbol::QReg(_)) => {
                if let Some((_, locals)) = gate_ctx {
                    self.emit_gate_body_non_gate_callee(name, locals, true);
                } else {
                    self.emit(error(
                        diag::Q2S004,
                        format!("expected gate, found quantum register `{preview}`"),
                        name.span,
                    ));
                }
                None
            }
            Some(GlobalSymbol::CReg(_)) => {
                if let Some((_, locals)) = gate_ctx {
                    self.emit_gate_body_non_gate_callee(name, locals, true);
                } else {
                    self.emit(error(
                        diag::Q2S004,
                        format!("expected gate, found classical register `{preview}`"),
                        name.span,
                    ));
                }
                None
            }
            None => {
                if let Some((_, locals)) = gate_ctx {
                    self.emit_gate_body_non_gate_callee(name, locals, false);
                } else {
                    self.emit(error(
                        diag::Q2S003,
                        format!("undeclared gate `{preview}`"),
                        name.span,
                    ));
                }
                None
            }
        }
    }

    fn emit_gate_body_non_gate_callee(
        &mut self,
        name: &Ident,
        locals: &GateLocals<'_>,
        is_global_register: bool,
    ) {
        let preview = name_snippet(&name.name);
        match locals.get(name.name.as_str()).map(|(sym, _)| *sym) {
            Some(LocalSymbol::Ambiguous) => {}
            Some(LocalSymbol::Param(_)) => self.emit(error(
                diag::Q2S004,
                format!("expected gate, found angle parameter `{preview}`"),
                name.span,
            )),
            Some(LocalSymbol::Qubit(_)) => self.emit(error(
                diag::Q2S004,
                format!("expected gate, found qubit parameter `{preview}`"),
                name.span,
            )),
            None => {
                let mut d = error(
                    diag::Q2S003,
                    format!("undeclared gate `{preview}`"),
                    name.span,
                );
                if is_global_register {
                    d = d.with_note("global registers are not in scope inside `gate` bodies");
                }
                self.emit(d);
            }
        }
    }

    fn resolve_top_qop(&mut self, op: &QOp) -> Option<ResolvedOp> {
        match op {
            QOp::Error(_) => {
                self.complete = false;
                None
            }
            QOp::UGate(UGateOp {
                params,
                target,
                span,
            }) => {
                let mut resolved_params = Vec::with_capacity(params.len());
                let mut ok = self.check_u_arity(params.len(), *span);
                for expr in params {
                    if let Some(angle) = self.resolve_const_angle(expr) {
                        resolved_params.push(angle);
                    } else {
                        ok = false;
                    }
                }
                let target = self.resolve_top_qubit(target);
                let (true, Some(target)) = (ok, target) else {
                    return None;
                };
                let [theta, phi, lambda]: [ConstAngle; 3] = resolved_params.try_into().ok()?;
                Some(ResolvedOp::UGate {
                    theta,
                    phi,
                    lambda,
                    target,
                    span: *span,
                })
            }
            QOp::CxGate(CxGateOp {
                control,
                target,
                span,
            }) => {
                let c = self.resolve_top_qubit(control);
                let t = self.resolve_top_qubit(target);
                let (Some(c), Some(t)) = (c, t) else {
                    return None;
                };
                let pairs = [(c, control.span()), (t, target.span())];
                let _broadcast_len = self.check_broadcast_alignment(&pairs)?;
                if !self.check_top_qubit_overlap(
                    &pairs,
                    DiagnosticPolicy::Error,
                    diag::Q2S014,
                    "duplicate or overlapping qubit in gate call",
                ) {
                    return None;
                }
                Some(ResolvedOp::CxGate {
                    control: c,
                    target: t,
                    span: *span,
                })
            }
            QOp::GateCall(GateCallOp {
                name,
                params,
                qubits,
                span,
                ..
            }) => {
                let callee = self.resolve_gate_callee(name, None);
                let mut resolved_params = Vec::with_capacity(params.len());
                let mut ok = callee.is_some();
                for expr in params {
                    if let Some(angle) = self.resolve_const_angle(expr) {
                        resolved_params.push(angle);
                    } else {
                        ok = false;
                    }
                }
                let mut resolved_qubits = Vec::with_capacity(qubits.len());
                let mut qubits_ok = true;
                for arg in qubits {
                    if let Some(qref) = self.resolve_top_qubit(arg) {
                        resolved_qubits.push((qref, arg.span()));
                    } else {
                        qubits_ok = false;
                    }
                }
                let mut qubits_arity_ok = true;
                if let Some(gid) = callee {
                    let (params_match, qubits_match) =
                        self.check_gate_arity(gid, params.len(), qubits.len(), *span);
                    ok &= params_match && qubits_match;
                    qubits_arity_ok = qubits_match;
                }
                if qubits_ok && qubits_arity_ok {
                    if self.check_broadcast_alignment(&resolved_qubits).is_some() {
                        if !self.check_top_qubit_overlap(
                            &resolved_qubits,
                            DiagnosticPolicy::Error,
                            diag::Q2S014,
                            "duplicate or overlapping qubit in gate call",
                        ) {
                            ok = false;
                        }
                    } else {
                        ok = false;
                    }
                }
                if !ok || !qubits_ok {
                    return None;
                }
                let gate = callee?;
                Some(ResolvedOp::GateCall {
                    gate,
                    params: resolved_params,
                    qubits: resolved_qubits.into_iter().map(|(q, _)| q).collect(),
                    span: *span,
                })
            }
            QOp::Measure { qubit, clbit, span } => {
                let q = self.resolve_top_qubit(qubit);
                let c = self.resolve_top_clbit(clbit);
                let (Some(q), Some(c)) = (q, c) else {
                    return None;
                };
                match (q, c) {
                    (QubitRef::Bit(_), ClbitRef::Bit(_)) => {}
                    (QubitRef::Register(qr), ClbitRef::Register(cr)) => {
                        let q_len = self.qregs.get(qr.index()).map_or(0, QRegSymbol::size);
                        let c_len = self.cregs.get(cr.index()).map_or(0, CRegSymbol::size);
                        if q_len != c_len {
                            self.emit(error(
                                diag::Q2S015,
                                format!(
                                    "mismatched register lengths in `measure`: quantum register has length {q_len}, classical register has length {c_len}"
                                ),
                                *span,
                            ));
                            return None;
                        }
                    }
                    _ => {
                        self.emit(error(
                            diag::Q2S015,
                            "`measure` operands must both be bits or both be registers of equal length",
                            *span,
                        ));
                        return None;
                    }
                }
                Some(ResolvedOp::Measure {
                    qubit: q,
                    clbit: c,
                    span: *span,
                })
            }
            QOp::Reset { target, span } => {
                let target = self.resolve_top_qubit(target)?;
                Some(ResolvedOp::Reset {
                    target,
                    span: *span,
                })
            }
        }
    }

    fn analyze_top_barrier(&mut self, qubits: &[Argument], span: Span) {
        if qubits.is_empty() {
            let Ok(count) = u32::try_from(self.qregs.len()) else {
                self.complete = false;
                return;
            };
            self.operations.push(ResolvedOp::Barrier {
                targets: BarrierTargets::DeclaredPrefix(count),
                span,
            });
            return;
        }
        let mut resolved = Vec::with_capacity(qubits.len());
        let mut all_ok = true;
        for arg in qubits {
            if let Some(qref) = self.resolve_top_qubit(arg) {
                resolved.push((qref, arg.span()));
            } else {
                all_ok = false;
            }
        }
        if !all_ok {
            self.complete = false;
            return;
        }
        let overlap_ok = self.check_top_qubit_overlap(
            &resolved,
            self.options.duplicate_barrier_qubit,
            diag::Q2S016,
            "duplicate or overlapping qubit in `barrier`",
        );
        if overlap_ok {
            self.operations.push(ResolvedOp::Barrier {
                targets: BarrierTargets::Explicit(resolved.into_iter().map(|(q, _)| q).collect()),
                span,
            });
        } else {
            self.complete = false;
        }
    }

    fn resolve_if_condition(&mut self, condition: &IfCondition) -> Option<Condition> {
        let preview = name_snippet(&condition.register.name);
        let reg = if !is_valid_ident(&condition.register.name) {
            self.complete = false;
            None
        } else {
            match self.globals.get(&condition.register.name).copied() {
                Some(GlobalSymbol::CReg(id)) => {
                    self.references.push(Reference {
                        span: condition.register.span,
                        target: Binding::CReg(id),
                    });
                    Some(id)
                }
                Some(GlobalSymbol::QReg(_)) => {
                    self.emit(error(
                        diag::Q2S004,
                        format!(
                            "expected classical register in `if` condition, found quantum register `{preview}`"
                        ),
                        condition.register.span,
                    ));
                    None
                }
                Some(GlobalSymbol::Gate(_)) => {
                    self.emit(error(
                        diag::Q2S004,
                        format!(
                            "expected classical register in `if` condition, found gate `{preview}`"
                        ),
                        condition.register.span,
                    ));
                    None
                }
                None => {
                    self.emit(error(
                        diag::Q2S003,
                        format!("undeclared classical register `{preview}`"),
                        condition.register.span,
                    ));
                    None
                }
            }
        };

        let value = if !parser::is_canonical_uint(&condition.value.raw) {
            self.complete = false;
            None
        } else {
            UnsignedInt::from_decimal_str(&condition.value.raw)
        };

        let (Some(register), Some(value)) = (reg, value) else {
            return None;
        };

        let width = self.cregs.get(register.index()).map_or(0, CRegSymbol::size);
        let Some(exceeds) = value.exceeds_bit_width_with_budget(width, &mut self.condition_work)
        else {
            self.emit(error(
                diag::Q2S021,
                "condition width checks exceeded max_condition_bit_work",
                condition.value.span,
            ));
            return None;
        };
        if exceeds {
            let val_preview = num_snippet(value.as_str());
            let policy = self.options.impossible_if_condition;
            let diag = by_policy(
                policy,
                diag::Q2S018,
                format!(
                    "`if` condition `{preview}` == {val_preview} is always false for {width}-bit register"
                ),
                condition.span,
            );
            if !self.emit_policy(policy, diag) {
                return None;
            }
        }

        Some(Condition { register, value })
    }

    fn resolve_top_qubit(&mut self, arg: &Argument) -> Option<QubitRef> {
        let (name, index) = match arg {
            Argument::Register { name, .. } => (name, None),
            Argument::Indexed { name, index, .. } => (name, Some(index)),
        };
        if !is_valid_ident(&name.name) {
            self.complete = false;
            return None;
        }
        let preview = name_snippet(&name.name);
        let id = match self.globals.get(&name.name).copied() {
            Some(GlobalSymbol::QReg(id)) => {
                self.references.push(Reference {
                    span: name.span,
                    target: Binding::QReg(id),
                });
                id
            }
            Some(GlobalSymbol::CReg(_)) => {
                self.emit(error(
                    diag::Q2S004,
                    format!("expected quantum register, found classical register `{preview}`"),
                    name.span,
                ));
                return None;
            }
            Some(GlobalSymbol::Gate(_)) => {
                self.emit(error(
                    diag::Q2S004,
                    format!("expected quantum register, found gate `{preview}`"),
                    name.span,
                ));
                return None;
            }
            None => {
                self.emit(error(
                    diag::Q2S003,
                    format!("undeclared quantum register `{preview}`"),
                    name.span,
                ));
                return None;
            }
        };
        match index {
            None => Some(QubitRef::Register(id)),
            Some(lit) => {
                let size = self.qregs.get(id.index()).map_or(0, QRegSymbol::size);
                let idx = self.resolve_bit_index(&preview, size, lit)?;
                Some(QubitRef::Bit(Qubit {
                    reg: id,
                    index: idx,
                }))
            }
        }
    }

    fn resolve_top_clbit(&mut self, arg: &Argument) -> Option<ClbitRef> {
        let (name, index) = match arg {
            Argument::Register { name, .. } => (name, None),
            Argument::Indexed { name, index, .. } => (name, Some(index)),
        };
        if !is_valid_ident(&name.name) {
            self.complete = false;
            return None;
        }
        let preview = name_snippet(&name.name);
        let id = match self.globals.get(&name.name).copied() {
            Some(GlobalSymbol::CReg(id)) => {
                self.references.push(Reference {
                    span: name.span,
                    target: Binding::CReg(id),
                });
                id
            }
            Some(GlobalSymbol::QReg(_)) => {
                self.emit(error(
                    diag::Q2S004,
                    format!("expected classical register, found quantum register `{preview}`"),
                    name.span,
                ));
                return None;
            }
            Some(GlobalSymbol::Gate(_)) => {
                self.emit(error(
                    diag::Q2S004,
                    format!("expected classical register, found gate `{preview}`"),
                    name.span,
                ));
                return None;
            }
            None => {
                self.emit(error(
                    diag::Q2S003,
                    format!("undeclared classical register `{preview}`"),
                    name.span,
                ));
                return None;
            }
        };
        match index {
            None => Some(ClbitRef::Register(id)),
            Some(lit) => {
                let size = self.cregs.get(id.index()).map_or(0, CRegSymbol::size);
                let idx = self.resolve_bit_index(&preview, size, lit)?;
                Some(ClbitRef::Bit(Clbit {
                    reg: id,
                    index: idx,
                }))
            }
        }
    }

    fn resolve_bit_index(
        &mut self,
        reg_preview: &str,
        size: usize,
        lit: &IntLiteral,
    ) -> Option<usize> {
        if !parser::is_canonical_uint(&lit.raw) {
            self.complete = false;
            return None;
        }
        match lit.raw.parse::<usize>() {
            Ok(idx) if idx < size => Some(idx),
            _ => {
                let preview = num_snippet(&lit.raw);
                self.emit(
                    error(
                        diag::Q2S007,
                        format!("index `{preview}` is out of bounds for register `{reg_preview}`"),
                        lit.span,
                    )
                    .with_note(format!("register `{reg_preview}` has length {size}")),
                );
                None
            }
        }
    }

    fn check_u_arity(&mut self, found: usize, span: Span) -> bool {
        if found == 3 {
            return true;
        }
        self.emit(error(
            diag::Q2S011,
            format!("gate `U` expects 3 angle parameters, found {found}"),
            span,
        ));
        false
    }

    fn check_gate_arity(
        &mut self,
        gate: GateId,
        found_params: usize,
        found_qubits: usize,
        span: Span,
    ) -> (bool, bool) {
        let Some(sym) = self.gates.get(gate.index()) else {
            self.complete = false;
            return (false, false);
        };
        let expected_params = sym.num_params();
        let expected_qubits = sym.num_qubits();
        let name = name_snippet(sym.name());
        let params_ok = if found_params == expected_params {
            true
        } else {
            let noun = if expected_params == 1 {
                "parameter"
            } else {
                "parameters"
            };
            self.emit(error(
                diag::Q2S011,
                format!(
                    "gate `{name}` expects {expected_params} angle {noun}, found {found_params}"
                ),
                span,
            ));
            false
        };
        let qubits_ok = if found_qubits == expected_qubits {
            true
        } else {
            let noun = if expected_qubits == 1 {
                "argument"
            } else {
                "arguments"
            };
            self.emit(error(
                diag::Q2S012,
                format!(
                    "gate `{name}` expects {expected_qubits} qubit {noun}, found {found_qubits}"
                ),
                span,
            ));
            false
        };
        (params_ok, qubits_ok)
    }

    fn check_broadcast_alignment(&mut self, qubits: &[(QubitRef, Span)]) -> Option<usize> {
        let mut first_reg: Option<(usize, Span, String)> = None;
        let mut aligned = true;
        for &(qref, span) in qubits {
            let QubitRef::Register(rid) = qref else {
                continue;
            };
            let Some(sym) = self.qregs.get(rid.index()) else {
                self.complete = false;
                return None;
            };
            let size = sym.size();
            let reg_name = name_snippet(sym.name());
            if let Some((expected, first_span, first_name)) = &first_reg {
                if size != *expected {
                    self.emit(
                        error(
                            diag::Q2S013,
                            format!(
                                "broadcast register `{reg_name}` has length {size}, expected {expected}"
                            ),
                            span,
                        )
                        .with_secondary_label(
                            *first_span,
                            format!("register `{first_name}` has length {expected}"),
                        ),
                    );
                    aligned = false;
                }
            } else {
                first_reg = Some((size, span, reg_name));
            }
        }
        aligned.then(|| first_reg.map_or(1, |(size, _, _)| size))
    }

    fn check_gate_qubit_overlap(
        &mut self,
        qubits: &[(GateQubitId, Span)],
        policy: DiagnosticPolicy,
        code: &str,
        message: &str,
    ) -> bool {
        let Some(severity) = policy.severity() else {
            return true;
        };
        let mut seen: HashMap<GateQubitId, Span> = HashMap::with_capacity(qubits.len());
        let mut ok = true;
        for &(qid, span) in qubits {
            if let Some(&prev) = seen.get(&qid) {
                self.emit(
                    diag::with_severity(severity, code, message, span)
                        .with_secondary_label(prev, "first used here"),
                );
                if severity == Severity::Error {
                    ok = false;
                }
            } else {
                seen.insert(qid, span);
            }
        }
        ok
    }

    fn check_top_qubit_overlap(
        &mut self,
        qubits: &[(QubitRef, Span)],
        policy: DiagnosticPolicy,
        code: &str,
        message: &str,
    ) -> bool {
        let Some(severity) = policy.severity() else {
            return true;
        };
        let mut whole_regs: HashMap<QRegId, Span> = HashMap::new();
        let mut any_bit_in_reg: HashMap<QRegId, Span> = HashMap::new();
        let mut bits: HashMap<(QRegId, usize), Span> = HashMap::new();
        let mut ok = true;
        for &(qref, span) in qubits {
            let conflict = match qref {
                QubitRef::Register(reg) => {
                    if self.qregs.get(reg.index()).is_none_or(|s| s.size() == 0) {
                        continue;
                    }
                    if let Some(&prev) = whole_regs.get(&reg) {
                        Some(prev)
                    } else if let Some(&prev) = any_bit_in_reg.get(&reg) {
                        whole_regs.insert(reg, span);
                        Some(prev)
                    } else {
                        whole_regs.insert(reg, span);
                        None
                    }
                }
                QubitRef::Bit(qubit) => {
                    if let Some(&prev) = whole_regs.get(&qubit.reg) {
                        Some(prev)
                    } else if let Some(&prev) = bits.get(&(qubit.reg, qubit.index)) {
                        Some(prev)
                    } else {
                        bits.insert((qubit.reg, qubit.index), span);
                        any_bit_in_reg.entry(qubit.reg).or_insert(span);
                        None
                    }
                }
            };
            if let Some(prev) = conflict {
                self.emit(
                    diag::with_severity(severity, code, message, span)
                        .with_secondary_label(prev, "first used here"),
                );
                if severity == Severity::Error {
                    ok = false;
                }
            }
        }
        ok
    }

    fn resolve_const_angle(&mut self, expr: &Expr) -> Option<ConstAngle> {
        let resolved = self.resolve_const_expr(expr)?;
        let value = resolved.evaluate();
        if value.is_none() {
            let policy = self.options.non_finite_expr;
            let diag = by_policy(
                policy,
                diag::Q2S019,
                "constant angle expression does not evaluate to a finite value",
                expr.span(),
            );
            if !self.emit_policy(policy, diag) {
                return None;
            }
        }
        Some(ConstAngle {
            expr: resolved,
            value,
            span: expr.span(),
        })
    }

    fn resolve_const_expr(&mut self, expr: &Expr) -> Option<ResolvedConstExpr> {
        let result = self.resolve_const_expr_inner(expr);
        self.expressions.push(Expression {
            span: expr.span(),
            ty: if result.is_some() {
                ExprType::Angle
            } else {
                ExprType::Error
            },
        });
        result
    }

    fn resolve_const_expr_inner(&mut self, expr: &Expr) -> Option<ResolvedConstExpr> {
        match expr {
            Expr::Real(lit) => {
                if !is_valid_real_literal(&lit.raw) {
                    self.complete = false;
                    return None;
                }
                Some(ResolvedConstExpr::Real(lit.raw.clone()))
            }
            Expr::Int(lit) => {
                if !parser::is_canonical_uint(&lit.raw) {
                    self.complete = false;
                    return None;
                }
                let Some(value) = UnsignedInt::from_decimal_str(&lit.raw) else {
                    self.complete = false;
                    return None;
                };
                Some(ResolvedConstExpr::Int(value))
            }
            Expr::Pi(_) => Some(ResolvedConstExpr::Pi),
            Expr::Ident(ident) => {
                if !is_valid_ident(&ident.name) {
                    self.complete = false;
                    return None;
                }
                self.emit(error(
                    diag::Q2S017,
                    format!(
                        "identifier `{}` is not allowed in a constant expression",
                        name_snippet(&ident.name)
                    ),
                    ident.span,
                ));
                None
            }
            Expr::Unary { op, operand, .. } => Some(ResolvedConstExpr::Unary {
                op: *op,
                operand: Box::new(self.resolve_const_expr(operand)?),
            }),
            Expr::Binary { op, lhs, rhs, .. } => {
                let l = self.resolve_const_expr(lhs);
                let r = self.resolve_const_expr(rhs);
                Some(ResolvedConstExpr::Binary {
                    op: *op,
                    lhs: Box::new(l?),
                    rhs: Box::new(r?),
                })
            }
            Expr::MathCall { func, arg, .. } => Some(ResolvedConstExpr::MathCall {
                func: *func,
                arg: Box::new(self.resolve_const_expr(arg)?),
            }),
            Expr::Group { expr, .. } => self.resolve_const_expr(expr),
            Expr::Error(_) => {
                self.complete = false;
                None
            }
        }
    }

    fn resolve_gate_expr(&mut self, expr: &Expr, locals: &GateLocals<'_>) -> Option<GateExpr> {
        let result = self.resolve_gate_expr_inner(expr, locals);
        self.expressions.push(Expression {
            span: expr.span(),
            ty: if result.is_some() {
                ExprType::Angle
            } else {
                ExprType::Error
            },
        });
        result
    }

    fn resolve_gate_expr_inner(
        &mut self,
        expr: &Expr,
        locals: &GateLocals<'_>,
    ) -> Option<GateExpr> {
        match expr {
            Expr::Real(lit) => {
                if !is_valid_real_literal(&lit.raw) {
                    self.complete = false;
                    return None;
                }
                Some(GateExpr::Real(lit.raw.clone()))
            }
            Expr::Int(lit) => {
                if !parser::is_canonical_uint(&lit.raw) {
                    self.complete = false;
                    return None;
                }
                let Some(value) = UnsignedInt::from_decimal_str(&lit.raw) else {
                    self.complete = false;
                    return None;
                };
                Some(GateExpr::Int(value))
            }
            Expr::Pi(_) => Some(GateExpr::Pi),
            Expr::Ident(ident) => {
                if !is_valid_ident(&ident.name) {
                    self.complete = false;
                    return None;
                }
                match locals.get(ident.name.as_str()).map(|(sym, _)| *sym) {
                    Some(LocalSymbol::Param(id)) => {
                        self.references.push(Reference {
                            span: ident.span,
                            target: Binding::Param(
                                GateId::new(u32::try_from(self.gates.len()).ok()?),
                                id,
                            ),
                        });
                        Some(GateExpr::Param(id))
                    }
                    Some(LocalSymbol::Ambiguous) => None,
                    Some(LocalSymbol::Qubit(_)) => {
                        self.emit(error(
                            diag::Q2S004,
                            format!(
                                "expected angle parameter, found qubit parameter `{}`",
                                name_snippet(&ident.name)
                            ),
                            ident.span,
                        ));
                        None
                    }
                    None => {
                        self.emit(error(
                            diag::Q2S003,
                            format!("undeclared angle parameter `{}`", name_snippet(&ident.name)),
                            ident.span,
                        ));
                        None
                    }
                }
            }
            Expr::Unary { op, operand, .. } => Some(GateExpr::Unary {
                op: *op,
                operand: Box::new(self.resolve_gate_expr(operand, locals)?),
            }),
            Expr::Binary { op, lhs, rhs, .. } => {
                let l = self.resolve_gate_expr(lhs, locals);
                let r = self.resolve_gate_expr(rhs, locals);
                Some(GateExpr::Binary {
                    op: *op,
                    lhs: Box::new(l?),
                    rhs: Box::new(r?),
                })
            }
            Expr::MathCall { func, arg, .. } => Some(GateExpr::MathCall {
                func: *func,
                arg: Box::new(self.resolve_gate_expr(arg, locals)?),
            }),
            Expr::Group { expr, .. } => self.resolve_gate_expr(expr, locals),
            Expr::Error(_) => {
                self.complete = false;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_types_preserve_scope_and_include_spans() {
        use ExprType::{Angle, Error};
        let mut resolver = qasmkit_common::MemoryIncludeResolver::new();
        resolver.insert("g.inc", "gate g(t) a { U(-sin((t+pi)),a,0.5) a; }");
        let out = crate::analyze_with_options(
            "main",
            r#"OPENQASM 2.0; include "g.inc"; qreg q[1]; U(t+2,0,pi) q;"#,
            &resolver,
            &crate::AnalyzeOptions::default(),
        );
        assert!(out.has_errors());
        let expressions = out.partial_program().expressions();
        let typed: Vec<_> = expressions
            .iter()
            .map(|e| (out.sources().slice(e.span).unwrap(), e.ty))
            .collect();
        assert_eq!(
            typed,
            [
                ("t", Angle),
                ("pi", Angle),
                ("t+pi", Angle),
                ("(t+pi)", Angle),
                ("sin((t+pi))", Angle),
                ("-sin((t+pi))", Angle),
                ("a", Error),
                ("0.5", Angle),
                ("t", Error),
                ("2", Angle),
                ("t+2", Error),
                ("0", Angle),
                ("pi", Angle),
            ]
        );
        assert_ne!(expressions[0].span.source, expressions[8].span.source);
        let spans: Vec<_> = out
            .diagnostics()
            .iter()
            .filter_map(Diagnostic::primary_span)
            .collect();
        assert_eq!(spans, [expressions[6].span, expressions[8].span]);
    }

    #[test]
    fn verified_expression_types_include_conditional_calls() {
        let out = crate::analyze(
            "main",
            "OPENQASM 2.0; qreg q[1]; creg c[1]; if(c==0) U(pi/2,0,1) q;",
        );
        let expressions = out.verified().unwrap().expressions();
        assert_eq!(expressions.len(), 5);
        assert!(expressions.iter().all(|e| e.ty == ExprType::Angle));
    }

    #[test]
    fn invalid_gate_references_do_not_leak_into_the_next_gate() {
        let out = crate::analyze(
            "main",
            "OPENQASM 2.0; gate bad a { U(0,0,0) a; missing a; } gate ok(t) b { U(t,0,0) b; } qreg b[1]; ok(0) b;",
        );
        assert!(out.has_errors());
        let program = out.partial_program();
        let gate = program.gate_by_name("ok").unwrap().id();
        let refs = program.references();
        assert_eq!(refs.len(), 4);
        for r in refs {
            let expected = match r.target {
                Binding::Param(g, _) if g == gate => "t",
                Binding::Qubit(g, _) if g == gate => "b",
                Binding::Gate(g) if g == gate => "ok",
                Binding::QReg(_) => "b",
                _ => panic!("unexpected binding {r:?}"),
            };
            assert_eq!(out.sources().slice(r.span), Some(expected));
        }
    }

    #[test]
    fn raw_literal_validators_match_spec() {
        for ok in ["a", "id", "q0", "my_Gate_2", "x"] {
            assert!(is_valid_ident(ok), "expected valid ident: {ok}");
        }
        for bad in [
            "", "A", "_a", "0a", "exp", "pi", "sin", "U", "CX", "gate", "q-1", "量",
        ] {
            assert!(!is_valid_ident(bad), "expected invalid ident: {bad}");
        }

        for ok in [
            "0.", ".0", "0.25", "00.25", "1e-5", "2E+3", "1.e3", ".5e2", "1e9999",
        ] {
            assert!(is_valid_real_literal(ok), "expected valid real: {ok}");
        }
        for bad in [
            "", ".", "0", "42", ".e1", "1e", "1e+", "+1.0", "-1.0", "1_0.0", "NaN", "inf",
        ] {
            assert!(!is_valid_real_literal(bad), "expected invalid real: {bad}");
        }
    }
}
