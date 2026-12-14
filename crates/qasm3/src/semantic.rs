//! Source-ordered binding and validation of the circuit subset.
//!
//! Read-only verification is tied to the exact expansion checked here. The
//! analysis never accepts a caller-authored expansion or trusts its provenance.
use crate::{
    AnalyzeOptions,
    ast::*,
    expand::{ExpansionOutput, Item, expand_with_id},
    stdlib::{self, StandardGate},
};
use qasmkit_common::{Diagnostic, IncludeResolver, NoopIncludeResolver, Span, UnsignedInt};
use std::collections::{BTreeSet, HashMap, HashSet};

mod control;
mod expr;
mod places;
mod statements;
mod storage;
mod subroutines;
mod timing;
pub use expr::{ScalarType, Shape, Value};
pub use places::{BroadcastPlan, Place, View};
pub use subroutines::{ResolvedArrayDims, RoutineParam, RoutineSignature};
pub use timing::{
    CalibrationKind, DurationUnit, DurationValue, OpaqueCalibration, OpaqueDirective,
    StretchConstraint,
};

/// Index into a single analysis result's declaration table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId(pub usize);

/// The declaration selected by binding.
#[derive(Debug, Clone)]
pub struct Symbol {
    /// Original spelling.
    pub name: String,
    /// Declaration or trusted include site.
    pub span: Span,
    /// Source occurrence.
    pub instance: usize,
    /// Bound meaning.
    pub kind: Binding,
}
/// A definition in scope. Trusted identities originate only at builtin insertion.
#[derive(Debug, Clone)]
pub enum Binding {
    /// Language primitive or user gate.
    Gate {
        /// Number of classical arguments.
        parameters: usize,
        /// Number of targets before modifiers.
        qubits: usize,
    },
    /// Gate from the embedded library.
    Standard(StandardGate),
    /// Virtual allocation, gate formal or alias.
    Quantum(View),
    /// Classical bit storage.
    Classical(View),
    /// Classical expression binding.
    Value(Value),
    /// User-defined subroutine (`def`).
    Subroutine(RoutineSignature),
    /// External classical function (`extern`).
    Extern(RoutineSignature),
}
/// One use of a name, disambiguated across repeated includes.
#[derive(Debug, Clone, Copy)]
pub struct Reference {
    /// Source occurrence.
    pub instance: usize,
    /// Site of use.
    pub span: Span,
    /// Resolved declaration.
    pub symbol: SymbolId,
}
/// Meaning of a modifier after checking its argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BoundModifier {
    /// Consume this range of leading operands.
    Control {
        /// True for negctrl.
        negative: bool,
        /// First control position.
        offset: usize,
        /// Number of controls.
        count: usize,
    },
    /// Invert the enclosed operation.
    Inverse,
    /// Exponent expression, possibly dynamic.
    Power(ExprId),
}
/// Checked gate application, including calls in gate and branch bodies.
#[derive(Debug, Clone)]
pub struct Call {
    /// Source occurrence.
    pub instance: usize,
    /// Original syntax including parameter expressions.
    pub stmt: StmtId,
    /// Bound gate.
    pub gate: SymbolId,
    /// Outermost modifier first.
    pub modifiers: Vec<BoundModifier>,
    /// Operand mapping.
    pub plan: BroadcastPlan,
}
/// A check deferred until the index or stride is known.
#[derive(Debug, Clone, Copy)]
pub struct RuntimeCheck {
    /// Include occurrence.
    pub instance: usize,
    /// Use site.
    pub span: Span,
    /// Predicate required at runtime.
    pub kind: RuntimeCheckKind,
}
/// Obligations for backends that implement dynamic indexing.
#[derive(Debug, Clone, Copy)]
pub enum RuntimeCheckKind {
    /// Normalize negative indices and check against this dimension.
    Bounds(ExprId, usize),
    /// A runtime stride must not be zero.
    NonzeroStep(ExprId),
    /// Selected qubits must be distinct within each lane of this operation.
    Distinct,
    /// Mixed SI and `dt` durations require a backend device cycle period.
    DeviceCycle,
    /// Stretch or `durationof` expressions require backend timing/schedule solving.
    TimingSchedule,
}
/// Static meaning of an expression at one expansion occurrence.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExpressionType {
    /// Classical type and shape, without a compile-time payload.
    Classical(Value),
    /// Quantum operand, including dynamic selections.
    Quantum {
        /// Number of qubits.
        width: usize,
        /// Distinguishes a scalar from a one-element register.
        scalar: bool,
    },
}

/// Partial tables useful to tooling even on invalid input.
#[derive(Debug, Default)]
pub struct ResolvedProgram {
    /// Checks required before executing dynamic operations.
    pub runtime_checks: Vec<RuntimeCheck>,
    /// Host-provided values, in source order.
    pub inputs: Vec<SymbolId>,
    /// Explicit output declarations, in source order.
    pub outputs: Vec<SymbolId>,
    /// Mutable global classical storage in declaration order.
    pub globals: Vec<SymbolId>,
    views: HashMap<(usize, ExprId), View>,
    values: HashMap<(usize, ExprId), Value>,
    // Expressions checked outside eval must not enter its constant-folding cache.
    contextual_types: HashMap<(usize, ExprId), ExpressionType>,
    wide_bitstrings: HashMap<(usize, ExprId), UnsignedInt>,
    /// Definitions in registration order.
    pub symbols: Vec<Symbol>,
    /// Successfully bound uses.
    pub references: Vec<Reference>,
    /// Checked operand mappings.
    pub calls: Vec<Call>,
    /// Sparse hardware addresses without renumbering.
    pub physical_qubits: BTreeSet<u64>,
    /// User subroutines (`def`) in declaration order.
    pub subroutines: Vec<SymbolId>,
    /// External classical declarations (`extern`) in declaration order.
    pub externs: Vec<SymbolId>,
    /// Subroutines that directly call themselves.
    pub recursive_subroutines: Vec<SymbolId>,
    /// Uninterpreted calibration blocks and grammar directives.
    pub calibrations: Vec<OpaqueCalibration>,
    /// Retained pragmas and annotations.
    pub directives: Vec<OpaqueDirective>,
    /// Scheduling constraints attached to initialized `stretch` declarations.
    pub stretch_constraints: Vec<StretchConstraint>,
    /// True if any timing type, literal, `delay`, `box`, or `durationof` was used.
    pub timing_used: bool,
}
impl ResolvedProgram {
    /// Look up a file-local expression in a particular include occurrence.
    /// Returns None for unknown IDs and expressions without a resolved type,
    /// including those skipped during error recovery or budget exhaustion.
    pub fn expression_type(&self, instance: usize, id: ExprId) -> Option<ExpressionType> {
        let key = (instance, id);
        self.values
            .get(&key)
            .map(|value| ExpressionType::Classical(value.runtime_only()))
            .or_else(|| self.contextual_types.get(&key).copied())
    }
}

/// A successful, immutable snapshot. This verifies language rules only,
/// without asserting that an execution backend can implement the program.
#[derive(Debug)]
pub struct VerifiedProgram {
    expansion: ExpansionOutput,
    resolved: ResolvedProgram,
}
impl VerifiedProgram {
    /// Storage selection at a particular expansion occurrence.
    pub fn view(&self, instance: usize, id: ExprId) -> Option<&View> {
        self.resolved.views.get(&(instance, id))
    }
    /// Inferred value and compile-time payload, when evaluated.
    pub fn value(&self, instance: usize, id: ExprId) -> Option<Value> {
        self.resolved.values.get(&(instance, id)).copied()
    }
    /// Arbitrary-width constant value for a bitstring literal wider than 128 bits.
    pub fn wide_bitstring(&self, instance: usize, id: ExprId) -> Option<&UnsignedInt> {
        self.resolved.wide_bitstrings.get(&(instance, id))
    }
    /// Program outputs under the explicit or implicit output convention.
    pub fn outputs(&self) -> &[SymbolId] {
        if self.resolved.outputs.is_empty() {
            &self.resolved.globals
        } else {
            &self.resolved.outputs
        }
    }
    /// Checked source files and expansion sites.
    pub fn expansion(&self) -> &ExpansionOutput {
        &self.expansion
    }
    /// Checked bindings.
    pub fn resolved(&self) -> &ResolvedProgram {
        &self.resolved
    }
}
/// Result of analyzing a root and its transitive includes.
#[derive(Debug)]
pub struct FullAnalyzeOutput {
    /// Ordered diagnostics, possibly capped.
    pub diagnostics: Vec<Diagnostic>,
    /// Whether the diagnostic limit suppressed messages or input was truncated.
    pub truncated: bool,
    snapshot: VerifiedProgram,
    failed: bool,
}
impl FullAnalyzeOutput {
    /// True even when the diagnostic limit was zero.
    pub fn failed(&self) -> bool {
        self.failed
    }
    /// File cache and include occurrences, even on failure.
    pub fn expansion(&self) -> &ExpansionOutput {
        self.snapshot.expansion()
    }
    /// Partial semantic tables, even on failure.
    pub fn resolved(&self) -> &ResolvedProgram {
        self.snapshot.resolved()
    }
    /// Returns a certificate only for complete, error-free analysis.
    pub fn verified(&self) -> Option<&VerifiedProgram> {
        (!self.failed).then_some(&self.snapshot)
    }
}
/// Analyze with the embedded standard library and no host files.
pub fn analyze(name: &str, source: &str) -> FullAnalyzeOutput {
    analyze_with_options(
        name,
        source,
        &NoopIncludeResolver,
        &AnalyzeOptions::default(),
    )
}
/// Analyze with the display name as the root's stable ID.
pub fn analyze_with_options(
    name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> FullAnalyzeOutput {
    analyze_with_id(name, name, source, resolver, options)
}
/// Analyze with a separate root identity for include resolution.
pub fn analyze_with_id(
    id: &str,
    name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> FullAnalyzeOutput {
    let expansion = expand_with_id(id, name, source, resolver, options);
    let mut diagnostics = expansion.diagnostics.clone();
    let mut failed = expansion.failed;
    let mut truncated = expansion.truncated;
    let mut resolved = ResolvedProgram::default();
    if let Some(root) = expansion.files.first() {
        let mut c = Checker {
            expansion: &expansion,
            program: &root.program,
            instance: 0,
            options,
            diagnostics: &mut diagnostics,
            failed: &mut failed,
            truncated: &mut truncated,
            resolved: &mut resolved,
            scopes: vec![HashMap::new()],
            gate: None,
            routine: None,
            in_durationof: false,
            depth: 0,
            loop_depth: 0,
            immutable: HashSet::new(),
            readonly_arrays: HashSet::new(),
            remaining: options.max_work,
            halted: false,
        };
        for (name, parameters, qubits) in [("U", 3, 1), ("gphase", 1, 0)] {
            c.define(
                &Name {
                    text: name.into(),
                    span: Span::DUMMY,
                },
                Binding::Gate { parameters, qubits },
            );
        }
        for item in &expansion.items {
            if c.halted {
                break;
            }
            match *item {
                Item::Statement { instance, stmt } => {
                    c.instance = instance;
                    c.program = &expansion.files[expansion.instances[instance].file].program;
                    c.statement(stmt);
                }
                Item::StandardLibrary { instance, span } => {
                    c.instance = instance;
                    for gate in stdlib::gates(root.program.version) {
                        if !c.spend(span, 1) {
                            break;
                        }
                        c.define(
                            &Name {
                                text: gate.name.into(),
                                span,
                            },
                            Binding::Standard(*gate),
                        );
                    }
                }
            }
        }
    }
    FullAnalyzeOutput {
        diagnostics,
        truncated,
        failed: failed || truncated,
        snapshot: VerifiedProgram {
            expansion,
            resolved,
        },
    }
}

struct Checker<'a> {
    expansion: &'a ExpansionOutput,
    program: &'a Program,
    instance: usize,
    options: &'a AnalyzeOptions,
    diagnostics: &'a mut Vec<Diagnostic>,
    failed: &'a mut bool,
    truncated: &'a mut bool,
    resolved: &'a mut ResolvedProgram,
    scopes: Vec<HashMap<String, SymbolId>>,
    gate: Option<SymbolId>,
    routine: Option<subroutines::RoutineContext>,
    in_durationof: bool,
    depth: usize,
    loop_depth: usize,
    immutable: HashSet<SymbolId>,
    readonly_arrays: HashSet<SymbolId>,
    remaining: usize,
    halted: bool,
}
impl Checker<'_> {
    fn report(&mut self, diag: Diagnostic) {
        *self.failed = true;
        if self.diagnostics.len() < self.options.parse.max_diagnostics
            && self.diagnostics.try_reserve(1).is_ok()
        {
            self.diagnostics
                .push(self.expansion.with_chain(diag, self.instance));
        } else {
            *self.truncated = true
        }
    }
    fn issue(&mut self, span: Span, code: &str, message: &str) {
        self.report(
            Diagnostic::error(message)
                .with_code(code)
                .with_primary_label(span, "here"),
        );
    }
    fn error(&mut self, span: Span, message: &str) {
        self.issue(span, "Q3T001", message)
    }
    fn spend(&mut self, span: Span, amount: usize) -> bool {
        if self.halted {
            return false;
        }
        if let Some(left) = self.remaining.checked_sub(amount) {
            self.remaining = left;
            true
        } else {
            self.issue(span, "Q3R001", "semantic work budget exhausted");
            self.halted = true;
            false
        }
    }
    fn allocate(
        &mut self,
        span: Span,
        result: Result<(), std::collections::TryReserveError>,
    ) -> bool {
        if result.is_ok() {
            return true;
        }
        self.issue(span, "Q3R001", "semantic storage allocation failed");
        self.halted = true;
        false
    }
    fn define(&mut self, name: &Name, kind: Binding) -> Option<SymbolId> {
        if matches!(
            name.text.as_str(),
            "pi" | "π" | "tau" | "τ" | "euler" | "ℇ" | "U" | "gphase"
        ) && !name.span.is_dummy()
        {
            self.issue(name.span, "Q3S001", "reserved built-in name");
            return None;
        }
        if self.halted {
            return None;
        }
        let scope = self.scopes.last_mut()?;
        if let Some(&id) = scope.get(&name.text) {
            if self.diagnostics.len() >= self.options.parse.max_diagnostics {
                *self.failed = true;
                *self.truncated = true;
                return None;
            }
            let old = &self.resolved.symbols[id.0];
            let diag = Diagnostic::error("duplicate declaration")
                .with_code("Q3S001")
                .with_primary_label(name.span, "redeclared here")
                .with_secondary_label(old.span, "first declared here");
            let diag = if old.instance != self.instance {
                self.expansion.with_chain(diag, old.instance)
            } else {
                diag
            };
            self.report(diag);
            return None;
        }
        if scope.try_reserve(1).is_err() || self.resolved.symbols.try_reserve(1).is_err() {
            self.issue(name.span, "Q3R001", "symbol allocation failed");
            self.halted = true;
            return None;
        }
        let id = SymbolId(self.resolved.symbols.len());
        scope.insert(name.text.clone(), id);
        self.resolved.symbols.push(Symbol {
            name: name.text.clone(),
            span: name.span,
            instance: self.instance,
            kind,
        });
        Some(id)
    }
    fn lookup(&mut self, name: &str, span: Span) -> Option<(SymbolId, Binding)> {
        let Some((level, id)) = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, s)| s.get(name).map(|id| (i, *id)))
        else {
            self.issue(span, "Q3S002", "undefined name");
            return None;
        };
        let reservation = self.resolved.references.try_reserve(1);
        if !self.allocate(span, reservation) {
            return None;
        }
        let kind = &self.resolved.symbols[id.0].kind;
        if self.gate.is_some()
            && level == 0
            && !matches!(kind, Binding::Gate { .. } | Binding::Standard(_))
            && !matches!(kind, Binding::Value(v) if v.is_const())
        {
            self.issue(span, "Q3S003", "gate cannot capture global storage");
            return None;
        }
        if self.routine.is_some()
            && level == 0
            && !matches!(
                kind,
                Binding::Gate { .. }
                    | Binding::Standard(_)
                    | Binding::Subroutine(_)
                    | Binding::Extern(_)
            )
            && !matches!(kind, Binding::Value(v) if v.is_const())
        {
            self.issue(span, "Q3S003", "subroutine cannot capture global storage");
            return None;
        }
        self.resolved.references.push(Reference {
            instance: self.instance,
            span,
            symbol: id,
        });
        Some((id, kind.clone()))
    }
    fn lookup_value(&mut self, name: &str, span: Span) -> Value {
        match self.lookup(name, span) {
            Some((_, Binding::Value(value))) => value,
            Some((_, Binding::Classical(view))) => Value::Bits {
                width: view.len(),
                scalar: view.is_scalar(),
            },
            Some(_) => {
                self.error(span, "expected a classical value");
                Value::Error
            }
            None => Value::Error,
        }
    }
    fn runtime_check(&mut self, span: Span, kind: RuntimeCheckKind) {
        if !self.spend(span, 1) {
            return;
        }
        let r = self.resolved.runtime_checks.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.runtime_checks.push(RuntimeCheck {
                instance: self.instance,
                span,
                kind,
            });
        }
    }
    fn dynamic_index(&mut self, id: ExprId, width: usize) {
        self.runtime_check(
            self.program.exprs[id.0].span,
            RuntimeCheckKind::Bounds(id, width),
        )
    }
    fn eval(&mut self, id: ExprId) -> Value {
        let key = (self.instance, id);
        if let Some(&value) = self.resolved.values.get(&key) {
            return value;
        }
        let value = self.eval_inner(id);
        if value != Value::Error {
            let span = self.program.exprs[id.0].span;
            let r = self.resolved.values.try_reserve(1);
            if !self.allocate(span, r) {
                return Value::Error;
            }
            self.resolved.values.insert(key, value);
            if let Expr::Ident(name) = &self.program.exprs[id.0].kind
                && let Some(symbol) = self.scopes.iter().rev().find_map(|s| s.get(name))
                && let Binding::Classical(view) = &self.resolved.symbols[symbol.0].kind
            {
                self.cache_view(id, view.clone());
            }
        }
        value
    }
    fn record_type(&mut self, id: ExprId, ty: ExpressionType) {
        let r = self.resolved.contextual_types.try_reserve(1);
        if self.allocate(self.program.exprs[id.0].span, r) {
            self.resolved
                .contextual_types
                .insert((self.instance, id), ty);
        }
    }
    fn cache_view(&mut self, id: ExprId, view: View) {
        let r = self.resolved.views.try_reserve(1);
        if self.allocate(self.program.exprs[id.0].span, r) {
            self.resolved.views.insert((self.instance, id), view);
        }
    }
    fn integer_constant(&mut self, id: ExprId) -> Option<i128> {
        match self.eval(id).promoted() {
            Value::Int(Some(n)) => Some(n),
            Value::Error => None,
            _ => {
                self.error(
                    self.program.exprs[id.0].span,
                    "expected a compile-time integer",
                );
                None
            }
        }
    }
    fn positive(&mut self, id: ExprId) -> Option<usize> {
        let n = self.integer_constant(id)?;
        if let Ok(n) = usize::try_from(n)
            && n > 0
        {
            return Some(n);
        }
        self.error(
            self.program.exprs[id.0].span,
            "expected a positive integer within supported precision",
        );
        None
    }
}
