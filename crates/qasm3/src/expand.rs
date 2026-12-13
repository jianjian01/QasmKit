//! Source-ordered expansion of global includes.

use std::{collections::HashMap, rc::Rc};

use crate::{
    AnalyzeOptions, ParseOutput, StdlibPolicy,
    ast::{Stmt, StmtId},
    parse_in_source, parse_include,
};
use qasmkit_common::{Diagnostic, IncludeError, IncludeResolver, SourceId, SourceMap, Span};

/// One occurrence of a parsed source, including the root at index zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expansion {
    /// Index into both the parse cache and source map.
    pub file: usize,
    /// Including instance and include statement, absent for the root.
    pub parent: Option<(usize, Span)>,
}

/// A global statement or trusted library insertion in binding order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A statement in the indicated occurrence's syntax tree.
    Statement {
        /// Index into [`ExpansionOutput::instances`].
        instance: usize,
        /// File-local statement index.
        stmt: StmtId,
    },
    /// A built-in library request recognized by the configured policy.
    StandardLibrary {
        /// Instance containing the include.
        instance: usize,
        /// Source range of the include.
        span: Span,
    },
}

/// Partial results are available even when expansion fails.
#[derive(Clone, Debug, Default)]
pub struct ExpansionOutput {
    /// Source text in discovery order.
    pub sources: SourceMap,
    /// One parse per distinct stable ID. May be empty if the root exceeds a budget.
    pub files: Vec<ParseOutput>,
    /// Occurrences in depth-first order, including repeated insertions.
    pub instances: Vec<Expansion>,
    /// Flattened global statements for subsequent binding.
    pub items: Vec<Item>,
    /// Parse and include diagnostics with include-site labels.
    pub diagnostics: Vec<Diagnostic>,
    /// Whether an error occurred, even if suppressed.
    pub failed: bool,
    /// Whether the parser or diagnostic output was truncated.
    pub truncated: bool,
}

impl ExpansionOutput {
    pub(crate) fn with_chain(&self, mut diagnostic: Diagnostic, mut instance: usize) -> Diagnostic {
        while let Some((parent, span)) = self.instances.get(instance).and_then(|e| e.parent) {
            diagnostic = diagnostic.with_secondary_label(span, "included here");
            instance = parent;
        }
        diagnostic
    }
}

/// Expand using the root display name as its stable resolver ID.
pub fn expand(
    name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> ExpansionOutput {
    expand_with_id(name, name, source, resolver, options)
}

/// Expand global includes at their insertion points. The resolver receives the
/// canonical ID of the including file, independently of its display name.
pub fn expand_with_id(
    id: &str,
    name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> ExpansionOutput {
    let mut state = Expander {
        out: ExpansionOutput::default(),
        resolver,
        options,
        cache: HashMap::new(),
        metadata: Vec::new(),
        stack: Vec::new(),
        resolutions: 0,
        unique: 0,
        expanded: 0,
        nodes: 0,
    };
    if let Err(error) = state.enter(id, name, source, None) {
        state.report(error, 0);
    }
    while let Some(frame) = state.stack.last_mut() {
        let instance = frame.instance;
        let file = state.out.instances[instance].file;
        let program = &state.out.files[file].program;
        let Some(&stmt) = program.roots.get(frame.next) else {
            state.metadata[file].active = None;
            state.stack.pop();
            continue;
        };
        frame.next += 1;
        if let Err(error) = state.visit(instance, stmt) {
            state.report(error, instance);
        }
    }
    state.out
}

struct Frame {
    instance: usize,
    next: usize,
}
struct Metadata {
    id: Rc<str>,
    active: Option<usize>,
}
struct Expander<'a> {
    out: ExpansionOutput,
    resolver: &'a dyn IncludeResolver,
    options: &'a AnalyzeOptions,
    cache: HashMap<Rc<str>, usize>,
    metadata: Vec<Metadata>,
    stack: Vec<Frame>,
    resolutions: usize,
    unique: usize,
    expanded: usize,
    nodes: usize,
}

fn budget(
    span: Span,
    resource: &str,
    used: usize,
    extra: usize,
    limit: usize,
) -> Result<usize, Diagnostic> {
    used.checked_add(extra)
        .filter(|&n| n <= limit)
        .ok_or_else(|| {
            Diagnostic::error(format!("{resource} budget exceeded"))
                .with_code("Q3R001")
                .with_primary_label(
                    span,
                    format!("used {used}, requested {extra}, limit {limit}"),
                )
        })
}

fn allocation(span: Span) -> Diagnostic {
    Diagnostic::error("cannot allocate expansion storage")
        .with_code("Q3R001")
        .with_primary_label(span, "allocation failed")
}

impl Expander<'_> {
    fn report(&mut self, error: Diagnostic, instance: usize) {
        self.out.failed |= error.is_error();
        if self.out.diagnostics.len() >= self.options.parse.max_diagnostics
            || self.out.diagnostics.try_reserve(1).is_err()
        {
            self.out.truncated = true;
            self.out.failed = true;
            return;
        }
        self.out
            .diagnostics
            .push(self.out.with_chain(error, instance));
    }

    fn visit(&mut self, instance: usize, stmt: StmtId) -> Result<(), Diagnostic> {
        let file = self.out.instances[instance].file;
        let node = &self.out.files[file].program.stmts[stmt.0];
        let span = node.span;
        self.out
            .items
            .try_reserve(1)
            .map_err(|_| allocation(span))?;
        let Stmt::Include(path) = &node.kind else {
            self.out.items.push(Item::Statement { instance, stmt });
            return Ok(());
        };
        let options = self.options;
        budget(
            span,
            "include depth",
            self.stack.len() - 1,
            1,
            options.max_include_depth,
        )?;
        let standard = path == "stdgates.inc";
        if !(standard && options.stdlib == StdlibPolicy::BuiltinFirst) {
            self.resolutions = budget(
                span,
                "resolver calls",
                self.resolutions,
                1,
                options.max_resolutions,
            )?;
            match self.resolver.resolve(path, Some(&self.metadata[file].id)) {
                Ok(hit) => {
                    return self.enter(
                        &hit.id,
                        &hit.display_name,
                        &hit.content,
                        Some((instance, span)),
                    );
                }
                Err(IncludeError::NotFound { .. })
                    if standard && options.stdlib == StdlibPolicy::ExternalFirst => {}
                Err(error) => {
                    return Err(Diagnostic::error(error.to_string())
                        .with_code("Q3I002")
                        .with_primary_label(span, "cannot resolve include"));
                }
            }
        }
        self.out
            .items
            .push(Item::StandardLibrary { instance, span });
        Ok(())
    }

    fn enter(
        &mut self,
        id: &str,
        name: &str,
        text: &str,
        parent: Option<(usize, Span)>,
    ) -> Result<(), Diagnostic> {
        let root = Span::new(SourceId::ROOT, 0, 0);
        let span = parent.map_or(root, |(_, span)| span);
        let opts = self.options;
        self.expanded = budget(
            span,
            "expanded bytes",
            self.expanded,
            text.len(),
            opts.max_expanded_bytes,
        )?;
        let cached = self.cache.get(id).copied();
        if let Some(file) = cached {
            if self.out.sources.files()[file].text() != text {
                return Err(
                    Diagnostic::error("include ID returned inconsistent contents")
                        .with_code("Q3I003")
                        .with_primary_label(span, "conflicting source"),
                );
            }
            if let Some(first) = self.metadata[file].active {
                let start = self.out.instances[first]
                    .parent
                    .map_or(root, |(_, site)| site);
                return Err(Diagnostic::error("include cycle")
                    .with_code("Q3I001")
                    .with_primary_label(span, "cycle closes here")
                    .with_secondary_label(start, "first entered here"));
            }
        }
        let file = if let Some(file) = cached {
            file
        } else {
            let file = self.out.files.len();
            budget(span, "files", file, 1, opts.max_files)?;
            budget(
                span,
                "file bytes",
                0,
                text.len(),
                opts.parse.max_bytes.min(u32::MAX as usize),
            )?;
            let unique = budget(
                span,
                "unique bytes",
                self.unique,
                text.len(),
                opts.max_unique_bytes,
            )?;
            self.cache.try_reserve(1).map_err(|_| allocation(span))?;
            self.metadata.try_reserve(1).map_err(|_| allocation(span))?;
            self.out
                .files
                .try_reserve(1)
                .map_err(|_| allocation(span))?;
            let source = self
                .out
                .sources
                .add_file(name, text)
                .map_err(|_| allocation(span))?;
            self.unique = unique;
            let mut parse = opts.parse.clone();
            parse.max_diagnostics = parse
                .max_diagnostics
                .saturating_sub(self.out.diagnostics.len());
            let parsed = if parent.is_some() {
                parse.default_version = self.out.files[0].program.version;
                parse.require_header = false;
                parse_include(text, source, &parse)
            } else {
                parse_in_source(text, source, &parse)
            };
            let id = Rc::<str>::from(id);
            self.cache.insert(id.clone(), file);
            self.metadata.push(Metadata { id, active: None });
            self.out.files.push(parsed);
            file
        };
        let parsed = &self.out.files[file];
        let nodes = budget(
            span,
            "expanded nodes",
            self.nodes,
            parsed.program.stmts.len(),
            opts.max_expanded_nodes,
        )?;
        let nodes = budget(
            span,
            "expanded nodes",
            nodes,
            parsed.program.exprs.len(),
            opts.max_expanded_nodes,
        )?;
        // Tokens also cover variable-length lists without separate AST nodes.
        self.nodes = budget(
            span,
            "expanded nodes",
            nodes,
            parsed.tokens.len(),
            opts.max_expanded_nodes,
        )?;
        self.out
            .instances
            .try_reserve(1)
            .map_err(|_| allocation(span))?;
        self.stack.try_reserve(1).map_err(|_| allocation(span))?;
        let instance = self.out.instances.len();
        self.out.instances.push(Expansion { file, parent });
        self.stack.push(Frame { instance, next: 0 });
        self.metadata[file].active = Some(instance);
        self.out.failed |= parsed.failed;
        self.out.truncated |= parsed.truncated;
        for index in 0..parsed.diagnostics.len() {
            if self.out.diagnostics.len() >= opts.parse.max_diagnostics {
                self.out.truncated = true;
                break;
            }
            self.report(self.out.files[file].diagnostics[index].clone(), instance);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
