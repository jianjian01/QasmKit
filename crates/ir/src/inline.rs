//! Gate inlining, modifier propagation, and standard-gate basis decomposition pass.
//!
//! All traversals (blocks, nested composite calls, modifier repetitions, and
//! expression substitution) use explicit heap stacks with upfront resource budgets
//! and fallible allocations.

use std::collections::HashMap;
use std::fmt;

use qasmkit_common::{Diagnostic, Span};

use crate::power::PowerClass;
use crate::{
    BarrierTargets, Block, BlockId, ClassicalVar, Control, GateBarrierTargets, GateBodyOp, GateDef,
    GateDefKind, GateId, GateTarget, IrError, IrProgram, Modifier, Op, Param, QubitOperand,
    StandardGate, VerifiedIr, VerifyOptions,
};

mod decompose;
mod expr;

use decompose::BasisMask;
use expr::{EvalVal, ScratchExprPool};

/// Target gate basis enforced by [`inline_gates`].
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InlineBasis {
    /// Inline all composite user gates while keeping standard and opaque calls
    /// with their ordered modifier chains intact.
    #[default]
    AllStandard,
    /// Inline composite gates and decompose all reachable standard gates and
    /// supported modifiers into bare `{U, Cx, GPhase}` (plus unmodified opaque
    /// calls when [`InlineOptions::allow_opaque`] is `true`).
    UniversalUCx,
    /// Inline composite gates and allow only the listed bare standard gates
    /// (plus unmodified opaque calls when [`InlineOptions::allow_opaque`] is `true`).
    Custom(Vec<StandardGate>),
}

/// Configuration and resource budgets for [`inline_gates`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineOptions {
    /// Target gate basis (default [`InlineBasis::AllStandard`]).
    pub basis: InlineBasis,
    /// Whether reachable opaque gate calls may remain in the output (default `true`).
    ///
    /// In strict basis modes (`UniversalUCx` and `Custom`), opaque calls with
    /// residual modifiers are rejected with [`InlineError::UnsupportedModifier`] even when `allow_opaque` is `true`.
    /// Set to `false` to reject all reachable opaque calls with [`InlineError::UnsupportedBasis`].
    pub allow_opaque: bool,
    /// Maximum total emitted ops across all blocks after inlining (default `1_000_000`).
    /// Retained gate bodies count only toward [`VerifyOptions::max_ops`].
    pub max_inlined_ops: usize,
    /// Maximum composite gate call nesting depth during inlining (default `64`).
    pub max_call_depth: usize,
    /// Maximum combined nonzero integer power repetitions per modifier chain
    /// (default `1_024`). A zero power does not waive this check.
    pub max_pow_unroll: u32,
    /// Maximum total expression nodes generated during substitution and decomposition,
    /// including intermediate copies (default `1_000_000`).
    pub max_generated_exprs: usize,
    /// Maximum cumulative pass work across visits, empty gates, substitutions,
    /// control propagation, and barrier target expansion (default `10_000_000`).
    pub max_work: usize,
    /// Drop unreferenced gate definitions after inlining (default `true`).
    pub prune_unused_gates: bool,
    /// Verification budgets and numeric policy applied to the inlined output.
    pub verify: VerifyOptions,
}

impl Default for InlineOptions {
    fn default() -> Self {
        Self {
            basis: InlineBasis::default(),
            allow_opaque: true,
            max_inlined_ops: 1_000_000,
            max_call_depth: 64,
            max_pow_unroll: 1_024,
            max_generated_exprs: 1_000_000,
            max_work: 10_000_000,
            prune_unused_gates: true,
            verify: VerifyOptions::default(),
        }
    }
}

/// Resource ceiling reached during [`inline_gates`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum InlineLimitKind {
    /// Maximum emitted operations (`max_inlined_ops` or `verify.max_ops`).
    InlinedOps,
    /// Maximum composite gate call nesting depth (`max_call_depth`).
    CallDepth,
    /// Maximum static integer `pow(k)` unrolling count (`max_pow_unroll`).
    PowUnroll,
    /// Maximum generated or stored expression nodes (`max_generated_exprs` or `verify.max_expr_nodes`).
    GeneratedExprs,
    /// Maximum expression tree height (`verify.max_expr_depth`).
    ExprDepth,
    /// Maximum cumulative pass work (`max_work`).
    Work,
    /// Maximum IR operand count (`verify.max_operands`).
    Operands,
}

/// Structured failure returned by [`inline_gates`].
///
/// No partial [`VerifiedIr`] is returned on error; the input circuit remains unchanged.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineError {
    /// A configured resource budget was exceeded.
    ResourceLimit {
        /// Which limit ran out.
        kind: InlineLimitKind,
        /// Configured ceiling.
        limit: usize,
        /// Primary call-site or operation span.
        span: Span,
        /// Related gate definition span, when available.
        definition_span: Option<Span>,
    },
    /// Fallible workspace or output allocation failed.
    AllocationFailed {
        /// Span of the operation triggering the allocation.
        span: Span,
    },
    /// A constant angle or exponent evaluated to `NaN` or `±Inf`.
    NonFiniteConstant {
        /// Primary call-site or expression span.
        span: Span,
        /// Related gate definition span, when available.
        definition_span: Option<Span>,
    },
    /// A gate or opaque call cannot be expressed in the requested [`InlineBasis`].
    UnsupportedBasis {
        /// Short explanation of the basis violation.
        detail: &'static str,
        /// Primary call-site span.
        span: Span,
        /// Related gate definition span, when available.
        definition_span: Option<Span>,
    },
    /// A modifier chain cannot be eliminated or decomposed under the requested basis.
    UnsupportedModifier {
        /// Short explanation of the modifier failure.
        detail: &'static str,
        /// Primary call-site span.
        span: Span,
        /// Related gate definition span, when available.
        definition_span: Option<Span>,
    },
    /// Substitution could change dynamic evaluation counts or runtime checks.
    UnsupportedArgument {
        /// Original call site.
        span: Span,
    },
    /// Output failed post-pass verification.
    Verification(Vec<IrError>),
}

impl InlineError {
    /// Converts this error into one or more renderable [`Diagnostic`]s.
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::ResourceLimit {
                kind,
                limit,
                span,
                definition_span,
            } => {
                let msg = format!(
                    "inlining resource limit {:?} exceeded (limit {limit})",
                    kind
                );
                let mut d = Diagnostic::error(msg.clone())
                    .with_code("IRI001")
                    .with_primary_label(*span, msg);
                if let Some(def) = definition_span {
                    d = d.with_secondary_label(*def, "gate defined here");
                }
                vec![d]
            }
            Self::AllocationFailed { span } => {
                let msg = "cannot allocate inlining output or workspace";
                vec![
                    Diagnostic::error(msg)
                        .with_code("IRI002")
                        .with_primary_label(*span, msg),
                ]
            }
            Self::NonFiniteConstant {
                span,
                definition_span,
            } => {
                let msg = "non-finite constant angle or exponent during inlining";
                let mut d = Diagnostic::error(msg)
                    .with_code("IRI003")
                    .with_primary_label(*span, msg);
                if let Some(def) = definition_span {
                    d = d.with_secondary_label(*def, "gate defined here");
                }
                vec![d]
            }
            Self::UnsupportedBasis {
                detail,
                span,
                definition_span,
            } => {
                let mut d = Diagnostic::error(*detail)
                    .with_code("IRI004")
                    .with_primary_label(*span, *detail);
                if let Some(def) = definition_span {
                    d = d.with_secondary_label(*def, "gate defined here");
                }
                vec![d]
            }
            Self::UnsupportedModifier {
                detail,
                span,
                definition_span,
            } => {
                let mut d = Diagnostic::error(*detail)
                    .with_code("IRI005")
                    .with_primary_label(*span, *detail);
                if let Some(def) = definition_span {
                    d = d.with_secondary_label(*def, "gate defined here");
                }
                vec![d]
            }
            Self::UnsupportedArgument { span } => {
                let msg =
                    "cannot preserve argument evaluation counts or checks during gate expansion";
                vec![
                    Diagnostic::error(msg)
                        .with_code("IRI007")
                        .with_primary_label(*span, msg),
                ]
            }
            Self::Verification(errors) => {
                if errors.is_empty() {
                    let msg = "inlined IR failed verification (diagnostics suppressed)";
                    vec![
                        Diagnostic::error(msg)
                            .with_code("IRI006")
                            .with_primary_label(Span::DUMMY, msg),
                    ]
                } else {
                    errors.iter().map(IrError::to_diagnostic).collect()
                }
            }
        }
    }
}

impl fmt::Display for InlineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResourceLimit { kind, limit, .. } => {
                write!(
                    f,
                    "IRI001: inlining limit {kind:?} exceeded (limit {limit})"
                )
            }
            Self::AllocationFailed { .. } => {
                write!(f, "IRI002: cannot allocate inlining output or workspace")
            }
            Self::NonFiniteConstant { .. } => {
                write!(
                    f,
                    "IRI003: non-finite constant angle or exponent during inlining"
                )
            }
            Self::UnsupportedArgument { .. } => write!(
                f,
                "IRI007: cannot preserve argument evaluation counts or checks during gate expansion"
            ),
            Self::UnsupportedBasis { detail, .. } => write!(f, "IRI004: {detail}"),
            Self::UnsupportedModifier { detail, .. } => write!(f, "IRI005: {detail}"),
            Self::Verification(errors) => {
                write!(
                    f,
                    "IRI006: inlined IR failed verification ({} error(s))",
                    errors.len()
                )
            }
        }
    }
}

impl std::error::Error for InlineError {}

#[derive(Clone, Debug)]
enum EvalModifier {
    Inv,
    Pow(EvalVal),
    Controls(Vec<Control<QubitOperand>>),
}

struct NormalizedModifiers {
    controls: Vec<Control<QubitOperand>>,
    invert: bool,
    reps: u64,
    zero: bool,
}

struct CallFrame {
    gate_id: GateId,
    def_span: Span,
    call_span: Span,
    call_depth: usize,
    reps_left: u64,
    invert: bool,
    controls: Vec<Control<QubitOperand>>,
    env: Vec<EvalVal>,
    targets: Vec<QubitOperand>,
    next_step: usize,
}

struct Inliner<'a> {
    src: &'a VerifiedIr,
    options: &'a InlineOptions,
    strict_basis: Option<BasisMask>,
    out: IrProgram,
    scratch: ScratchExprPool,
    /// Maps source `GateId` to compacted output `GateId` when `prune_unused_gates` is `true`.
    kept_gate_map: HashMap<GateId, GateId>,
    ops_left: usize,
    total_ops_left: usize,
    work_left: usize,
    generated_exprs_left: usize,
    operands_left: usize,
}

/// Inlines composite user gates and optionally decomposes standard gates and
/// modifiers into a target basis, returning a freshly verified [`VerifiedIr`].
///
/// The pass preserves exact full-unitary semantics (including global phase and
/// modifier evaluation order) and uses explicit stacks with resource budgets.
///
/// # Errors
///
/// [`InlineError::ResourceLimit`] identifies the exhausted budget. For example,
/// expanding empty calls costs [`InlineOptions::max_work`] even if the output
/// fits [`InlineOptions::max_inlined_ops`]. Allocation and output verification
/// failures are reported separately. Inspect [`InlineError::to_diagnostics`]
/// for source locations.
///
/// A requested basis may lack a supported decomposition for a gate or modifier.
/// Constant evaluation can also fail with [`InlineError::NonFiniteConstant`].
/// If expansion could change dynamic argument evaluation counts or runtime
/// checks, the pass returns [`InlineError::UnsupportedArgument`].
///
/// # Example
///
/// ```
/// use qasmkit_common::Span;
/// use qasmkit_ir::{
///     GateBodyOp, GateQubitId, GateTarget, InlineBasis, InlineOptions, IrBuilder, StandardGate,
///     VerifyOptions, inline_gates,
/// };
///
/// let mut b = IrBuilder::new();
/// let s = Span::DUMMY;
/// let q = b.add_qreg("q", 2, s).unwrap();
/// let q0 = b.qubit(q, 0, s).unwrap();
/// let q1 = b.qubit(q, 1, s).unwrap();
/// let bell = b.define_composite(
///     "bell",
///     vec![],
///     vec!["a".into(), "b".into()],
///     vec![
///         GateBodyOp::GateCall {
///             target: GateTarget::Standard(StandardGate::H),
///             modifiers: vec![],
///             params: vec![],
///             targets: vec![GateQubitId::new(0)],
///             span: s,
///         },
///         GateBodyOp::GateCall {
///             target: GateTarget::Standard(StandardGate::Cx),
///             modifiers: vec![],
///             params: vec![],
///             targets: vec![GateQubitId::new(0), GateQubitId::new(1)],
///             span: s,
///         },
///     ],
///     s,
/// ).unwrap();
/// b.entry().gate(GateTarget::User(bell), vec![], &[q0, q1], s).unwrap();
/// let ir = b.build_verified(&VerifyOptions::default()).unwrap();
///
/// let mut opts = InlineOptions::default();
/// opts.basis = InlineBasis::UniversalUCx;
/// let inlined = inline_gates(&ir, &opts).unwrap();
/// assert!(inlined.gates().is_empty());
/// assert_eq!(inlined.block(inlined.entry()).unwrap().ops.len(), 2);
///
/// opts.max_work = 0;
/// assert!(matches!(inline_gates(&ir, &opts),
///     Err(qasmkit_ir::InlineError::ResourceLimit {
///         kind: qasmkit_ir::InlineLimitKind::Work, ..
///     })));
/// ```
pub fn inline_gates(ir: &VerifiedIr, options: &InlineOptions) -> Result<VerifiedIr, InlineError> {
    let strict_basis = BasisMask::from_basis(&options.basis);

    let mut inliner = Inliner {
        src: ir,
        options,
        strict_basis,
        out: IrProgram {
            num_qubits: ir.num_qubits(),
            qregs: Vec::new(),
            hardware_qubits: Vec::new(),
            vars: Vec::new(),
            gates: Vec::new(),
            blocks: Vec::new(),
            entry: BlockId::new(0),
            exprs: Vec::new(),
        },
        scratch: ScratchExprPool::default(),
        kept_gate_map: HashMap::new(),
        ops_left: options.max_inlined_ops,
        total_ops_left: options.verify.max_ops,
        work_left: options.max_work,
        generated_exprs_left: options.max_generated_exprs,
        operands_left: options.verify.max_operands,
    };

    inliner.run()?;

    let out = inliner.out;
    out.into_verified(&options.verify)
        .map_err(|(_, errors)| InlineError::Verification(errors))
}

impl Inliner<'_> {
    fn debit_work(
        &mut self,
        n: usize,
        span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        self.work_left = self
            .work_left
            .checked_sub(n)
            .ok_or(InlineError::ResourceLimit {
                kind: InlineLimitKind::Work,
                limit: self.options.max_work,
                span,
                definition_span: def_span,
            })?;
        Ok(())
    }

    fn debit_generated_exprs(
        &mut self,
        n: usize,
        span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        self.generated_exprs_left =
            self.generated_exprs_left
                .checked_sub(n)
                .ok_or(InlineError::ResourceLimit {
                    kind: InlineLimitKind::GeneratedExprs,
                    limit: self.options.max_generated_exprs,
                    span,
                    definition_span: def_span,
                })?;
        Ok(())
    }

    fn debit_operands(
        &mut self,
        n: usize,
        span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        self.operands_left =
            self.operands_left
                .checked_sub(n)
                .ok_or(InlineError::ResourceLimit {
                    kind: InlineLimitKind::Operands,
                    limit: self.options.verify.max_operands,
                    span,
                    definition_span: def_span,
                })?;
        Ok(())
    }

    fn debit_total_ops(
        &mut self,
        n: usize,
        span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        self.total_ops_left =
            self.total_ops_left
                .checked_sub(n)
                .ok_or(InlineError::ResourceLimit {
                    kind: InlineLimitKind::InlinedOps,
                    limit: self.options.verify.max_ops,
                    span,
                    definition_span: def_span,
                })?;
        Ok(())
    }

    fn run(&mut self) -> Result<(), InlineError> {
        self.copy_declarations()?;
        if !self.options.prune_unused_gates {
            self.copy_all_gates()?;
        }
        self.inline_blocks()?;
        Ok(())
    }

    fn copy_declarations(&mut self) -> Result<(), InlineError> {
        self.debit_work(self.src.qregs().len(), Span::DUMMY, None)?;
        self.out
            .qregs
            .try_reserve_exact(self.src.qregs().len())
            .map_err(|_| InlineError::AllocationFailed { span: Span::DUMMY })?;
        for r in self.src.qregs() {
            self.debit_work(r.name.len(), r.span, None)?;
            let name = Self::clone_string(&r.name, r.span)?;
            self.out.qregs.push(crate::QubitReg {
                name,
                offset: r.offset,
                len: r.len,
                span: r.span,
            });
        }

        self.debit_work(self.src.hardware_qubits().len(), Span::DUMMY, None)?;
        self.out
            .hardware_qubits
            .try_reserve_exact(self.src.hardware_qubits().len())
            .map_err(|_| InlineError::AllocationFailed { span: Span::DUMMY })?;
        self.out
            .hardware_qubits
            .extend_from_slice(self.src.hardware_qubits());

        self.debit_work(self.src.vars().len(), Span::DUMMY, None)?;
        self.out
            .vars
            .try_reserve_exact(self.src.vars().len())
            .map_err(|_| InlineError::AllocationFailed { span: Span::DUMMY })?;
        for v in self.src.vars() {
            let init = match v.init {
                Some(id) => {
                    self.debit_operands(1, v.span, None)?;
                    Some(self.copy_src_expr_to_out(id, v.span, None)?)
                }
                None => None,
            };
            self.debit_work(v.name.len(), v.span, None)?;
            let name = Self::clone_string(&v.name, v.span)?;
            self.out.vars.push(ClassicalVar {
                name,
                ty: v.ty,
                scope: v.scope,
                io: v.io,
                is_const: v.is_const,
                init,
                span: v.span,
            });
        }
        Ok(())
    }

    fn clone_string(s: &str, span: Span) -> Result<String, InlineError> {
        let mut out = String::new();
        out.try_reserve_exact(s.len())
            .map_err(|_| InlineError::AllocationFailed { span })?;
        out.push_str(s);
        Ok(out)
    }

    fn clone_strings(list: &[String], span: Span) -> Result<Vec<String>, InlineError> {
        let mut out = Vec::new();
        out.try_reserve_exact(list.len())
            .map_err(|_| InlineError::AllocationFailed { span })?;
        for s in list {
            out.push(Self::clone_string(s, span)?);
        }
        Ok(out)
    }

    fn charge_signature(&mut self, gate: &GateDef, span: Span) -> Result<(), InlineError> {
        self.debit_work(gate.params.len(), span, Some(gate.span))?;
        self.debit_work(gate.qubits.len(), span, Some(gate.span))?;
        self.debit_work(gate.name.len(), span, Some(gate.span))?;
        for name in gate.params.iter().chain(&gate.qubits) {
            self.debit_work(name.len(), span, Some(gate.span))?;
        }
        Ok(())
    }

    fn copy_all_gates(&mut self) -> Result<(), InlineError> {
        self.debit_work(self.src.gates().len(), Span::DUMMY, None)?;
        self.out
            .gates
            .try_reserve_exact(self.src.gates().len())
            .map_err(|_| InlineError::AllocationFailed { span: Span::DUMMY })?;
        for gate in self.src.gates() {
            self.charge_signature(gate, gate.span)?;
            let kind = match &gate.kind {
                GateDefKind::Opaque => GateDefKind::Opaque,
                GateDefKind::Composite { body } => {
                    self.debit_total_ops(body.len(), gate.span, Some(gate.span))?;
                    let mut new_body = Vec::new();
                    new_body
                        .try_reserve_exact(body.len())
                        .map_err(|_| InlineError::AllocationFailed { span: gate.span })?;
                    for op in body {
                        self.debit_work(1, op.span(), Some(gate.span))?;
                        match op {
                            GateBodyOp::GateCall {
                                target,
                                modifiers,
                                params,
                                targets,
                                span,
                            } => {
                                self.debit_work(modifiers.len(), *span, Some(gate.span))?;
                                self.debit_work(params.len(), *span, Some(gate.span))?;
                                self.debit_work(targets.len(), *span, Some(gate.span))?;
                                let mut new_mods = Vec::new();
                                new_mods
                                    .try_reserve_exact(modifiers.len())
                                    .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                                for m in modifiers {
                                    let copied = match m {
                                        Modifier::Inv => Modifier::Inv,
                                        Modifier::Pow(p) => {
                                            self.debit_operands(1, *span, Some(gate.span))?;
                                            Modifier::Pow(self.copy_src_param_to_out(
                                                *p,
                                                *span,
                                                Some(gate.span),
                                            )?)
                                        }
                                        Modifier::Controls(group) => {
                                            self.debit_operands(
                                                group.len(),
                                                *span,
                                                Some(gate.span),
                                            )?;
                                            self.debit_work(group.len(), *span, Some(gate.span))?;
                                            let mut g = Vec::new();
                                            g.try_reserve_exact(group.len()).map_err(|_| {
                                                InlineError::AllocationFailed { span: *span }
                                            })?;
                                            g.extend_from_slice(group);
                                            Modifier::Controls(g)
                                        }
                                    };
                                    new_mods.push(copied);
                                }
                                self.debit_operands(params.len(), *span, Some(gate.span))?;
                                let mut new_params = Vec::new();
                                new_params
                                    .try_reserve_exact(params.len())
                                    .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                                for &p in params {
                                    new_params.push(self.copy_src_param_to_out(
                                        p,
                                        *span,
                                        Some(gate.span),
                                    )?);
                                }
                                self.debit_operands(targets.len(), *span, Some(gate.span))?;
                                let mut new_targets = Vec::new();
                                new_targets
                                    .try_reserve_exact(targets.len())
                                    .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                                new_targets.extend_from_slice(targets);
                                new_body.push(GateBodyOp::GateCall {
                                    target: *target,
                                    modifiers: new_mods,
                                    params: new_params,
                                    targets: new_targets,
                                    span: *span,
                                });
                            }
                            GateBodyOp::Barrier { targets, span } => {
                                let new_targets = match targets {
                                    GateBarrierTargets::AllParams => GateBarrierTargets::AllParams,
                                    GateBarrierTargets::Qubits(qs) => {
                                        self.debit_work(qs.len(), *span, Some(gate.span))?;
                                        self.debit_operands(qs.len(), *span, Some(gate.span))?;
                                        let mut out_qs = Vec::new();
                                        out_qs.try_reserve_exact(qs.len()).map_err(|_| {
                                            InlineError::AllocationFailed { span: *span }
                                        })?;
                                        out_qs.extend_from_slice(qs);
                                        GateBarrierTargets::Qubits(out_qs)
                                    }
                                };
                                new_body.push(GateBodyOp::Barrier {
                                    targets: new_targets,
                                    span: *span,
                                });
                            }
                        }
                    }
                    GateDefKind::Composite { body: new_body }
                }
            };
            self.out.gates.push(GateDef {
                name: Self::clone_string(&gate.name, gate.span)?,
                params: Self::clone_strings(&gate.params, gate.span)?,
                qubits: Self::clone_strings(&gate.qubits, gate.span)?,
                kind,
                span: gate.span,
            });
        }
        Ok(())
    }

    fn copy_src_param_to_out(
        &mut self,
        param: Param,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<Param, InlineError> {
        match param {
            Param::Float(x) => Ok(Param::Float(x)),
            Param::Expr(id) => Ok(Param::Expr(
                self.copy_src_expr_to_out(id, call_span, def_span)?,
            )),
        }
    }

    fn ensure_opaque_gate(
        &mut self,
        src_id: GateId,
        call_span: Span,
    ) -> Result<GateId, InlineError> {
        if !self.options.prune_unused_gates {
            return Ok(src_id);
        }
        if let Some(&mapped) = self.kept_gate_map.get(&src_id) {
            return Ok(mapped);
        }
        let Some(gate) = self.src.gate(src_id) else {
            return Err(InlineError::AllocationFailed { span: call_span });
        };
        self.charge_signature(gate, call_span)?;
        let new_idx = u32::try_from(self.out.gates.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        let new_id = GateId::new(new_idx);
        self.out
            .gates
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        self.kept_gate_map
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        self.out.gates.push(GateDef {
            name: Self::clone_string(&gate.name, gate.span)?,
            params: Self::clone_strings(&gate.params, gate.span)?,
            qubits: Self::clone_strings(&gate.qubits, gate.span)?,
            kind: GateDefKind::Opaque,
            span: gate.span,
        });
        self.kept_gate_map.insert(src_id, new_id);
        Ok(new_id)
    }

    fn alloc_out_block(&mut self, span: Span) -> Result<BlockId, InlineError> {
        if self.out.blocks.len() >= self.options.verify.max_blocks {
            return Err(InlineError::Verification(vec![IrError::new(
                "IR001",
                span,
                "block limit exceeded",
            )]));
        }
        let idx = u32::try_from(self.out.blocks.len())
            .map_err(|_| InlineError::AllocationFailed { span })?;
        self.out
            .blocks
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span })?;
        self.out.blocks.push(Block::default());
        Ok(BlockId::new(idx))
    }

    fn emit_op(
        &mut self,
        out_block: BlockId,
        op: Op,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        let span = op.span();
        self.ops_left = self
            .ops_left
            .checked_sub(1)
            .ok_or(InlineError::ResourceLimit {
                kind: InlineLimitKind::InlinedOps,
                limit: self.options.max_inlined_ops,
                span,
                definition_span: def_span,
            })?;
        self.debit_total_ops(1, span, def_span)?;
        self.debit_work(1, span, def_span)?;
        match &op {
            Op::GateCall {
                modifiers,
                params,
                targets,
                ..
            } => {
                self.debit_operands(targets.len(), span, def_span)?;
                self.debit_operands(params.len(), span, def_span)?;
                for m in modifiers {
                    match m {
                        Modifier::Inv => {}
                        Modifier::Pow(_) => self.debit_operands(1, span, def_span)?,
                        Modifier::Controls(group) => {
                            self.debit_operands(group.len(), span, def_span)?;
                        }
                    }
                }
            }
            Op::Measure { target, .. } => {
                self.debit_operands(1 + usize::from(target.is_some()), span, def_span)?;
            }
            Op::Reset { .. } => {
                self.debit_operands(1, span, def_span)?;
            }
            Op::Barrier {
                targets: BarrierTargets::Qubits(qs),
                ..
            } => {
                self.debit_operands(qs.len(), span, def_span)?;
            }
            Op::Barrier { .. } => {}
            Op::If { .. } => {
                self.debit_operands(1, span, def_span)?;
            }
        }
        let Some(block) = self.out.blocks.get_mut(out_block.index()) else {
            return Err(InlineError::AllocationFailed { span });
        };
        block
            .ops
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span })?;
        block.ops.push(op);
        Ok(())
    }

    fn inline_blocks(&mut self) -> Result<(), InlineError> {
        let out_entry = self.alloc_out_block(Span::DUMMY)?;
        self.out.entry = out_entry;

        let mut block_stack = Vec::new();
        block_stack
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: Span::DUMMY })?;
        block_stack.push((self.src.entry(), out_entry));

        while let Some((src_block_id, out_block_id)) = block_stack.pop() {
            self.debit_work(1, Span::DUMMY, None)?;
            let Some(src_block) = self.src.block(src_block_id) else {
                continue;
            };
            for op in &src_block.ops {
                match op {
                    Op::GateCall {
                        target,
                        modifiers,
                        params,
                        targets,
                        span,
                    } => {
                        self.inline_top_gate_call(
                            out_block_id,
                            *target,
                            modifiers,
                            params,
                            targets,
                            *span,
                        )?;
                    }
                    Op::Measure {
                        qubit,
                        target,
                        span,
                    } => {
                        self.emit_op(
                            out_block_id,
                            Op::Measure {
                                qubit: *qubit,
                                target: target.clone(),
                                span: *span,
                            },
                            None,
                        )?;
                    }
                    Op::Reset { qubit, span } => {
                        self.emit_op(
                            out_block_id,
                            Op::Reset {
                                qubit: *qubit,
                                span: *span,
                            },
                            None,
                        )?;
                    }
                    Op::Barrier { targets, span } => {
                        let copied = match targets {
                            BarrierTargets::All => BarrierTargets::All,
                            BarrierTargets::Prefix(k) => BarrierTargets::Prefix(*k),
                            BarrierTargets::Qubits(qs) => {
                                self.debit_work(qs.len(), *span, None)?;
                                let mut out_qs = Vec::new();
                                out_qs
                                    .try_reserve_exact(qs.len())
                                    .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                                out_qs.extend_from_slice(qs);
                                BarrierTargets::Qubits(out_qs)
                            }
                        };
                        self.emit_op(
                            out_block_id,
                            Op::Barrier {
                                targets: copied,
                                span: *span,
                            },
                            None,
                        )?;
                    }
                    Op::If {
                        condition,
                        then_block,
                        else_block,
                        span,
                    } => {
                        let out_cond = self.copy_src_expr_to_out(*condition, *span, None)?;
                        let out_then = self.alloc_out_block(*span)?;
                        let out_else = match else_block {
                            Some(_) => Some(self.alloc_out_block(*span)?),
                            None => None,
                        };
                        self.emit_op(
                            out_block_id,
                            Op::If {
                                condition: out_cond,
                                then_block: out_then,
                                else_block: out_else,
                                span: *span,
                            },
                            None,
                        )?;
                        if let (Some(src_e), Some(out_e)) = (*else_block, out_else) {
                            block_stack
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                            block_stack.push((src_e, out_e));
                        }
                        block_stack
                            .try_reserve(1)
                            .map_err(|_| InlineError::AllocationFailed { span: *span })?;
                        block_stack.push((*then_block, out_then));
                    }
                }
            }
        }
        Ok(())
    }

    fn inline_top_gate_call(
        &mut self,
        out_block: BlockId,
        target: GateTarget,
        modifiers: &[Modifier<QubitOperand>],
        params: &[Param],
        targets: &[QubitOperand],
        call_span: Span,
    ) -> Result<(), InlineError> {
        let def_span = match target {
            GateTarget::User(id) => self.src.gate(id).map(|g| g.span),
            GateTarget::Standard(_) => None,
        };

        self.debit_work(params.len(), call_span, def_span)?;
        self.debit_work(modifiers.len(), call_span, def_span)?;
        self.debit_work(targets.len(), call_span, def_span)?;
        // Evaluate all top-level arguments and modifier exponents upfront before
        // any `pow(0)` elimination or composite entry.
        let mut eval_params = Vec::new();
        eval_params
            .try_reserve_exact(params.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        for &p in params {
            let v = self.eval_param_in_env(p, &[], call_span, def_span)?;
            eval_params.push(self.finalize_angle_val(v, call_span, def_span)?);
        }

        let mut eval_mods = Vec::new();
        eval_mods
            .try_reserve_exact(modifiers.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        for m in modifiers {
            let em = match m {
                Modifier::Inv => EvalModifier::Inv,
                Modifier::Pow(p) => {
                    EvalModifier::Pow(self.eval_param_in_env(*p, &[], call_span, def_span)?)
                }
                Modifier::Controls(group) => {
                    self.debit_work(group.len(), call_span, def_span)?;
                    let mut g = Vec::new();
                    g.try_reserve_exact(group.len())
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    g.extend_from_slice(group);
                    EvalModifier::Controls(g)
                }
            };
            eval_mods.push(em);
        }

        let mut mapped_targets = Vec::new();
        mapped_targets
            .try_reserve_exact(targets.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        mapped_targets.extend_from_slice(targets);

        let mut call_stack: Vec<CallFrame> = Vec::new();
        self.dispatch_call(
            out_block,
            &mut call_stack,
            0,
            target,
            eval_mods,
            eval_params,
            mapped_targets,
            call_span,
        )?;

        // Explicit-stack iterative expansion of composite gate bodies.
        while let Some(frame_idx) = call_stack.len().checked_sub(1) {
            let (gate_id, def_span, call_span, call_depth, invert, next_step) = {
                let f = &call_stack[frame_idx];
                (
                    f.gate_id,
                    f.def_span,
                    f.call_span,
                    f.call_depth,
                    f.invert,
                    f.next_step,
                )
            };

            let Some(gate_def) = self.src.gate(gate_id) else {
                call_stack.pop();
                continue;
            };
            let GateDefKind::Composite { body } = &gate_def.kind else {
                call_stack.pop();
                continue;
            };

            if next_step >= body.len() {
                let f = &mut call_stack[frame_idx];
                f.reps_left -= 1;
                if f.reps_left == 0 {
                    call_stack.pop();
                } else {
                    // Charge work for each repetition even when the gate body is empty.
                    self.debit_work(1, call_span, Some(def_span))?;
                    f.next_step = 0;
                }
                continue;
            }

            let body_idx = if invert {
                body.len() - 1 - next_step
            } else {
                next_step
            };
            call_stack[frame_idx].next_step = next_step + 1;
            self.debit_work(1, call_span, Some(def_span))?;

            let body_op = &body[body_idx];
            match body_op {
                GateBodyOp::Barrier { targets, .. } => {
                    let mapped = match targets {
                        GateBarrierTargets::AllParams => {
                            let f = &call_stack[frame_idx];
                            self.debit_work(f.targets.len(), call_span, Some(def_span))?;
                            let mut qs = Vec::new();
                            qs.try_reserve_exact(f.targets.len())
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            qs.extend_from_slice(&f.targets);
                            qs
                        }
                        GateBarrierTargets::Qubits(qs) => {
                            let f = &call_stack[frame_idx];
                            self.debit_work(qs.len(), call_span, Some(def_span))?;
                            let mut out_qs = Vec::new();
                            out_qs
                                .try_reserve_exact(qs.len())
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            for &q in qs {
                                let Some(&mapped_q) = f.targets.get(q.index()) else {
                                    return Err(InlineError::AllocationFailed { span: call_span });
                                };
                                out_qs.push(mapped_q);
                            }
                            out_qs
                        }
                    };
                    self.emit_op(
                        out_block,
                        Op::Barrier {
                            targets: BarrierTargets::Qubits(mapped),
                            span: call_span,
                        },
                        Some(def_span),
                    )?;
                }
                GateBodyOp::GateCall {
                    target: sub_target,
                    modifiers: sub_mods,
                    params: sub_params,
                    targets: sub_targets,
                    ..
                } => {
                    let sub_def_span = match *sub_target {
                        GateTarget::User(id) => self.src.gate(id).map(|g| g.span),
                        GateTarget::Standard(_) => Some(def_span),
                    };

                    self.debit_work(sub_params.len(), call_span, sub_def_span)?;
                    self.debit_work(sub_mods.len(), call_span, sub_def_span)?;
                    self.debit_work(sub_targets.len(), call_span, sub_def_span)?;
                    // Evaluate formal params in enclosing frame's environment.
                    let mut eval_sub_params = Vec::new();
                    eval_sub_params
                        .try_reserve_exact(sub_params.len())
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    for &p in sub_params {
                        let v = self.eval_param_in_env(
                            p,
                            &call_stack[frame_idx].env,
                            call_span,
                            sub_def_span,
                        )?;
                        eval_sub_params.push(self.finalize_angle_val(
                            v,
                            call_span,
                            sub_def_span,
                        )?);
                    }

                    // Map formal targets through enclosing frame's target map.
                    let mut mapped_sub_targets = Vec::new();
                    mapped_sub_targets
                        .try_reserve_exact(sub_targets.len())
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    for &q in sub_targets {
                        let Some(&mapped_q) = call_stack[frame_idx].targets.get(q.index()) else {
                            return Err(InlineError::AllocationFailed { span: call_span });
                        };
                        mapped_sub_targets.push(mapped_q);
                    }

                    // Evaluate and map inner modifiers, then prepend outer `(controls, invert)`
                    // without ever commuting `Inv` across a `Pow` modifier.
                    let mut inner_eval_mods = Vec::new();
                    inner_eval_mods
                        .try_reserve_exact(sub_mods.len())
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    for m in sub_mods {
                        let em = match m {
                            Modifier::Inv => EvalModifier::Inv,
                            Modifier::Pow(p) => EvalModifier::Pow(self.eval_param_in_env(
                                *p,
                                &call_stack[frame_idx].env,
                                call_span,
                                sub_def_span,
                            )?),
                            Modifier::Controls(group) => {
                                self.debit_work(group.len(), call_span, sub_def_span)?;
                                let mut mapped_group = Vec::new();
                                mapped_group.try_reserve_exact(group.len()).map_err(|_| {
                                    InlineError::AllocationFailed { span: call_span }
                                })?;
                                for c in group {
                                    let Some(&mapped_q) =
                                        call_stack[frame_idx].targets.get(c.qubit.index())
                                    else {
                                        return Err(InlineError::AllocationFailed {
                                            span: call_span,
                                        });
                                    };
                                    mapped_group.push(Control {
                                        qubit: mapped_q,
                                        value: c.value,
                                    });
                                }
                                EvalModifier::Controls(mapped_group)
                            }
                        };
                        inner_eval_mods.push(em);
                    }

                    let combined = self.prepend_outer_modifiers(
                        &call_stack[frame_idx].controls,
                        invert,
                        inner_eval_mods,
                        call_span,
                        sub_def_span,
                    )?;

                    self.dispatch_call(
                        out_block,
                        &mut call_stack,
                        call_depth,
                        *sub_target,
                        combined,
                        eval_sub_params,
                        mapped_sub_targets,
                        call_span,
                    )?;
                }
            }
        }

        if self.scratch.pending_reads != 0 {
            return Err(InlineError::UnsupportedArgument { span: call_span });
        }
        Ok(())
    }

    /// Combines outer `(controls, invert)` with `inner_mods` in exact outermost-first order.
    ///
    /// Adjacent `Controls` merge (outer before inner), and `Inv` commutes across `Controls`
    /// and cancels with an adjacent `Inv`, but NEVER crosses any `Pow` modifier.
    fn prepend_outer_modifiers(
        &mut self,
        outer_controls: &[Control<QubitOperand>],
        outer_invert: bool,
        inner_mods: Vec<EvalModifier>,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<Vec<EvalModifier>, InlineError> {
        if outer_controls.is_empty() && !outer_invert {
            return Ok(inner_mods);
        }
        self.debit_work(outer_controls.len(), call_span, def_span)?;

        let mut merged_controls = Vec::new();
        merged_controls
            .try_reserve(outer_controls.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        merged_controls.extend_from_slice(outer_controls);

        let mut pending_inv = outer_invert;
        let mut iter = inner_mods.into_iter().peekable();
        while let Some(front) = iter.peek() {
            match front {
                EvalModifier::Controls(_) => {
                    if let Some(EvalModifier::Controls(group)) = iter.next() {
                        merged_controls
                            .try_reserve(group.len())
                            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                        merged_controls.extend(group);
                    }
                }
                EvalModifier::Inv => {
                    let _ = iter.next();
                    pending_inv = !pending_inv;
                }
                EvalModifier::Pow(_) => break,
            }
        }

        let tail_len = iter.len();
        let mut out = Vec::new();
        out.try_reserve(
            usize::from(!merged_controls.is_empty()) + usize::from(pending_inv) + tail_len,
        )
        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        if !merged_controls.is_empty() {
            out.push(EvalModifier::Controls(merged_controls));
        }
        if pending_inv {
            out.push(EvalModifier::Inv);
        }
        out.extend(iter);
        Ok(out)
    }

    /// Normalizes a modifier chain where every `Pow` must be a bounded static integer
    /// (required when entering a composite gate or emitting under a strict basis).
    fn normalize_eliminable_modifiers(
        &mut self,
        modifiers: &[EvalModifier],
        call_span: Span,
        def_span: Option<Span>,
        non_int_detail: &'static str,
    ) -> Result<NormalizedModifiers, InlineError> {
        let mut controls = Vec::new();
        let mut invert = false;
        let mut reps: u64 = 1;
        let mut zero = false;

        for m in modifiers {
            self.debit_work(1, call_span, def_span)?;
            match m {
                EvalModifier::Controls(group) => {
                    self.debit_work(group.len(), call_span, def_span)?;
                    controls
                        .try_reserve(group.len())
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    controls.extend_from_slice(group);
                }
                EvalModifier::Inv => {
                    invert = !invert;
                }
                EvalModifier::Pow(val) => {
                    if let EvalVal::Scratch(id) = val {
                        // Classification may walk a shared chain of negations on every use.
                        self.debit_work(self.scratch.depth(*id), call_span, def_span)?;
                    }
                    let power = self.classify_eval_power(*val);
                    let limit = InlineError::ResourceLimit {
                        kind: InlineLimitKind::PowUnroll,
                        limit: self.options.max_pow_unroll as usize,
                        span: call_span,
                        definition_span: def_span,
                    };
                    if let Some((negative, magnitude)) = power.bounded_repetition() {
                        zero |= magnitude == 0;
                        if magnitude != 0 {
                            invert ^= negative;
                            reps = reps
                                .checked_mul(magnitude)
                                .filter(|&total| total <= u64::from(self.options.max_pow_unroll))
                                .ok_or(limit)?;
                        }
                    } else if power == PowerClass::LargeInteger {
                        return Err(limit);
                    } else if power == PowerClass::Invalid
                        && !self.options.verify.allow_non_finite_const
                    {
                        return Err(InlineError::NonFiniteConstant {
                            span: call_span,
                            definition_span: def_span,
                        });
                    } else if !zero
                        || power == PowerClass::Dynamic
                        || !self.scratch.can_substitute(*val)
                    {
                        return Err(InlineError::UnsupportedModifier {
                            detail: non_int_detail,
                            span: call_span,
                            definition_span: def_span,
                        });
                    }
                }
            }
        }

        Ok(NormalizedModifiers {
            controls,
            invert,
            reps,
            zero,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_call(
        &mut self,
        out_block: BlockId,
        call_stack: &mut Vec<CallFrame>,
        current_depth: usize,
        target: GateTarget,
        modifiers: Vec<EvalModifier>,
        params: Vec<EvalVal>,
        targets: Vec<QubitOperand>,
        call_span: Span,
    ) -> Result<(), InlineError> {
        let expands = match target {
            GateTarget::User(id) => {
                self.src
                    .gate(id)
                    .is_some_and(|g| matches!(g.kind, GateDefKind::Composite { .. }))
                    || (self.strict_basis.is_some() && !modifiers.is_empty())
            }
            GateTarget::Standard(gate) => self
                .strict_basis
                .is_some_and(|basis| !basis.allows(gate) || !modifiers.is_empty()),
        };
        if expands && params.iter().any(|&p| !self.scratch.can_substitute(p)) {
            return Err(InlineError::UnsupportedArgument { span: call_span });
        }
        match target {
            GateTarget::User(gate_id) => {
                let Some(gate_def) = self.src.gate(gate_id) else {
                    return Err(InlineError::AllocationFailed { span: call_span });
                };
                let def_span = gate_def.span;
                match &gate_def.kind {
                    GateDefKind::Composite { .. } => {
                        let next_depth = current_depth.saturating_add(1);
                        if next_depth > self.options.max_call_depth {
                            return Err(InlineError::ResourceLimit {
                                kind: InlineLimitKind::CallDepth,
                                limit: self.options.max_call_depth,
                                span: call_span,
                                definition_span: Some(def_span),
                            });
                        }
                        self.debit_work(1, call_span, Some(def_span))?;

                        let norm = self.normalize_eliminable_modifiers(
                            &modifiers,
                            call_span,
                            Some(def_span),
                            "non-integer or dynamic power cannot be distributed over composite gate",
                        )?;
                        if norm.zero || norm.reps == 0 {
                            return Ok(());
                        }
                        call_stack
                            .try_reserve(1)
                            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                        call_stack.push(CallFrame {
                            gate_id,
                            def_span,
                            call_span,
                            call_depth: next_depth,
                            reps_left: norm.reps,
                            invert: norm.invert,
                            controls: norm.controls,
                            env: params,
                            targets,
                            next_step: 0,
                        });
                        Ok(())
                    }
                    GateDefKind::Opaque => {
                        if !self.options.allow_opaque {
                            return Err(InlineError::UnsupportedBasis {
                                detail: "opaque gate is disallowed by InlineOptions::allow_opaque",
                                span: call_span,
                                definition_span: Some(def_span),
                            });
                        }
                        if self.strict_basis.is_some() {
                            let norm = self.normalize_eliminable_modifiers(
                                &modifiers,
                                call_span,
                                Some(def_span),
                                "modified opaque gate cannot be decomposed into target basis",
                            )?;
                            if norm.zero {
                                return Ok(());
                            }
                            if !norm.controls.is_empty() || norm.invert {
                                return Err(InlineError::UnsupportedModifier {
                                    detail: "modified opaque gate cannot be decomposed into target basis",
                                    span: call_span,
                                    definition_span: Some(def_span),
                                });
                            }
                            let mapped_id = self.ensure_opaque_gate(gate_id, call_span)?;
                            for _ in 0..norm.reps {
                                self.debit_work(params.len(), call_span, Some(def_span))?;
                                self.debit_work(targets.len(), call_span, Some(def_span))?;
                                let mut out_params = Vec::new();
                                out_params.try_reserve_exact(params.len()).map_err(|_| {
                                    InlineError::AllocationFailed { span: call_span }
                                })?;
                                for &p in &params {
                                    out_params.push(self.materialize_eval_val(
                                        p,
                                        false,
                                        call_span,
                                        Some(def_span),
                                    )?);
                                }
                                let mut out_targets = Vec::new();
                                out_targets.try_reserve_exact(targets.len()).map_err(|_| {
                                    InlineError::AllocationFailed { span: call_span }
                                })?;
                                out_targets.extend_from_slice(&targets);
                                self.emit_op(
                                    out_block,
                                    Op::GateCall {
                                        target: GateTarget::User(mapped_id),
                                        modifiers: Vec::new(),
                                        params: out_params,
                                        targets: out_targets,
                                        span: call_span,
                                    },
                                    Some(def_span),
                                )?;
                            }
                            Ok(())
                        } else {
                            let mapped_id = self.ensure_opaque_gate(gate_id, call_span)?;
                            self.emit_preserved_call(
                                out_block,
                                GateTarget::User(mapped_id),
                                modifiers,
                                params,
                                targets,
                                call_span,
                                Some(def_span),
                            )
                        }
                    }
                }
            }
            GateTarget::Standard(std_gate) => {
                if let Some(basis) = self.strict_basis {
                    let norm = self.normalize_eliminable_modifiers(
                        &modifiers,
                        call_span,
                        None,
                        "non-integer or dynamic power cannot be eliminated in strict basis",
                    )?;
                    if norm.zero {
                        return Ok(());
                    }
                    for _ in 0..norm.reps {
                        self.emit_strict_standard(
                            out_block,
                            basis,
                            std_gate,
                            &norm.controls,
                            norm.invert,
                            &params,
                            &targets,
                            call_span,
                            None,
                        )?;
                    }
                    Ok(())
                } else {
                    self.emit_preserved_call(
                        out_block,
                        GateTarget::Standard(std_gate),
                        modifiers,
                        params,
                        targets,
                        call_span,
                        None,
                    )
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_preserved_call(
        &mut self,
        out_block: BlockId,
        target: GateTarget,
        modifiers: Vec<EvalModifier>,
        params: Vec<EvalVal>,
        targets: Vec<QubitOperand>,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<(), InlineError> {
        let mut out_mods = Vec::new();
        out_mods
            .try_reserve_exact(modifiers.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        for m in modifiers {
            let om = match m {
                EvalModifier::Inv => Modifier::Inv,
                EvalModifier::Pow(v) => {
                    Modifier::Pow(self.materialize_eval_val(v, true, call_span, def_span)?)
                }
                EvalModifier::Controls(group) => Modifier::Controls(group),
            };
            out_mods.push(om);
        }

        let mut out_params = Vec::new();
        out_params
            .try_reserve_exact(params.len())
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        for p in params {
            out_params.push(self.materialize_eval_val(p, false, call_span, def_span)?);
        }

        self.emit_op(
            out_block,
            Op::GateCall {
                target,
                modifiers: out_mods,
                params: out_params,
                targets,
                span: call_span,
            },
            def_span,
        )
    }
}
