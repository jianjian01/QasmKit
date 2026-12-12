//! `include` directive expansion with canonical identity tracking and budgets.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use qasmkit_common::{
    Diagnostic, IncludeError, IncludeResolver, RenderOptions, Severity, SourceId, SourceMap, Span,
    render_diagnostics, render_diagnostics_with,
};

use crate::ast::{Expr, GateOp, IncludeParseOutput, Program, QOp, Stmt, VersionHeader};
use crate::diagnostic::{self as diag, error, error_labeled};
use crate::lexer;
use crate::options::{ExpandOptions, ParseOptions};
use crate::parser;
use crate::token::Comment;

/// Directed inclusion recorded when expanding a `Stmt::Include`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncludeEdge {
    /// Source file containing the `include` directive.
    pub from: SourceId,
    /// Resolved target source file registered in the [`SourceMap`].
    pub to: SourceId,
    /// Raw string literal text written in the `include` statement (unquoted).
    pub raw_path: String,
    /// Stable canonical file identity returned by [`IncludeResolver`].
    pub canonical_id: String,
    /// Span of the full `include` statement in the requesting source.
    pub span: Span,
}

/// Output of expanding `include` directives rooted at a parsed [`Program`].
///
/// `comments` and `diagnostics` hold only entries newly produced from included
/// files (not copies of the root file's [`crate::ParseOutput`]). Callers that
/// invoke [`crate::expand()`] directly must inspect [`ExpandOutput::has_errors`]
/// and merge the root comments and diagnostics themselves; one-shot analysis
/// helpers perform both steps automatically.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandOutput {
    /// Leading `OPENQASM` version header preserved from the root program.
    pub version: Option<VersionHeader>,
    /// Flattened top-level statements after inline expansion of `include` directives.
    pub statements: Vec<Stmt>,
    /// Comments collected from the first expansion of each included file.
    pub comments: Vec<Comment>,
    /// Directed `include` edges recorded in encounter order (including deduplicated directives).
    pub include_edges: Vec<IncludeEdge>,
    /// Expansion, lexing, and parsing diagnostics emitted by included files.
    pub diagnostics: Vec<Diagnostic>,
}

impl ExpandOutput {
    /// Returns `true` if any diagnostic emitted during expansion has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Renders all expansion diagnostics against `sources` using [`RenderOptions::plain`].
    pub fn render_diagnostics(&self, sources: &SourceMap) -> String {
        render_diagnostics(&self.diagnostics, sources)
    }

    /// Renders all expansion diagnostics against `sources` with `options`.
    pub fn render_diagnostics_with(&self, sources: &SourceMap, options: &RenderOptions) -> String {
        render_diagnostics_with(&self.diagnostics, sources, options)
    }
}

struct CachedFile {
    source_id: SourceId,
    display_name: String,
    parsed: IncludeParseOutput,
    stmt_weights: Vec<usize>,
}

enum FrameStmts<'a> {
    Root(&'a [Stmt]),
    Child(Rc<CachedFile>),
}

impl FrameStmts<'_> {
    fn as_slice(&self) -> &[Stmt] {
        match self {
            Self::Root(stmts) => stmts,
            Self::Child(cached) => &cached.parsed.statements,
        }
    }
}

struct Frame<'a> {
    id: String,
    source_id: SourceId,
    display_name: String,
    include_span: Option<Span>,
    raw_path: Option<String>,
    stmts: FrameStmts<'a>,
    next: usize,
}

/// Expands `include` directives starting from `program` (identified by `root_id`).
///
/// Uses an explicit frame stack so expansion cannot overflow the Rust call stack
/// even when `expand_options.max_depth` is configured aggressively.
pub(crate) fn expand(
    root_id: &str,
    program: &Program,
    sources: &mut SourceMap,
    resolver: &dyn IncludeResolver,
    parse_options: &ParseOptions,
    expand_options: &ExpandOptions,
) -> ExpandOutput {
    let root_source = program.span.source;
    let root_display = if root_source.is_synthetic() {
        root_id.to_owned()
    } else {
        sources
            .get(root_source)
            .map(|file| file.name().to_owned())
            .unwrap_or_else(|| root_id.to_owned())
    };

    let mut output = ExpandOutput {
        version: program.version.clone(),
        statements: Vec::new(),
        comments: Vec::new(),
        include_edges: Vec::new(),
        diagnostics: Vec::new(),
    };

    let mut stack = vec![Frame {
        id: root_id.to_owned(),
        source_id: root_source,
        display_name: root_display,
        include_span: None,
        raw_path: None,
        stmts: FrameStmts::Root(&program.statements),
        next: 0,
    }];
    // Every active non-empty frame id on `stack` is distinct because cycles are skipped
    // before push. Leave an empty root id unindexed so unnamed buffers cannot collide with
    // a custom resolver that returns an empty canonical id.
    let mut active_indices: HashMap<String, usize> = HashMap::new();
    if !root_id.is_empty() {
        active_indices.insert(root_id.to_owned(), 0);
    }

    let mut id_cache: HashMap<String, Rc<CachedFile>> = HashMap::new();
    let mut expanded_ids: HashSet<String> = HashSet::new();
    let mut comments_merged: HashSet<SourceId> = HashSet::new();
    let mut diagnostics_merged: HashSet<SourceId> = HashSet::new();
    let mut included_files: usize = 0;
    let mut expanded_weight: usize = 0;

    while let Some(top) = stack.last_mut() {
        let len = top.stmts.as_slice().len();
        if top.next >= len {
            if let Some(popped) = stack.pop() {
                active_indices.remove(&popped.id);
            }
            continue;
        }
        let idx = top.next;
        top.next += 1;

        let holder = match &top.stmts {
            FrameStmts::Root(_) => None,
            FrameStmts::Child(cached) => Some(Rc::clone(cached)),
        };
        let stmt: &Stmt = match (&holder, &top.stmts) {
            (Some(cached), _) => &cached.parsed.statements[idx],
            (None, FrameStmts::Root(stmts)) => &stmts[idx],
            (None, FrameStmts::Child(_)) => continue,
        };

        let Stmt::Include {
            path,
            path_span,
            span,
        } = stmt
        else {
            if let Some(cached) = &holder {
                let weight = cached.stmt_weights.get(idx).copied().unwrap_or(1);
                match expanded_weight.checked_add(weight) {
                    Some(next) if next <= expand_options.max_expanded_statements => {
                        expanded_weight = next;
                    }
                    _ => {
                        let mut d = error(
                            diag::Q2I004,
                            "expanded include statement weight exceeds limit",
                            stmt.span(),
                        )
                        .with_note(format!(
                            "the limit is {} weight units across included files (statements, gate operations, operands, and expression nodes)",
                            expand_options.max_expanded_statements
                        ));
                        append_include_notes(&mut d, &stack, sources);
                        output.diagnostics.push(d);
                        break;
                    }
                }
            }
            output.statements.push(stmt.clone());
            continue;
        };

        // Enforce nesting depth before invoking the resolver.
        if stack.len() > expand_options.max_depth {
            let mut d = error(
                diag::Q2I003,
                "include nesting depth exceeds limit",
                *path_span,
            )
            .with_note(format!(
                "maximum include depth is {}",
                expand_options.max_depth
            ));
            append_include_notes(&mut d, &stack, sources);
            output.diagnostics.push(d);
            continue;
        }

        // Fast-fail the file-count budget before invoking the resolver whenever deduplication
        // cannot bypass it (disabled, or limit is 0 so no file can already be expanded).
        if expand_options.max_included_files == 0
            || (!expand_options.deduplicate_includes
                && included_files >= expand_options.max_included_files)
        {
            push_file_limit_error(
                &mut output.diagnostics,
                *path_span,
                expand_options.max_included_files,
                &stack,
                sources,
            );
            break;
        }

        // Reject empty or NUL-containing paths before invoking any custom resolver.
        if let Some(err) = validate_include_path(path) {
            let mut d = error(diag::Q2I001, format_include_error(path, &err), *path_span);
            append_include_notes(&mut d, &stack, sources);
            output.diagnostics.push(d);
            continue;
        }

        let Some(caller) = stack.last() else {
            break;
        };
        let caller_id = caller.id.clone();
        let caller_source = caller.source_id;
        let caller_display = caller.display_name.clone();

        let resolved = match resolver.resolve(path, Some(caller_id.as_str())) {
            Ok(resolved) => resolved,
            Err(err) => {
                let mut d = error(diag::Q2I001, format_include_error(path, &err), *path_span);
                append_include_notes(&mut d, &stack, sources);
                output.diagnostics.push(d);
                continue;
            }
        };

        // Detect cycles exclusively via the canonical `resolved.id` in O(1).
        if let Some(&cycle_start) = active_indices.get(&resolved.id) {
            let path_preview = snippet(path);
            let mut d = error_labeled(
                diag::Q2I002,
                format!("cyclic include of `{path_preview}`"),
                *path_span,
                "creates include cycle",
            );
            for frame in &stack[cycle_start..] {
                if let (Some(inc_span), Some(raw)) = (frame.include_span, frame.raw_path.as_deref())
                {
                    d = d.with_secondary_label(
                        inc_span,
                        format!(
                            "`{}` included here as `{}`",
                            snippet(&frame.display_name),
                            snippet(raw)
                        ),
                    );
                }
            }
            if cycle_start == 0 {
                d = d.with_note(format!(
                    "cycle returns to root file `{}` (id `{}`)",
                    snippet(&stack[0].display_name),
                    snippet(&stack[0].id)
                ));
            }
            append_include_notes(&mut d, &stack, sources);
            output.diagnostics.push(d);
            continue;
        }

        // Skip previously expanded logical files before charging the include budget,
        // while preserving the resolved edge for dependency graphs and IDE navigation.
        if expand_options.deduplicate_includes && expanded_ids.contains(&resolved.id) {
            if let Some(existing) = id_cache.get(&resolved.id) {
                output.include_edges.push(IncludeEdge {
                    from: caller_source,
                    to: existing.source_id,
                    raw_path: path.clone(),
                    canonical_id: resolved.id,
                    span: *span,
                });
            }
            continue;
        }

        // Enforce cumulative expanded file count for non-deduplicated includes.
        if included_files >= expand_options.max_included_files {
            push_file_limit_error(
                &mut output.diagnostics,
                *path_span,
                expand_options.max_included_files,
                &stack,
                sources,
            );
            break;
        }

        // Reuse or parse-and-cache the canonical source before counting the expansion.
        let cached = if let Some(existing) = id_cache.get(&resolved.id) {
            Rc::clone(existing)
        } else {
            let child_id = match sources.add_file(resolved.display_name.clone(), resolved.content) {
                Ok(id) => id,
                Err(err) => {
                    let mut d = lexer::source_too_large_error(&err, *path_span);
                    append_include_notes(&mut d, &stack, sources);
                    output.diagnostics.push(d);
                    continue;
                }
            };
            let Some(file) = sources.get(child_id) else {
                continue;
            };
            let parsed = parser::parse_include(child_id, file.text(), parse_options);
            let stmt_weights = parsed.statements.iter().map(stmt_weight).collect();
            let entry = Rc::new(CachedFile {
                source_id: child_id,
                display_name: resolved.display_name,
                parsed,
                stmt_weights,
            });
            id_cache.insert(resolved.id.clone(), Rc::clone(&entry));
            entry
        };
        included_files += 1;
        expanded_ids.insert(resolved.id.clone());

        // Record edge, and merge each canonical source's comments and lex/parse diagnostics once.
        output.include_edges.push(IncludeEdge {
            from: caller_source,
            to: cached.source_id,
            raw_path: path.clone(),
            canonical_id: resolved.id.clone(),
            span: *span,
        });
        if comments_merged.insert(cached.source_id) {
            output
                .comments
                .extend(cached.parsed.comments.iter().cloned());
        }
        if diagnostics_merged.insert(cached.source_id) && !cached.parsed.diagnostics.is_empty() {
            let mut chain_notes = Vec::with_capacity(stack.len());
            chain_notes.push(format_include_note(&caller_display, *span, sources));
            collect_include_notes(&mut chain_notes, &stack, sources);
            for child_diag in &cached.parsed.diagnostics {
                let mut cloned = child_diag.clone();
                cloned.notes.extend(chain_notes.iter().cloned());
                output.diagnostics.push(cloned);
            }
        }

        // Push the included frame for depth-first traversal.
        let child_index = stack.len();
        active_indices.insert(resolved.id.clone(), child_index);
        stack.push(Frame {
            id: resolved.id,
            source_id: cached.source_id,
            display_name: cached.display_name.clone(),
            include_span: Some(*span),
            raw_path: Some(path.clone()),
            stmts: FrameStmts::Child(cached),
            next: 0,
        });
    }

    output
}

fn stmt_weight(stmt: &Stmt) -> usize {
    let mut expr_stack = Vec::new();
    match stmt {
        Stmt::Gate(decl) => {
            let mut total = 1usize
                .saturating_add(decl.params.len())
                .saturating_add(decl.qubits.len());
            for op in &decl.body {
                total = total.saturating_add(gate_op_weight(op, &mut expr_stack));
            }
            total
        }
        Stmt::Opaque(decl) => 1usize
            .saturating_add(decl.params.len())
            .saturating_add(decl.qubits.len()),
        Stmt::QOp(op) => qop_weight(op, &mut expr_stack),
        Stmt::If { op, .. } => 1usize.saturating_add(qop_weight(op, &mut expr_stack)),
        Stmt::Barrier { qubits, .. } => 1usize.saturating_add(qubits.len()),
        Stmt::Include { .. }
        | Stmt::QReg { .. }
        | Stmt::CReg { .. }
        | Stmt::Empty(_)
        | Stmt::Error(_) => 1,
    }
}

fn qop_weight<'a>(op: &'a QOp, stack: &mut Vec<&'a Expr>) -> usize {
    match op {
        QOp::UGate(u) => 1usize.saturating_add(exprs_weight(&u.params, stack)),
        QOp::GateCall(call) => 1usize
            .saturating_add(exprs_weight(&call.params, stack))
            .saturating_add(call.qubits.len()),
        QOp::CxGate(_) | QOp::Measure { .. } | QOp::Reset { .. } | QOp::Error(_) => 1,
    }
}

fn gate_op_weight<'a>(op: &'a GateOp, stack: &mut Vec<&'a Expr>) -> usize {
    match op {
        GateOp::UGate(u) => 1usize.saturating_add(exprs_weight(&u.params, stack)),
        GateOp::GateCall(call) => 1usize
            .saturating_add(exprs_weight(&call.params, stack))
            .saturating_add(call.qubits.len()),
        GateOp::Barrier { qubits, .. } => 1usize.saturating_add(qubits.len()),
        GateOp::CxGate(_) | GateOp::Error(_) => 1,
    }
}

fn exprs_weight<'a>(exprs: &'a [Expr], stack: &mut Vec<&'a Expr>) -> usize {
    stack.clear();
    stack.extend(exprs.iter());
    let mut total = 0usize;
    while let Some(expr) = stack.pop() {
        total = total.saturating_add(1);
        match expr {
            Expr::Unary { operand, .. } => stack.push(operand),
            Expr::Binary { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expr::MathCall { arg, .. } => stack.push(arg),
            Expr::Group { expr: inner, .. } => stack.push(inner),
            Expr::Real(_) | Expr::Int(_) | Expr::Pi(_) | Expr::Ident(_) | Expr::Error(_) => {}
        }
    }
    total
}

fn snippet(raw: &str) -> String {
    lexer::format_diagnostic_snippet(raw, true)
}

fn push_file_limit_error(
    diagnostics: &mut Vec<Diagnostic>,
    path_span: Span,
    limit: usize,
    stack: &[Frame<'_>],
    sources: &SourceMap,
) {
    let mut d = error(diag::Q2I004, "included file count exceeds limit", path_span)
        .with_note(format!("the limit is {limit} included files"));
    append_include_notes(&mut d, stack, sources);
    diagnostics.push(d);
}

fn format_include_error(raw_path: &str, err: &IncludeError) -> String {
    let path = snippet(raw_path);
    match err {
        IncludeError::NotFound { .. } => format!("cannot include `{path}`: file not found"),
        IncludeError::PermissionDenied { detail, .. } => {
            format!(
                "cannot include `{path}`: permission denied: {}",
                snippet(detail)
            )
        }
        IncludeError::InvalidPath { detail, .. } => {
            format!("cannot include `{path}`: invalid path: {}", snippet(detail))
        }
        IncludeError::Other { detail, .. } => {
            format!("cannot include `{path}`: {}", snippet(detail))
        }
        other => format!("cannot include `{path}`: {}", snippet(&other.to_string())),
    }
}

fn validate_include_path(path: &str) -> Option<IncludeError> {
    if path.is_empty() {
        return Some(IncludeError::InvalidPath {
            path: path.to_owned(),
            detail: "path must not be empty".to_owned(),
        });
    }
    if path.contains('\0') {
        return Some(IncludeError::InvalidPath {
            path: path.to_owned(),
            detail: "path must not contain a NUL byte".to_owned(),
        });
    }
    None
}

fn format_include_note(caller_display: &str, include_span: Span, sources: &SourceMap) -> String {
    let display = snippet(caller_display);
    if let Some(lc) = sources.line_col(include_span) {
        format!("included from {display}:{}:{}", lc.line, lc.column)
    } else {
        format!("included from {display}")
    }
}

fn collect_include_notes(notes: &mut Vec<String>, stack: &[Frame<'_>], sources: &SourceMap) {
    for i in (1..stack.len()).rev() {
        if let Some(inc_span) = stack[i].include_span {
            notes.push(format_include_note(
                &stack[i - 1].display_name,
                inc_span,
                sources,
            ));
        }
    }
}

fn append_include_notes(diag: &mut Diagnostic, stack: &[Frame<'_>], sources: &SourceMap) {
    collect_include_notes(&mut diag.notes, stack, sources);
}
