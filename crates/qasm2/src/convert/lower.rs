use super::{Budget, ConversionLimitKind, UGateConvention};
use crate as q;
use qasmkit_common::{Diagnostic, Span};
use qasmkit_ir::{self as ir, ExprNode, GateTarget, StandardGate, VerifyOptions};
use std::collections::HashSet;

mod angles;
mod mapping;
mod recognition;
use angles::Angle;
use mapping::Recipe;

/// Policy for replacing embedded definitions with standard gates.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum StdlibRecognition {
    /// Keep all user `gate` declarations verbatim as `GateDef`; only built-in `U` and `CX` map to `StandardGate`.
    #[default]
    None,
    /// Require trusted embedded provenance and verify the resolved definition closure.
    VerifiedQelib1,
}

/// Conversion policy and cumulative limits for one program.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToIrOptions {
    /// Matrix convention for every native U.
    pub u_convention: UGateConvention,
    /// Disabled by default.
    pub recognize_stdlib: StdlibRecognition,
    /// Total emitted instructions, including gate bodies, guards and phase corrections.
    pub max_expanded_ops: usize,
    /// Visits, text and expression copies, including duplicates before deduplication.
    pub max_work: usize,
    /// Maximum **cumulative** qubits materialized across all explicit `barrier` target lists (default `1_000_000`).
    pub max_barrier_qubits: usize,
    /// Limits and numeric policy for the resulting IR.
    pub verify: VerifyOptions,
}
impl Default for ToIrOptions {
    fn default() -> Self {
        Self {
            u_convention: Default::default(),
            recognize_stdlib: Default::default(),
            max_expanded_ops: 1_000_000,
            max_work: 10_000_000,
            max_barrier_qubits: 1_000_000,
            verify: Default::default(),
        }
    }
}

/// No partial IR is returned after a conversion failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToIrError {
    /// A configured limit was exceeded.
    ResourceLimit {
        /// Budget that ran out.
        kind: ConversionLimitKind,
        /// Original configured maximum.
        limit: usize,
        /// Operation or declaration that exhausted the budget.
        span: Span,
    },
    /// Fallible allocation failed.
    AllocationFailed {
        /// Source of the allocation.
        span: Span,
    },
    /// A size or index cannot be represented.
    RepresentationOverflow {
        /// Source of the out-of-range value.
        span: Span,
    },
    /// Verified input or an internal recipe broke a lowering invariant.
    InternalInvariant {
        /// Short description of the violated invariant.
        detail: &'static str,
        /// Source of the unexpected state.
        span: Span,
    },
    /// Constant evaluation failed under the finite-only policy.
    NonFiniteConstant {
        /// Source of the offending angle.
        span: Span,
    },
    /// The converted program failed the requested IR validation policy.
    Verification(Vec<ir::IrError>),
}
impl std::fmt::Display for ToIrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ResourceLimit { kind, limit, .. } => write!(
                f,
                "QASM 2 lowering {kind:?} limit exceeded (maximum {limit})"
            ),
            Self::AllocationFailed { .. } => f.write_str("QASM 2 lowering allocation failed"),
            Self::RepresentationOverflow { .. } => {
                f.write_str("QASM 2 size or index exceeds the IR representation")
            }
            Self::InternalInvariant { detail, .. } => {
                write!(f, "QASM 2 lowering invariant violated: {detail}")
            }
            Self::NonFiniteConstant { .. } => f.write_str("non-finite QASM 2 constant"),
            Self::Verification(errors) => {
                write!(f, "IR validation failed ({} diagnostics)", errors.len())
            }
        }
    }
}
impl std::error::Error for ToIrError {}

type Result<T> = std::result::Result<T, ToIrError>;
impl ToIrError {
    /// Convert to source diagnostics, preserving IR codes and secondary labels.
    /// A suppressed verifier report remains empty.
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        let (code, span) = match self {
            Self::ResourceLimit { span, .. } => ("LQ2001", *span),
            Self::NonFiniteConstant { span } => ("LQ2002", *span),
            Self::AllocationFailed { span } => ("LQ2003", *span),
            Self::RepresentationOverflow { span } => ("LQ2004", *span),
            Self::InternalInvariant { span, .. } => ("LQ2005", *span),
            Self::Verification(errors) => {
                return errors.iter().map(ir::IrError::to_diagnostic).collect();
            }
        };
        vec![
            Diagnostic::error(self.to_string())
                .with_code(code)
                .with_primary_label(span, self.to_string()),
        ]
    }
}

fn debit(budget: &mut Budget, n: usize, span: Span) -> Result<()> {
    budget.left = budget.left.checked_sub(n).ok_or(ToIrError::ResourceLimit {
        kind: budget.kind,
        limit: budget.limit,
        span,
    })?;
    Ok(())
}
fn reserved<T>(n: usize, span: Span) -> Result<Vec<T>> {
    let mut items = Vec::new();
    items
        .try_reserve_exact(n)
        .map_err(|_| ToIrError::AllocationFailed { span })?;
    Ok(items)
}
fn fixed<T, const N: usize>(items: [T; N], span: Span) -> Result<Vec<T>> {
    let mut v = reserved(N, span)?;
    v.extend(items);
    Ok(v)
}
fn narrow(n: usize, span: Span) -> Result<u32> {
    u32::try_from(n).map_err(|_| ToIrError::RepresentationOverflow { span })
}
fn push<T>(v: &mut Vec<T>, value: T, span: Span) -> Result<()> {
    v.try_reserve(1)
        .map_err(|_| ToIrError::AllocationFailed { span })?;
    v.push(value);
    Ok(())
}

struct Lower<'a> {
    options: &'a ToIrOptions,
    out: ir::IrProgram,
    // Indexed by source gate ID. None denotes an unused trusted definition.
    recipes: Vec<Option<Recipe>>,
    prefix: Vec<u32>,
    barrier_seen: HashSet<u32>,
    work: Budget,
    remaining_ops: Budget,
    barrier_bits: Budget,
    entries: Budget,
    ops: Budget,
    operands: Budget,
}

/// Convert a verified program, then check the complete output before publishing it.
/// The caller retains the source map for interpreting spans in the result.
/// A register broadcast is expanded into scalar operations. Each phase
/// correction also counts toward [`ToIrOptions::max_expanded_ops`].
///
/// # Errors
///
/// Returns [`ToIrError`] on unsupported input, numeric or resource limits,
/// failed fallible reservations, or failed IR verification. No partial program
/// is returned. This does not guarantee recovery from global allocator exhaustion.
///
/// # Example
///
/// ```
/// use qasmkit_qasm2 as qasm2;
/// use qasmkit_ir as ir;
/// let source = qasm2::analyze("bell.qasm",
///     "include \"qelib1.inc\"; qreg q[2]; creg c[2]; h q[0]; CX q[0],q[1]; measure q -> c;");
/// let circuit = qasm2::to_ir(source.verified().unwrap(), &Default::default()).unwrap();
/// assert_eq!(circuit.profile(), ir::IrProfile::Static);
/// ```
pub fn to_ir(program: &q::VerifiedProgram, options: &ToIrOptions) -> Result<ir::VerifiedIr> {
    if options.verify.max_blocks == 0 {
        return Err(ToIrError::ResourceLimit {
            kind: ConversionLimitKind::Blocks,
            limit: 0,
            span: Span::DUMMY,
        });
    }
    let mut lower = Lower {
        options,
        out: ir::IrProgram {
            num_qubits: 0,
            qregs: Vec::new(),
            hardware_qubits: Vec::new(),
            vars: Vec::new(),
            gates: Vec::new(),
            blocks: fixed([ir::Block::default()], Span::DUMMY)?,
            entry: ir::BlockId::new(0),
            exprs: Vec::new(),
        },
        recipes: vec![],
        prefix: fixed([0], Span::DUMMY)?,
        barrier_seen: HashSet::new(),
        work: Budget::new(ConversionLimitKind::Work, options.max_work),
        remaining_ops: Budget::new(ConversionLimitKind::ExpandedOps, options.max_expanded_ops),
        barrier_bits: Budget::new(
            ConversionLimitKind::BarrierQubits,
            options.max_barrier_qubits,
        ),
        ops: Budget::new(ConversionLimitKind::Ops, options.verify.max_ops),
        operands: Budget::new(ConversionLimitKind::Operands, options.verify.max_operands),
        entries: Budget::new(
            ConversionLimitKind::TableEntries,
            options.verify.max_table_entries,
        ),
    };
    lower.registers(program)?;
    lower.definitions(program)?;
    for op in program.operations() {
        lower.operation(program, op)?;
    }
    lower
        .out
        .into_verified(&options.verify)
        .map_err(|(_, errors)| ToIrError::Verification(errors))
}

impl Lower<'_> {
    fn name(&mut self, name: &str, span: Span) -> Result<String> {
        debit(&mut self.work, name.len(), span)?;
        let mut text = String::new();
        text.try_reserve(name.len())
            .map_err(|_| ToIrError::AllocationFailed { span })?;
        text.push_str(name);
        Ok(text)
    }

    fn formal_name(&mut self, prefix: char, index: usize, span: Span) -> Result<String> {
        use std::fmt::Write;
        let bytes = 2 + index.checked_ilog10().unwrap_or(0) as usize;
        debit(&mut self.work, bytes, span)?;
        let mut name = String::new();
        name.try_reserve_exact(bytes)
            .map_err(|_| ToIrError::AllocationFailed { span })?;
        write!(name, "{prefix}{index}").map_err(|_| ToIrError::AllocationFailed { span })?;
        Ok(name)
    }

    fn registers(&mut self, program: &q::VerifiedProgram) -> Result<()> {
        let qreg_cap = program.qregs().len().min(self.entries.left);
        self.out
            .qregs
            .try_reserve_exact(qreg_cap)
            .map_err(|_| ToIrError::AllocationFailed { span: Span::DUMMY })?;
        self.prefix
            .try_reserve_exact(qreg_cap)
            .map_err(|_| ToIrError::AllocationFailed { span: Span::DUMMY })?;
        for r in program.qregs() {
            let span = r.span();
            debit(&mut self.entries, 1, span)?;
            let len = narrow(r.size(), span)?;
            let offset = self.out.num_qubits;
            self.out.num_qubits = offset
                .checked_add(len)
                .ok_or(ToIrError::RepresentationOverflow { span })?;
            if self.out.num_qubits > self.options.verify.max_qubits {
                return Err(ToIrError::ResourceLimit {
                    kind: ConversionLimitKind::Qubits,
                    limit: self.options.verify.max_qubits as usize,
                    span,
                });
            }
            let name = self.name(r.name(), span)?;
            push(
                &mut self.out.qregs,
                ir::QubitReg {
                    name,
                    offset,
                    len,
                    span,
                },
                span,
            )?;
            push(&mut self.prefix, self.out.num_qubits, span)?;
        }
        let creg_cap = program.cregs().len().min(self.entries.left);
        self.out
            .vars
            .try_reserve_exact(creg_cap)
            .map_err(|_| ToIrError::AllocationFailed { span: Span::DUMMY })?;
        for r in program.cregs() {
            let span = r.span();
            debit(&mut self.entries, 1, span)?;
            let name = self.name(r.name(), span)?;
            push(
                &mut self.out.vars,
                ir::ClassicalVar {
                    name,
                    ty: ir::ClassicalType::BitReg(narrow(r.size(), span)?),
                    scope: ir::VarScope::Global,
                    io: ir::IoKind::Local,
                    is_const: false,
                    init: None,
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn definitions(&mut self, p: &q::VerifiedProgram) -> Result<()> {
        let trusted = match self.options.recognize_stdlib {
            StdlibRecognition::None => Vec::new(),
            StdlibRecognition::VerifiedQelib1 => recognition::recognize(p, &mut self.work)?,
        };
        // Preserve every user declaration, including unused gates. Only the
        // verified header is eligible for pruning. Resolved gate calls point
        // backwards, so reverse declaration order discovers the full closure.
        let gate_cap = p.gates().len().min(self.work.left);
        self.recipes
            .try_reserve_exact(gate_cap)
            .map_err(|_| ToIrError::AllocationFailed { span: Span::DUMMY })?;
        let mut needed = reserved(gate_cap, Span::DUMMY)?;
        for g in p.gates() {
            let span = g.span();
            debit(&mut self.work, 1, span)?;
            let lib = trusted.get(g.id().index()).copied().flatten();
            let recipe =
                lib.and_then(|lib| Recipe::library(lib, g.name(), self.options.u_convention));
            push(&mut self.recipes, recipe, span)?;
            push(&mut needed, lib.is_none(), span)?;
        }
        if trusted.iter().any(Option::is_some) {
            for op in p.operations() {
                debit(&mut self.work, 1, op.span())?;
                let inner = match op {
                    q::ResolvedOp::If { op, .. } => op.as_ref(),
                    other => other,
                };
                if let q::ResolvedOp::GateCall { gate, params, .. } = inner {
                    let i = gate.index();
                    needed[i] = true;
                    if self.recipes[i].is_some_and(Recipe::requires_finite_argument)
                        && !matches!(params.as_slice(), [arg] if arg.value.is_some())
                    {
                        self.recipes[i] = None;
                    }
                }
            }
            for g in p.gates().iter().rev() {
                let i = g.id().index();
                if needed[i]
                    && self.recipes[i].is_none()
                    && let q::GateKind::User { body, .. } = g.kind()
                {
                    for op in body {
                        debit(&mut self.work, 1, op.span())?;
                        if let q::ResolvedGateOp::GateCall { gate, .. } = op {
                            let called = gate.index();
                            needed[called] = true;
                            if self.recipes[called].is_some_and(Recipe::requires_finite_argument) {
                                self.recipes[called] = None;
                            }
                        }
                    }
                }
            }
        }
        for g in p.gates() {
            let i = g.id().index();
            if !needed[i] || self.recipes[i].is_some() {
                continue;
            }
            let id = ir::GateId::new(narrow(self.out.gates.len(), g.span())?);
            self.recipes[i] = Some(Recipe::new(GateTarget::User(id)));
            let span = g.span();
            debit(&mut self.entries, 1, span)?;
            for n in [g.num_params(), g.num_qubits()] {
                narrow(n, span)?;
                debit(&mut self.entries, n, span)?;
                debit(&mut self.work, n, span)?;
            }
            let name = self.name(g.name(), span)?;
            let mut params = reserved(g.num_params(), span)?;
            let mut qubits = reserved(g.num_qubits(), span)?;
            match g.kind() {
                q::GateKind::User {
                    params: ps,
                    qubits: qs,
                    ..
                }
                | q::GateKind::Opaque {
                    params: ps,
                    qubits: qs,
                } => {
                    for id in ps {
                        push(&mut params, self.name(&id.name, id.span)?, span)?;
                    }
                    for id in qs {
                        push(&mut qubits, self.name(&id.name, id.span)?, span)?;
                    }
                }
                q::GateKind::CustomBuiltin => {
                    for i in 0..g.num_params() {
                        push(&mut params, self.formal_name('p', i, span)?, span)?;
                    }
                    for i in 0..g.num_qubits() {
                        push(&mut qubits, self.formal_name('q', i, span)?, span)?;
                    }
                }
            }
            let kind = if let q::GateKind::User { body, .. } = g.kind() {
                let mut ops = reserved(body.len().min(self.ops.left), span)?;
                for op in body {
                    self.body_op(op, &mut ops)?;
                }
                ir::GateDefKind::Composite { body: ops }
            } else {
                ir::GateDefKind::Opaque
            };
            push(
                &mut self.out.gates,
                ir::GateDef {
                    name,
                    params,
                    qubits,
                    kind,
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn charge_ops(&mut self, n: usize, span: Span) -> Result<()> {
        debit(&mut self.remaining_ops, n, span)?;
        debit(&mut self.ops, n, span)?;
        debit(&mut self.work, n, span)
    }

    // Preflight all scalar calls before allocating lane vectors. The phase
    // correction has one parameter and no targets.
    fn charge_call(
        &mut self,
        recipe: Recipe,
        args: usize,
        targets: usize,
        lanes: usize,
        span: Span,
    ) -> Result<()> {
        if recipe.has_phase() {
            self.charge_ops(lanes, span)?;
            debit(&mut self.operands, lanes, span)?;
        }
        for width in [recipe.param_count(args), targets] {
            let total = width
                .checked_mul(lanes)
                .ok_or(ToIrError::RepresentationOverflow { span })?;
            debit(&mut self.operands, total, span)?;
        }
        Ok(())
    }

    fn body_op(&mut self, op: &q::ResolvedGateOp, body: &mut Vec<ir::GateBodyOp>) -> Result<()> {
        use q::ResolvedGateOp::*;
        let span = op.span();
        self.charge_ops(1, span)?;
        let formal = |id: q::GateQubitId| ir::GateQubitId::new(id.as_u32());
        let (recipe, args, targets) = match op {
            Barrier { targets, .. } => {
                let targets = match targets {
                    q::GateBarrierTargets::AllParams(_) => ir::GateBarrierTargets::AllParams,
                    q::GateBarrierTargets::Explicit(ids) => {
                        ir::GateBarrierTargets::Qubits(unique_bits(
                            &mut self.work,
                            &mut self.barrier_bits,
                            &mut self.operands,
                            &mut self.barrier_seen,
                            ids.iter().copied().map(|id| {
                                let q = formal(id);
                                (q.as_u32(), q)
                            }),
                            span,
                        )?)
                    }
                };
                return push(body, ir::GateBodyOp::Barrier { targets, span }, span);
            }
            UGate {
                theta,
                phi,
                lambda,
                target,
                ..
            } => (
                Recipe::native_u(self.options.u_convention),
                fixed(
                    [
                        Angle::Formal(theta),
                        Angle::Formal(phi),
                        Angle::Formal(lambda),
                    ],
                    span,
                )?,
                fixed([formal(*target)], span)?,
            ),
            CxGate {
                control, target, ..
            } => (
                Recipe::new(GateTarget::Standard(StandardGate::Cx)),
                vec![],
                fixed([formal(*control), formal(*target)], span)?,
            ),
            GateCall {
                gate,
                params,
                qubits,
                ..
            } => {
                debit(&mut self.work, params.len(), span)?;
                debit(&mut self.work, qubits.len(), span)?;
                let recipe = self.recipes[gate.index()].ok_or(ToIrError::InternalInvariant {
                    detail: "missing gate recipe in gate body",
                    span,
                })?;
                self.charge_call(recipe, params.len(), qubits.len(), 1, span)?;
                let mut args = reserved(params.len(), span)?;
                let mut targets = reserved(qubits.len(), span)?;
                for a in params {
                    push(&mut args, Angle::Formal(a), span)?;
                }
                for &id in qubits {
                    push(&mut targets, formal(id), span)?;
                }
                (recipe, args, targets)
            }
        };
        if !matches!(op, GateCall { .. }) {
            self.charge_call(recipe, args.len(), targets.len(), 1, span)?;
        }
        let (recipe, correction, extra) = recipe.split_body_phase();
        let on_control = correction == StandardGate::P;
        self.charge_ops(extra.len(), span)?;
        debit(
            &mut self.operands,
            extra.len() * if on_control { 2 } else { 1 },
            span,
        )?;
        let control = targets.first().copied();
        let (params, phase) = recipe.parameters(self, &args, span)?;
        push(
            body,
            ir::GateBodyOp::GateCall {
                target: recipe.target,
                modifiers: vec![],
                params,
                targets,
                span,
            },
            span,
        )?;
        if let Some(angle) = phase {
            let mut gphase_params = reserved(1, span)?;
            gphase_params.push(angle);
            push(
                body,
                ir::GateBodyOp::GateCall {
                    target: GateTarget::Standard(StandardGate::GPhase),
                    modifiers: vec![],
                    params: gphase_params,
                    targets: vec![],
                    span,
                },
                span,
            )?;
        }
        for term in extra {
            let angle = self.linear(&args, std::slice::from_ref(term), span)?;
            let mut targets = reserved(usize::from(on_control), span)?;
            if on_control {
                targets.push(control.ok_or(ToIrError::InternalInvariant {
                    detail: "missing cu3 control",
                    span,
                })?);
            }
            let mut params = reserved(1, span)?;
            params.push(angle);
            push(
                body,
                ir::GateBodyOp::GateCall {
                    target: GateTarget::Standard(correction),
                    modifiers: vec![],
                    params,
                    targets,
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn emit(&mut self, block: ir::BlockId, op: ir::Op) -> Result<()> {
        let span = op.span();
        push(&mut self.out.blocks[block.index()].ops, op, span)
    }

    fn barrier(
        &mut self,
        p: &q::VerifiedProgram,
        targets: &q::BarrierTargets,
        span: Span,
    ) -> Result<()> {
        self.charge_ops(1, span)?;
        let targets = match targets {
            q::BarrierTargets::DeclaredPrefix(0) => ir::BarrierTargets::Prefix(0),
            q::BarrierTargets::DeclaredPrefix(n) if *n as usize == p.qregs().len() => {
                ir::BarrierTargets::All
            }
            q::BarrierTargets::DeclaredPrefix(n) => {
                ir::BarrierTargets::Prefix(self.prefix[*n as usize])
            }
            q::BarrierTargets::Explicit(refs) => {
                // Count zero-width register references as well as individual lanes.
                debit(&mut self.work, refs.len(), span)?;
                let regs = &self.out.qregs;
                let ids = p.iter_barrier_qubits(targets).map(|bit| {
                    let id = ir::QubitId::new(regs[bit.reg.index()].offset + bit.index as u32);
                    (id.as_u32(), ir::QubitOperand::Static(id))
                });
                ir::BarrierTargets::Qubits(unique_bits(
                    &mut self.work,
                    &mut self.barrier_bits,
                    &mut self.operands,
                    &mut self.barrier_seen,
                    ids,
                    span,
                )?)
            }
        };
        self.emit(self.out.entry, ir::Op::Barrier { targets, span })
    }

    fn condition(&mut self, condition: &q::Condition, span: Span) -> Result<ir::BlockId> {
        self.charge_ops(1, span)?;
        if self.out.blocks.len() >= self.options.verify.max_blocks {
            return Err(ToIrError::ResourceLimit {
                kind: ConversionLimitKind::Blocks,
                limit: self.options.verify.max_blocks,
                span,
            });
        }
        debit(&mut self.operands, 1, span)?; // If condition
        let then_block = ir::BlockId::new(narrow(self.out.blocks.len(), span)?);
        push(&mut self.out.blocks, ir::Block::default(), span)?;
        debit(&mut self.work, condition.value.as_str().len(), span)?;
        let lhs = self.node(ExprNode::Var(
            ir::VarId::new(condition.register.as_u32()),
            span,
        ))?;
        let rhs = self.node(ExprNode::UnsignedInt(
            condition
                .value
                .try_clone()
                .map_err(|_| ToIrError::AllocationFailed { span })?,
            span,
        ))?;
        let condition = self.node(ExprNode::Binary {
            op: ir::BinaryOp::Eq,
            lhs,
            rhs,
            span,
        })?;
        self.emit(
            self.out.entry,
            ir::Op::If {
                condition,
                then_block,
                else_block: None,
                span,
            },
        )?;
        Ok(then_block)
    }

    fn operation(&mut self, p: &q::VerifiedProgram, op: &q::ResolvedOp) -> Result<()> {
        use q::ResolvedOp::*;
        debit(&mut self.work, 1, op.span())?;
        if let Barrier { targets, span } = op {
            return self.barrier(p, targets, *span);
        }
        let inner = if let If { op, .. } = op {
            op.as_ref()
        } else {
            op
        };
        let span = inner.span();
        if let GateCall { qubits, .. } = inner {
            debit(&mut self.work, qubits.len(), span)?;
        }
        // Use the frontend's broadcast shape and shared guard. Calling next()
        // would recursively clone every ConstAngle tree for each scalar lane.
        let group = p.iter_expanded(op);
        let lanes = group.ops.len();
        let block = match group.condition {
            Some(c) => self.condition(c, op.span())?,
            None => self.out.entry,
        };
        self.charge_ops(lanes, span)?;
        match inner {
            UGate {
                theta,
                phi,
                lambda,
                target,
                ..
            } => self.apply(
                block,
                lanes,
                Recipe::native_u(self.options.u_convention),
                &[
                    Angle::Constant(theta),
                    Angle::Constant(phi),
                    Angle::Constant(lambda),
                ],
                &[*target],
                span,
            ),
            CxGate {
                control, target, ..
            } => self.apply(
                block,
                lanes,
                Recipe::new(GateTarget::Standard(StandardGate::Cx)),
                &[],
                &[*control, *target],
                span,
            ),
            GateCall {
                gate,
                params,
                qubits,
                ..
            } => {
                debit(&mut self.work, params.len(), span)?;
                let mut args = reserved(params.len(), span)?;
                for c in params {
                    push(&mut args, Angle::Constant(c), span)?;
                }
                self.apply(
                    block,
                    lanes,
                    self.recipes[gate.index()].ok_or(ToIrError::InternalInvariant {
                        detail: "missing gate recipe in top-level call",
                        span,
                    })?,
                    &args,
                    qubits,
                    span,
                )
            }
            Measure { qubit, clbit, .. } => {
                debit(&mut self.operands, lanes, span)?;
                debit(&mut self.operands, lanes, span)?;
                self.out.blocks[block.index()]
                    .ops
                    .try_reserve(lanes)
                    .map_err(|_| ToIrError::AllocationFailed { span })?;
                for i in 0..lanes {
                    let qubit = self.lane(*qubit, i);
                    let (reg, index) = match clbit {
                        q::ClbitRef::Register(reg) => (*reg, i),
                        q::ClbitRef::Bit(bit) => (bit.reg, bit.index),
                    };
                    let target = ir::AssignTarget::Clbit(ir::ClbitRef {
                        var: ir::VarId::new(reg.as_u32()),
                        index: narrow(index, span)?,
                    });
                    self.emit(
                        block,
                        ir::Op::Measure {
                            qubit,
                            target: Some(target),
                            span,
                        },
                    )?;
                }
                Ok(())
            }
            Reset { target, .. } => {
                debit(&mut self.operands, lanes, span)?;
                self.out.blocks[block.index()]
                    .ops
                    .try_reserve(lanes)
                    .map_err(|_| ToIrError::AllocationFailed { span })?;
                for i in 0..lanes {
                    self.emit(
                        block,
                        ir::Op::Reset {
                            qubit: self.lane(*target, i),
                            span,
                        },
                    )?;
                }
                Ok(())
            }
            // VerifiedProgram excludes nested conditions and guarded barriers.
            If { .. } | Barrier { .. } => Err(ToIrError::InternalInvariant {
                detail: "unexpected nested if or guarded barrier in VerifiedProgram",
                span,
            }),
        }
    }

    fn lane(&self, qref: q::QubitRef, index: usize) -> ir::QubitOperand {
        static_bit(
            &self.out.qregs,
            match qref {
                q::QubitRef::Register(reg) => q::Qubit { reg, index },
                q::QubitRef::Bit(bit) => bit,
            },
        )
    }

    fn apply(
        &mut self,
        block: ir::BlockId,
        lanes: usize,
        recipe: Recipe,
        args: &[Angle<'_>],
        qubits: &[q::QubitRef],
        span: Span,
    ) -> Result<()> {
        // Check even unused parameters and calls broadcasting to zero lanes.
        for arg in args {
            if let Angle::Constant(c) = arg
                && c.value.is_none()
                && !self.options.verify.allow_non_finite_const
            {
                return Err(ToIrError::NonFiniteConstant { span: c.span });
            }
        }
        self.charge_call(recipe, args.len(), qubits.len(), lanes, span)?;
        for n in [args.len(), qubits.len()] {
            debit(
                &mut self.work,
                n.checked_mul(lanes)
                    .ok_or(ToIrError::RepresentationOverflow { span })?,
                span,
            )?;
        }
        let emit_count = if recipe.has_phase() {
            lanes
                .checked_mul(2)
                .ok_or(ToIrError::RepresentationOverflow { span })?
        } else {
            lanes
        };
        self.out.blocks[block.index()]
            .ops
            .try_reserve(emit_count)
            .map_err(|_| ToIrError::AllocationFailed { span })?;
        for i in 0..lanes {
            let mut targets = reserved(qubits.len(), span)?;
            for &q in qubits {
                targets.push(self.lane(q, i));
            }
            let (params, phase) = recipe.parameters(self, args, span)?;
            self.emit(
                block,
                ir::Op::GateCall {
                    target: recipe.target,
                    modifiers: vec![],
                    params,
                    targets,
                    span,
                },
            )?;
            if let Some(angle) = phase {
                let mut gphase_params = reserved(1, span)?;
                gphase_params.push(angle);
                self.emit(
                    block,
                    ir::Op::GateCall {
                        target: GateTarget::Standard(StandardGate::GPhase),
                        modifiers: vec![],
                        params: gphase_params,
                        targets: vec![],
                        span,
                    },
                )?;
            }
        }
        Ok(())
    }
}

// The frontend verified each index and the register pass checked the full
// range, so every valid lane fits in the global u32 pool.
fn static_bit(regs: &[ir::QubitReg], bit: q::Qubit) -> ir::QubitOperand {
    ir::QubitOperand::Static(ir::QubitId::new(
        regs[bit.reg.index()].offset + bit.index as u32,
    ))
}

fn unique_bits<T: Copy>(
    work: &mut Budget,
    barrier_bits: &mut Budget,
    operands: &mut Budget,
    seen: &mut HashSet<u32>,
    items: impl Iterator<Item = (u32, T)>,
    span: Span,
) -> Result<Vec<T>> {
    const SMALL: usize = 8;
    let mut unique = Vec::new();
    let mut small_keys = [0u32; SMALL];
    let mut using_seen = false;
    for (key, item) in items {
        debit(work, 1, span)?;
        // Avoid touching a hash table for short barriers; reuse caller scratch for wide ones.
        if !using_seen && unique.len() < SMALL {
            if small_keys[..unique.len()].contains(&key) {
                continue;
            }
            small_keys[unique.len()] = key;
        } else {
            if !using_seen {
                seen.clear();
                seen.try_reserve(SMALL)
                    .map_err(|_| ToIrError::AllocationFailed { span })?;
                seen.extend(small_keys);
                using_seen = true;
            }
            seen.try_reserve(1)
                .map_err(|_| ToIrError::AllocationFailed { span })?;
            if !seen.insert(key) {
                continue;
            }
        }
        debit(barrier_bits, 1, span)?;
        debit(operands, 1, span)?;
        push(&mut unique, item, span)?;
    }
    Ok(unique)
}
