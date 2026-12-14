//! Lifting of verified IR circuits back into canonical OpenQASM 2.0 ASTs.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fmt;

use crate as q;
use qasmkit_common::{Diagnostic, Span, Version};
use qasmkit_ir::{
    self as ir, AssignTarget, BarrierTargets, ClassicalType, ExprId, ExprNode, GateBarrierTargets,
    GateBodyOp, GateDefKind, GateTarget, IoKind, IrCapabilities, Op, Param, QubitId, QubitOperand,
    StandardGate, VarId, VarScope, VerifiedIr,
};

use super::lift_phase::{PhaseScope, ResidualSpec, standard_gate_residual_phase};
use super::synth::synthesize_standard_gate;
use super::{Budget, ConversionLimitKind, UGateConvention};

/// Configuration for lifting a verified IR circuit into an OpenQASM 2.0 [`q::Program`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FromIrOptions {
    /// Convention used to interpret emitted primitive `U` gates (default [`UGateConvention::Qiskit`]).
    pub u_convention: UGateConvention,
    /// Explicitly opt into dropping unrepresentable uncontrolled global phase
    /// (default `false`). When enabled, every dropped global phase location is
    /// recorded in [`FromIrOutput::phase_losses`]; exported `gate` declarations
    /// with dropped global phase are not guaranteed to be safely controllable.
    pub drop_uncontrolled_gphase: bool,
    /// Emit self-contained `gate` definitions for referenced [`StandardGate`]s
    /// other than `U` and `Cx` so the output requires no `include "qelib1.inc";`
    /// (default `true`).
    pub synthesize_standard_gate_defs: bool,
    /// Maximum total emitted top-level and gate-body statements (default `1_000_000`).
    pub max_statements: usize,
    /// Maximum cumulative lifting work, including register scans, expression copies,
    /// and each byte copied from identifiers and condition values
    /// (default `10_000_000`).
    pub max_work: usize,
    /// Maximum cumulative qubits expanded when lifting unaligned `BarrierTargets::Prefix(k)`
    /// or explicit barrier target lists (default `1_000_000`).
    pub max_barrier_qubits: usize,
}

impl Default for FromIrOptions {
    fn default() -> Self {
        Self {
            u_convention: UGateConvention::default(),
            drop_uncontrolled_gphase: false,
            synthesize_standard_gate_defs: true,
            max_statements: 1_000_000,
            max_work: 10_000_000,
            max_barrier_qubits: 1_000_000,
        }
    }
}

/// Recorded location where an uncontrolled global phase was dropped under
/// [`FromIrOptions::drop_uncontrolled_gphase`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhaseLoss {
    /// Source span of the first IR operation contributing to the dropped global phase.
    pub span: Span,
    /// Short human-readable explanation of where the phase was dropped.
    pub reason: &'static str,
}

/// Output of lifting a verified IR circuit into an OpenQASM 2.0 [`q::Program`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FromIrOutput {
    /// Lifted OpenQASM 2.0 AST (ready for [`q::emit_program`] or [`q::analyze_program`]).
    pub program: q::Program,
    /// Locations where uncontrolled global phase was explicitly dropped.
    /// Always empty when [`FromIrOptions::drop_uncontrolled_gphase`] is `false`.
    pub phase_losses: Vec<PhaseLoss>,
}

impl FromIrOutput {
    /// Consumes this output and returns the lifted [`q::Program`].
    pub fn into_program(self) -> q::Program {
        self.program
    }

    /// Returns `true` if any uncontrolled global phase was dropped during lifting.
    pub fn has_phase_loss(&self) -> bool {
        !self.phase_losses.is_empty()
    }

    /// Converts all recorded [`PhaseLoss`] entries into warning diagnostics (`LQ2W001`).
    pub fn phase_loss_diagnostics(&self) -> Vec<Diagnostic> {
        self.phase_losses
            .iter()
            .map(|loss| {
                Diagnostic::warning(loss.reason)
                    .with_code("LQ2W001")
                    .with_primary_label(loss.span, loss.reason)
            })
            .collect()
    }
}

/// Error returned when a verified IR circuit cannot be lifted to OpenQASM 2.0.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromIrError {
    /// An IR capability, type, operator, modifier, or construct has no OpenQASM 2.0 equivalent.
    UnsupportedFeature {
        /// Short identifier of the unsupported IR feature.
        feature: &'static str,
        /// Source span of the offending construct.
        span: Span,
    },
    /// A non-zero uncontrolled global phase remains while
    /// [`FromIrOptions::drop_uncontrolled_gphase`] is `false`.
    UnrepresentableGlobalPhase {
        /// Source span of the first operation contributing to the unrepresentable phase.
        span: Span,
    },
    /// A referenced logical qubit is not covered by any declared [`ir::QubitReg`].
    UncoveredQubit {
        /// Uncovered logical qubit handle.
        qubit: QubitId,
        /// Source span of the operation referencing `qubit`.
        span: Span,
    },
    /// A declaration or formal parameter name is not a valid OpenQASM 2.0 identifier.
    InvalidIdentifier {
        /// Offending identifier text.
        name: String,
        /// Source span of the declaration.
        span: Span,
    },
    /// Two exported symbols collide in the single global OpenQASM 2.0 namespace.
    NameConflict {
        /// Conflicting identifier name.
        name: String,
        /// Source span of the conflicting declaration or call.
        span: Span,
        /// Source span of the earlier declaration claiming `name`, if known.
        previous: Option<Span>,
    },
    /// A multi-operation `Op::If` writes to its condition register before later operations
    /// and cannot be losslessly folded back into a single broadcast statement.
    UnsupportedMultiOpIf {
        /// Source span of the `Op::If` statement.
        span: Span,
    },
    /// A non-finite numeric constant cannot be written in OpenQASM 2.0 syntax.
    NonFiniteConstant {
        /// Source span of the offending constant.
        span: Span,
    },
    /// A configured lifting budget was exceeded.
    ResourceLimit {
        /// Budget that ran out.
        kind: ConversionLimitKind,
        /// Configured maximum.
        limit: usize,
        /// Source span where the budget was exhausted.
        span: Span,
    },
    /// Fallible allocation failed.
    AllocationFailed {
        /// Source span of the allocation.
        span: Span,
    },
    /// A verified IR invariant was unexpectedly violated during lifting.
    InternalInvariant {
        /// Short description of the violated invariant.
        detail: &'static str,
        /// Source span of the unexpected state.
        span: Span,
    },
}

impl fmt::Display for FromIrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFeature { feature, .. } => {
                write!(f, "IR feature `{feature}` cannot be lifted to OpenQASM 2.0")
            }
            Self::UnrepresentableGlobalPhase { .. } => {
                f.write_str("uncontrolled global phase cannot be represented in OpenQASM 2.0")
            }
            Self::UncoveredQubit { qubit, .. } => write!(
                f,
                "logical qubit {} is not covered by any declared qreg",
                qubit.as_u32()
            ),
            Self::InvalidIdentifier { name, .. } => {
                write!(f, "invalid OpenQASM 2.0 identifier `{name}`")
            }
            Self::NameConflict { name, .. } => {
                write!(f, "global OpenQASM 2.0 namespace collision on `{name}`")
            }
            Self::UnsupportedMultiOpIf { .. } => f.write_str(
                "multi-operation `if` modifies its condition register and cannot be folded into a single OpenQASM 2.0 broadcast",
            ),
            Self::NonFiniteConstant { .. } => {
                f.write_str("non-finite constant cannot be represented in OpenQASM 2.0")
            }
            Self::ResourceLimit { kind, limit, .. } => {
                write!(f, "QASM 2 lifting {kind:?} limit exceeded (maximum {limit})")
            }
            Self::AllocationFailed { .. } => f.write_str("QASM 2 lifting allocation failed"),
            Self::InternalInvariant { detail, .. } => {
                write!(f, "QASM 2 lifting invariant violated: {detail}")
            }
        }
    }
}

impl std::error::Error for FromIrError {}

impl FromIrError {
    /// Converts this error into renderable source diagnostics (`LQ2101`–`LQ2110`).
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        let (code, span, secondary) = match self {
            Self::UnsupportedFeature { span, .. } => ("LQ2101", *span, None),
            Self::UnrepresentableGlobalPhase { span } => ("LQ2102", *span, None),
            Self::UncoveredQubit { span, .. } => ("LQ2103", *span, None),
            Self::InvalidIdentifier { span, .. } => ("LQ2104", *span, None),
            Self::NameConflict { span, previous, .. } => (
                "LQ2105",
                *span,
                previous.map(|p| (p, "first declared here")),
            ),
            Self::UnsupportedMultiOpIf { span } => ("LQ2106", *span, None),
            Self::NonFiniteConstant { span } => ("LQ2107", *span, None),
            Self::ResourceLimit { span, .. } => ("LQ2108", *span, None),
            Self::AllocationFailed { span } => ("LQ2109", *span, None),
            Self::InternalInvariant { span, .. } => ("LQ2110", *span, None),
        };
        let msg = self.to_string();
        let mut diag = Diagnostic::error(msg.clone())
            .with_code(code)
            .with_primary_label(span, msg);
        if let Some((sec_span, label)) = secondary {
            diag = diag.with_secondary_label(sec_span, label);
        }
        vec![diag]
    }
}

pub(super) type LiftResult<T> = std::result::Result<T, FromIrError>;

pub(super) fn debit(budget: &mut Budget, n: usize, span: Span) -> LiftResult<()> {
    budget.left = budget
        .left
        .checked_sub(n)
        .ok_or(FromIrError::ResourceLimit {
            kind: budget.kind,
            limit: budget.limit,
            span,
        })?;
    Ok(())
}

// A single register name can be repeated once per bit after broadcast.
pub(super) fn copy_text(work: &mut Budget, text: &str, span: Span) -> LiftResult<String> {
    debit(work, text.len(), span)?;
    let mut owned = String::new();
    owned
        .try_reserve_exact(text.len())
        .map_err(|_| FromIrError::AllocationFailed { span })?;
    owned.push_str(text);
    Ok(owned)
}

pub(super) fn ident(work: &mut Budget, name: &str, span: Span) -> LiftResult<q::Ident> {
    Ok(q::Ident::new(copy_text(work, name, span)?, span))
}

pub(super) fn push<T>(v: &mut Vec<T>, value: T, span: Span) -> LiftResult<()> {
    v.try_reserve(1)
        .map_err(|_| FromIrError::AllocationFailed { span })?;
    v.push(value);
    Ok(())
}

pub(super) fn reserved<T>(n: usize, span: Span) -> LiftResult<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n)
        .map_err(|_| FromIrError::AllocationFailed { span })?;
    Ok(v)
}

#[derive(Copy, Clone)]
struct RegInterval {
    offset: u32,
    end: u32,
    reg_idx: usize,
}

struct Lifter<'a> {
    ir: &'a VerifiedIr,
    options: &'a FromIrOptions,
    sorted_qregs: Vec<RegInterval>,
    std_gate_names: HashMap<StandardGate, String>,
    statements: Budget,
    work: Budget,
    barrier_bits: Budget,
    phase_losses: Vec<PhaseLoss>,
}

/// Lifts a verified IR circuit into an OpenQASM 2.0 [`q::Program`].
///
/// The resulting program carries an explicit `OPENQASM 2.0;` version header and,
/// when non-empty, can be serialized directly with [`q::emit_program`] and
/// re-analyzed with [`q::analyze_with_options`]. Use the same [`UGateConvention`]
/// for both conversions. Constant phase residuals within `1e-12` radians of
/// a multiple of 2π are treated as zero. Symbolic coefficients must cancel
/// exactly within one scope. Algebraically equivalent formulas with different
/// floating-point evaluation orders may be rejected.
///
/// Closed integer subexpressions are evaluated before emission so integer
/// division and promotion retain their IR meaning. Work includes copied names
/// and decimal digits. Allocation errors cover fallible reservations, not
/// every allocation made by the standard library.
///
/// # Errors
///
/// Returns [`FromIrError`] for unsupported constructs, invalid or conflicting
/// names, exhausted budgets, or allocation failures. An unrepresentable phase
/// is an error unless [`FromIrOptions::drop_uncontrolled_gphase`] is enabled.
/// In that case inspect [`FromIrOutput::phase_losses`] before reusing a gate.
///
/// # Example
///
/// ```
/// use qasmkit_qasm2::{FromIrOptions, ToIrOptions, from_ir, to_ir};
/// use qasmkit_qasm2 as qasm2;
///
/// let src = r#"
/// OPENQASM 2.0;
/// include "qelib1.inc";
/// qreg q[2];
/// creg c[2];
/// h q[0];
/// cx q[0], q[1];
/// if (c == 0) measure q -> c;
/// "#;
/// let verified = qasm2::analyze("bell.qasm", src).into_verified().unwrap();
/// let ir = to_ir(&verified, &ToIrOptions::default()).unwrap();
/// let lifted = from_ir(&ir, &FromIrOptions::default()).unwrap();
/// let text = qasm2::emit(&lifted.into_program()).unwrap();
/// assert!(text.contains("if (c == 0) measure q -> c;"));
/// ```
pub fn from_ir(ir: &VerifiedIr, options: &FromIrOptions) -> LiftResult<FromIrOutput> {
    if ir.capabilities().contains(IrCapabilities::HARDWARE_QUBITS)
        || ir.hardware_qubits().iter().any(Option::is_some)
    {
        return Err(FromIrError::UnsupportedFeature {
            feature: "hardware_qubits",
            span: Span::DUMMY,
        });
    }

    let mut lifter = Lifter {
        ir,
        options,
        sorted_qregs: Vec::new(),
        std_gate_names: HashMap::new(),
        statements: Budget::new(ConversionLimitKind::Statements, options.max_statements),
        work: Budget::new(ConversionLimitKind::Work, options.max_work),
        barrier_bits: Budget::new(
            ConversionLimitKind::BarrierQubits,
            options.max_barrier_qubits,
        ),
        phase_losses: Vec::new(),
    };

    let program = lifter.run()?;
    Ok(FromIrOutput {
        program,
        phase_losses: lifter.phase_losses,
    })
}

impl<'a> Lifter<'a> {
    fn run(&mut self) -> LiftResult<q::Program> {
        let global_names = self.validate_declarations()?;
        let gate_order = self.topo_sort_gates()?;
        let referenced_std = self.collect_referenced_standard_gates(&global_names)?;

        let mut stmts = Vec::new();

        // 1. Synthesized standard gate definitions (self-contained in U and CX).
        if self.options.synthesize_standard_gate_defs {
            for (i, slot) in referenced_std.iter().enumerate() {
                let Some(&span) = slot.as_ref() else {
                    continue;
                };
                let std_gate = StandardGate::ALL[i];
                if let Some(mut decl) = synthesize_standard_gate(
                    std_gate,
                    self.options.u_convention,
                    &mut self.work,
                    span,
                )? {
                    if let Some(alias) = self.std_gate_names.get(&std_gate) {
                        decl.name = ident(&mut self.work, alias, span)?;
                    }
                    let cost = 1usize.saturating_add(decl.body.len());
                    debit(&mut self.statements, cost, span)?;
                    debit(&mut self.work, cost, span)?;
                    push(&mut stmts, q::Stmt::Gate(decl), span)?;
                }
            }
        }

        // 2. Quantum register declarations in global offset order so re-lowering
        //    preserves global qubit indices.
        for interval in &self.sorted_qregs {
            let reg = &self.ir.qregs()[interval.reg_idx];
            debit(&mut self.statements, 1, reg.span)?;
            debit(&mut self.work, 1, reg.span)?;
            push(
                &mut stmts,
                q::Stmt::QReg {
                    name: ident(&mut self.work, &reg.name, reg.span)?,
                    size: q::IntLiteral::new(reg.len.to_string(), reg.span),
                    span: reg.span,
                },
                reg.span,
            )?;
        }

        // 3. Classical register declarations.
        for var in self.ir.vars() {
            let ClassicalType::BitReg(width) = var.ty else {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "scalar_bit",
                    span: var.span,
                });
            };
            debit(&mut self.statements, 1, var.span)?;
            debit(&mut self.work, 1, var.span)?;
            push(
                &mut stmts,
                q::Stmt::CReg {
                    name: ident(&mut self.work, &var.name, var.span)?,
                    size: q::IntLiteral::new(width.to_string(), var.span),
                    span: var.span,
                },
                var.span,
            )?;
        }

        // 4. User gate / opaque declarations in topological declare-before-use order.
        for gate_idx in gate_order {
            let stmt = self.lift_gate_def(gate_idx)?;
            let span = stmt.span();
            push(&mut stmts, stmt, span)?;
        }

        // 5. Entry block operations with their own global phase scope.
        let Some(entry_block) = self.ir.block(self.ir.entry()) else {
            return Err(FromIrError::InternalInvariant {
                detail: "verified IR missing entry block",
                span: Span::DUMMY,
            });
        };
        let mut entry_phase = PhaseScope::default();
        for op in &entry_block.ops {
            debit(&mut self.work, 1, op.span())?;
            self.lift_top_op(op, &mut entry_phase, &mut stmts)?;
        }
        self.finish_phase_scope(
            &entry_phase,
            "dropped uncontrolled global phase in entry block",
        )?;

        // Ensure 0..num_qubits has no uncovered gaps or trailing bare qubits that
        // would silently compact widths or shift global indices on re-lowering.
        let mut cursor = 0u32;
        for interval in &self.sorted_qregs {
            if interval.offset > cursor {
                return Err(FromIrError::UncoveredQubit {
                    qubit: QubitId::new(cursor),
                    span: Span::DUMMY,
                });
            }
            cursor = interval.end;
        }
        if cursor < self.ir.num_qubits() {
            return Err(FromIrError::UncoveredQubit {
                qubit: QubitId::new(cursor),
                span: Span::DUMMY,
            });
        }

        Ok(q::Program::new(
            Some(q::VersionHeader {
                raw: "2.0".to_owned(),
                version: Some(Version::new(2, 0)),
                span: Span::DUMMY,
            }),
            stmts,
            Span::DUMMY,
        ))
    }

    fn validate_declarations(&mut self) -> LiftResult<HashMap<&'a str, Span>> {
        let mut names: HashMap<&'a str, Span> = HashMap::new();
        let total = self
            .ir
            .qregs()
            .len()
            .saturating_add(self.ir.vars().len())
            .saturating_add(self.ir.gates().len());
        names
            .try_reserve(total.min(self.work.left))
            .map_err(|_| FromIrError::AllocationFailed { span: Span::DUMMY })?;

        let mut claim = |name: &'a str, span: Span, work: &mut Budget| -> LiftResult<()> {
            debit(work, name.len().saturating_add(1), span)?;
            if !q::is_valid_ident(name) {
                return Err(FromIrError::InvalidIdentifier {
                    name: copy_text(work, name, span)?,
                    span,
                });
            }
            if let Some(&prev) = names.get(name) {
                return Err(FromIrError::NameConflict {
                    name: copy_text(work, name, span)?,
                    span,
                    previous: Some(prev),
                });
            }
            names
                .try_reserve(1)
                .map_err(|_| FromIrError::AllocationFailed { span })?;
            names.insert(name, span);
            Ok(())
        };

        self.sorted_qregs
            .try_reserve(self.ir.qregs().len().min(self.work.left))
            .map_err(|_| FromIrError::AllocationFailed { span: Span::DUMMY })?;
        for (idx, reg) in self.ir.qregs().iter().enumerate() {
            claim(&reg.name, reg.span, &mut self.work)?;
            let end = reg
                .offset
                .checked_add(reg.len)
                .ok_or(FromIrError::InternalInvariant {
                    detail: "verified qreg interval overflow",
                    span: reg.span,
                })?;
            push(
                &mut self.sorted_qregs,
                RegInterval {
                    offset: reg.offset,
                    end,
                    reg_idx: idx,
                },
                reg.span,
            )?;
        }
        // Preserve declaration order for consecutive zero-width registers while
        // placing them before a non-empty register at the same offset. This
        // keeps `resolve_qubit`'s partition lookup pointing at the non-empty
        // interval and emits all declarations, including `qreg z[0]`.
        self.sorted_qregs
            .sort_unstable_by_key(|r| (r.offset, r.end, r.reg_idx));

        for var in self.ir.vars() {
            if var.scope != VarScope::Global {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "non_global_var",
                    span: var.span,
                });
            }
            if var.io != IoKind::Local {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "io_var",
                    span: var.span,
                });
            }
            if var.is_const {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "const_var",
                    span: var.span,
                });
            }
            if var.init.is_some() {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "var_initializer",
                    span: var.span,
                });
            }
            if !matches!(var.ty, ClassicalType::BitReg(_)) {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "scalar_bit",
                    span: var.span,
                });
            }
            claim(&var.name, var.span, &mut self.work)?;
        }

        for gate in self.ir.gates() {
            claim(&gate.name, gate.span, &mut self.work)?;
            for formal in gate.params.iter().chain(&gate.qubits) {
                debit(&mut self.work, formal.len().saturating_add(1), gate.span)?;
                if !q::is_valid_ident(formal) {
                    return Err(FromIrError::InvalidIdentifier {
                        name: copy_text(&mut self.work, formal, gate.span)?,
                        span: gate.span,
                    });
                }
            }
        }

        Ok(names)
    }

    /// Topologically sorts `ir.gates()` so callees always precede callers,
    /// preserving original declaration order whenever valid.
    fn topo_sort_gates(&mut self) -> LiftResult<Vec<usize>> {
        let n = self.ir.gates().len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut remaining = reserved(n, Span::DUMMY)?;
        remaining.resize(n, 0usize);
        let mut callers: Vec<Vec<usize>> = reserved(n, Span::DUMMY)?;
        for _ in 0..n {
            callers.push(Vec::new());
        }

        for (caller_idx, gate) in self.ir.gates().iter().enumerate() {
            debit(&mut self.work, 1, gate.span)?;
            let GateDefKind::Composite { body } = &gate.kind else {
                continue;
            };
            for op in body {
                debit(&mut self.work, 1, op.span())?;
                if let GateBodyOp::GateCall {
                    target: GateTarget::User(callee),
                    ..
                } = op
                {
                    let c = callee.index();
                    if c >= n {
                        return Err(FromIrError::InternalInvariant {
                            detail: "out-of-range user gate callee",
                            span: op.span(),
                        });
                    }
                    remaining[caller_idx] += 1;
                    push(&mut callers[c], caller_idx, op.span())?;
                }
            }
        }

        let mut ready: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
        ready
            .try_reserve(n)
            .map_err(|_| FromIrError::AllocationFailed { span: Span::DUMMY })?;
        for (i, &deg) in remaining.iter().enumerate() {
            if deg == 0 {
                ready.push(Reverse(i));
            }
        }

        let mut order = reserved(n, Span::DUMMY)?;
        while let Some(Reverse(i)) = ready.pop() {
            order.push(i);
            for &caller in &callers[i] {
                remaining[caller] -= 1;
                if remaining[caller] == 0 {
                    ready.push(Reverse(caller));
                }
            }
        }

        if order.len() != n {
            return Err(FromIrError::InternalInvariant {
                detail: "verified IR gate graph contains a cycle",
                span: Span::DUMMY,
            });
        }
        Ok(order)
    }

    fn collect_referenced_standard_gates(
        &mut self,
        global_names: &HashMap<&'a str, Span>,
    ) -> LiftResult<[Option<Span>; StandardGate::ALL.len()]> {
        let mut refs = [None; StandardGate::ALL.len()];
        let mut record = |target: GateTarget, span: Span| {
            if let GateTarget::Standard(g) = target
                && !matches!(g, StandardGate::GPhase | StandardGate::U | StandardGate::Cx)
            {
                let slot = &mut refs[g as usize];
                if slot.is_none() {
                    *slot = Some(span);
                }
            }
        };

        for gate in self.ir.gates() {
            if let GateDefKind::Composite { body } = &gate.kind {
                for op in body {
                    debit(&mut self.work, 1, op.span())?;
                    if let GateBodyOp::GateCall { target, span, .. } = op {
                        record(*target, *span);
                    }
                }
            }
        }

        let mut blocks = Vec::new();
        push(&mut blocks, self.ir.entry(), Span::DUMMY)?;
        while let Some(block_id) = blocks.pop() {
            let Some(block) = self.ir.block(block_id) else {
                return Err(FromIrError::InternalInvariant {
                    detail: "verified IR missing block",
                    span: Span::DUMMY,
                });
            };
            for op in &block.ops {
                debit(&mut self.work, 1, op.span())?;
                match op {
                    Op::GateCall { target, span, .. } => record(*target, *span),
                    Op::If { .. } => {
                        for child in op.child_blocks().rev() {
                            push(&mut blocks, child, op.span())?;
                        }
                    }
                    _ => {}
                }
            }
        }

        let mut allocated: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (i, slot) in refs.iter().enumerate() {
            let Some(&span) = slot.as_ref() else {
                continue;
            };
            let std_gate = StandardGate::ALL[i];
            let name = std_gate.canonical_name();
            debug_assert!(q::is_valid_ident(name));
            if let Some(&prev) = global_names.get(name) {
                if !self.options.synthesize_standard_gate_defs {
                    return Err(FromIrError::NameConflict {
                        name: copy_text(&mut self.work, name, span)?,
                        span,
                        previous: Some(prev),
                    });
                }
                let mut suffix = 0usize;
                let alias = loop {
                    let candidate = if suffix == 0 {
                        format!("qasmkit_{name}")
                    } else {
                        format!("qasmkit_{name}_{suffix}")
                    };
                    debit(&mut self.work, candidate.len().saturating_add(1), span)?;
                    if !global_names.contains_key(candidate.as_str())
                        && !allocated.contains(candidate.as_str())
                    {
                        break candidate;
                    }
                    suffix = suffix
                        .checked_add(1)
                        .ok_or(FromIrError::InternalInvariant {
                            detail: "synthesized gate name suffix overflow",
                            span,
                        })?;
                };
                allocated
                    .try_reserve(1)
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                allocated.insert(alias.clone());
                self.std_gate_names
                    .try_reserve(1)
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                self.std_gate_names.insert(std_gate, alias);
            }
        }

        Ok(refs)
    }

    fn resolve_qubit(&self, qubit: QubitId, span: Span) -> LiftResult<(usize, u32)> {
        let raw = qubit.as_u32();
        let pos = self.sorted_qregs.partition_point(|r| r.offset <= raw);
        if pos > 0 {
            let interval = self.sorted_qregs[pos - 1];
            if raw < interval.end {
                return Ok((interval.reg_idx, raw - interval.offset));
            }
        }
        Err(FromIrError::UncoveredQubit { qubit, span })
    }

    fn qubit_arg(&mut self, operand: QubitOperand, span: Span) -> LiftResult<q::Argument> {
        let QubitOperand::Static(id) = operand else {
            return Err(FromIrError::UnsupportedFeature {
                feature: "dynamic_qubit",
                span,
            });
        };
        let (reg_idx, bit_idx) = self.resolve_qubit(id, span)?;
        let reg = &self.ir.qregs()[reg_idx];
        Ok(q::Argument::Indexed {
            name: ident(&mut self.work, &reg.name, span)?,
            index: q::IntLiteral::new(bit_idx.to_string(), span),
            span,
        })
    }

    fn clbit_arg(&mut self, clbit: ir::ClbitRef, span: Span) -> LiftResult<q::Argument> {
        let Some(var) = self.ir.var(clbit.var) else {
            return Err(FromIrError::InternalInvariant {
                detail: "verified IR missing classical variable",
                span,
            });
        };
        Ok(q::Argument::Indexed {
            name: ident(&mut self.work, &var.name, span)?,
            index: q::IntLiteral::new(clbit.index.to_string(), span),
            span,
        })
    }

    fn finish_phase_scope(&mut self, scope: &PhaseScope, reason: &'static str) -> LiftResult<()> {
        let Some(span) = scope.residual_span() else {
            return Ok(());
        };
        if self.options.drop_uncontrolled_gphase {
            push(&mut self.phase_losses, PhaseLoss { span, reason }, span)?;
            Ok(())
        } else {
            Err(FromIrError::UnrepresentableGlobalPhase { span })
        }
    }

    fn record_standard_residual(
        &mut self,
        gate: StandardGate,
        params: &[Param],
        phase: &mut PhaseScope,
        span: Span,
    ) -> LiftResult<()> {
        match standard_gate_residual_phase(gate, self.options.u_convention) {
            ResidualSpec::Zero => Ok(()),
            ResidualSpec::Fixed(val) => phase.add_fixed(val, span),
            ResidualSpec::Linear(terms) => {
                for &(idx, coeff) in terms {
                    let Some(&param) = params.get(idx) else {
                        return Err(FromIrError::InternalInvariant {
                            detail: "missing standard gate parameter for phase residual",
                            span,
                        });
                    };
                    phase.add_scaled_param(self.ir, coeff, param, span, &mut self.work)?;
                }
                Ok(())
            }
        }
    }

    fn lift_gate_def(&mut self, gate_idx: usize) -> LiftResult<q::Stmt> {
        let gate = &self.ir.gates()[gate_idx];
        let span = gate.span;
        debit(&mut self.statements, 1, span)?;
        debit(&mut self.work, 1, span)?;

        let mut params = reserved(gate.params.len(), span)?;
        for p in &gate.params {
            params.push(ident(&mut self.work, p, span)?);
        }
        let mut qubits = reserved(gate.qubits.len(), span)?;
        for qname in &gate.qubits {
            qubits.push(ident(&mut self.work, qname, span)?);
        }
        let has_param_parens = !params.is_empty();

        match &gate.kind {
            GateDefKind::Opaque => Ok(q::Stmt::Opaque(q::OpaqueDecl {
                name: ident(&mut self.work, &gate.name, span)?,
                params,
                has_param_parens,
                qubits,
                span,
            })),
            GateDefKind::Composite { body } => {
                let mut gate_phase = PhaseScope::default();
                let mut lifted_body = reserved(body.len().min(self.statements.left), span)?;

                for op in body {
                    debit(&mut self.work, 1, op.span())?;
                    match op {
                        GateBodyOp::GateCall {
                            target,
                            modifiers,
                            params: call_params,
                            targets,
                            span: op_span,
                        } => {
                            if !modifiers.is_empty() {
                                return Err(FromIrError::UnsupportedFeature {
                                    feature: "gate_modifiers",
                                    span: *op_span,
                                });
                            }
                            if *target == GateTarget::Standard(StandardGate::GPhase) {
                                let Some(&angle) = call_params.first() else {
                                    return Err(FromIrError::InternalInvariant {
                                        detail: "GPhase missing angle parameter",
                                        span: *op_span,
                                    });
                                };
                                // Validate the phase expression before accumulation or dropping.
                                let _ = self.lift_param(angle, Some(gate), *op_span)?;
                                gate_phase.add_scaled_param(
                                    self.ir,
                                    1.0,
                                    angle,
                                    *op_span,
                                    &mut self.work,
                                )?;
                                continue;
                            }

                            debit(&mut self.statements, 1, *op_span)?;
                            let mut lifted_params = reserved(call_params.len(), *op_span)?;
                            for &p in call_params {
                                lifted_params.push(self.lift_param(p, Some(gate), *op_span)?);
                            }
                            let formal_arg =
                                |work: &mut Budget,
                                 qid: ir::GateQubitId|
                                 -> LiftResult<q::Argument> {
                                    let Some(name) = gate.qubits.get(qid.index()) else {
                                        return Err(FromIrError::InternalInvariant {
                                            detail: "gate body formal qubit out of range",
                                            span: *op_span,
                                        });
                                    };
                                    Ok(q::Argument::Register {
                                        name: ident(work, name, *op_span)?,
                                        span: *op_span,
                                    })
                                };

                            let gate_op = match *target {
                                GateTarget::Standard(StandardGate::U) => {
                                    self.record_standard_residual(
                                        StandardGate::U,
                                        call_params,
                                        &mut gate_phase,
                                        *op_span,
                                    )?;
                                    q::GateOp::UGate(q::UGateOp {
                                        params: lifted_params,
                                        target: formal_arg(&mut self.work, targets[0])?,
                                        span: *op_span,
                                    })
                                }
                                GateTarget::Standard(StandardGate::Cx) => {
                                    q::GateOp::CxGate(q::CxGateOp {
                                        control: formal_arg(&mut self.work, targets[0])?,
                                        target: formal_arg(&mut self.work, targets[1])?,
                                        span: *op_span,
                                    })
                                }
                                GateTarget::Standard(std_gate) => {
                                    self.record_standard_residual(
                                        std_gate,
                                        call_params,
                                        &mut gate_phase,
                                        *op_span,
                                    )?;
                                    let mut qargs = reserved(targets.len(), *op_span)?;
                                    for &t in targets {
                                        qargs.push(formal_arg(&mut self.work, t)?);
                                    }
                                    let gate_name = self
                                        .std_gate_names
                                        .get(&std_gate)
                                        .map_or_else(|| std_gate.canonical_name(), String::as_str);
                                    q::GateOp::GateCall(q::GateCallOp {
                                        name: ident(&mut self.work, gate_name, *op_span)?,
                                        has_param_parens: !lifted_params.is_empty(),
                                        params: lifted_params,
                                        qubits: qargs,
                                        span: *op_span,
                                    })
                                }
                                GateTarget::User(callee_id) => {
                                    let Some(callee) = self.ir.gate(callee_id) else {
                                        return Err(FromIrError::InternalInvariant {
                                            detail: "verified gate call missing callee",
                                            span: *op_span,
                                        });
                                    };
                                    let mut qargs = reserved(targets.len(), *op_span)?;
                                    for &t in targets {
                                        qargs.push(formal_arg(&mut self.work, t)?);
                                    }
                                    q::GateOp::GateCall(q::GateCallOp {
                                        name: ident(&mut self.work, &callee.name, *op_span)?,
                                        has_param_parens: !lifted_params.is_empty(),
                                        params: lifted_params,
                                        qubits: qargs,
                                        span: *op_span,
                                    })
                                }
                                _ => {
                                    return Err(FromIrError::UnsupportedFeature {
                                        feature: "unknown_gate_target",
                                        span: *op_span,
                                    });
                                }
                            };
                            push(&mut lifted_body, gate_op, *op_span)?;
                        }
                        GateBodyOp::Barrier {
                            targets,
                            span: op_span,
                        } => match targets {
                            GateBarrierTargets::AllParams => {
                                debit(&mut self.statements, 1, *op_span)?;
                                debit(&mut self.work, gate.qubits.len(), *op_span)?;
                                let mut ids = reserved(gate.qubits.len(), *op_span)?;
                                for qname in &gate.qubits {
                                    ids.push(ident(&mut self.work, qname, *op_span)?);
                                }
                                push(
                                    &mut lifted_body,
                                    q::GateOp::Barrier {
                                        qubits: ids,
                                        span: *op_span,
                                    },
                                    *op_span,
                                )?;
                            }
                            GateBarrierTargets::Qubits(qs) if qs.is_empty() => {}
                            GateBarrierTargets::Qubits(qs) => {
                                debit(&mut self.statements, 1, *op_span)?;
                                debit(&mut self.work, qs.len(), *op_span)?;
                                debit(&mut self.barrier_bits, qs.len(), *op_span)?;
                                let mut ids = reserved(qs.len(), *op_span)?;
                                for &qid in qs {
                                    let Some(qname) = gate.qubits.get(qid.index()) else {
                                        return Err(FromIrError::InternalInvariant {
                                            detail: "gate barrier formal qubit out of range",
                                            span: *op_span,
                                        });
                                    };
                                    ids.push(ident(&mut self.work, qname, *op_span)?);
                                }
                                push(
                                    &mut lifted_body,
                                    q::GateOp::Barrier {
                                        qubits: ids,
                                        span: *op_span,
                                    },
                                    *op_span,
                                )?;
                            }
                            _ => {
                                return Err(FromIrError::UnsupportedFeature {
                                    feature: "gate_barrier_targets",
                                    span: *op_span,
                                });
                            }
                        },
                        _ => {
                            return Err(FromIrError::UnsupportedFeature {
                                feature: "gate_body_op",
                                span: op.span(),
                            });
                        }
                    }
                }

                self.finish_phase_scope(
                    &gate_phase,
                    "dropped uncontrolled global phase in gate body",
                )?;

                Ok(q::Stmt::Gate(q::GateDecl {
                    name: ident(&mut self.work, &gate.name, span)?,
                    params,
                    has_param_parens,
                    qubits,
                    body: lifted_body,
                    span,
                }))
            }
            _ => Err(FromIrError::UnsupportedFeature {
                feature: "gate_def_kind",
                span,
            }),
        }
    }

    fn lift_top_op(
        &mut self,
        op: &Op,
        phase: &mut PhaseScope,
        stmts: &mut Vec<q::Stmt>,
    ) -> LiftResult<()> {
        match op {
            Op::GateCall { .. } | Op::Measure { .. } | Op::Reset { .. } => {
                if let Some(qop) = self.lift_qop(op, phase)? {
                    debit(&mut self.statements, 1, op.span())?;
                    push(stmts, q::Stmt::QOp(qop), op.span())?;
                }
                Ok(())
            }
            Op::Barrier { targets, span } => self.lift_barrier(targets, *span, stmts),
            Op::If {
                condition,
                then_block,
                else_block,
                span,
            } => {
                if else_block.is_some() {
                    return Err(FromIrError::UnsupportedFeature {
                        feature: "else_branch",
                        span: *span,
                    });
                }
                self.lift_if(*condition, *then_block, *span, stmts)
            }
            _ => Err(FromIrError::UnsupportedFeature {
                feature: "op",
                span: op.span(),
            }),
        }
    }

    /// Lifts a quantum operation (`GateCall` / `Measure` / `Reset`).
    /// Returns `Ok(None)` when the operation is an absorbed `StandardGate::GPhase`.
    fn lift_qop(&mut self, op: &Op, phase: &mut PhaseScope) -> LiftResult<Option<q::QOp>> {
        match op {
            Op::GateCall {
                target,
                modifiers,
                params,
                targets,
                span,
            } => {
                if !modifiers.is_empty() {
                    return Err(FromIrError::UnsupportedFeature {
                        feature: "gate_modifiers",
                        span: *span,
                    });
                }
                if *target == GateTarget::Standard(StandardGate::GPhase) {
                    let Some(&angle) = params.first() else {
                        return Err(FromIrError::InternalInvariant {
                            detail: "GPhase missing angle parameter",
                            span: *span,
                        });
                    };
                    let _ = self.lift_param(angle, None, *span)?;
                    phase.add_scaled_param(self.ir, 1.0, angle, *span, &mut self.work)?;
                    return Ok(None);
                }

                let mut lifted_params = reserved(params.len(), *span)?;
                for &p in params {
                    lifted_params.push(self.lift_param(p, None, *span)?);
                }
                let mut qargs = reserved(targets.len(), *span)?;
                for &t in targets {
                    qargs.push(self.qubit_arg(t, *span)?);
                }

                let qop = match *target {
                    GateTarget::Standard(StandardGate::U) => {
                        self.record_standard_residual(StandardGate::U, params, phase, *span)?;
                        q::QOp::UGate(q::UGateOp {
                            params: lifted_params,
                            target: qargs.into_iter().next().ok_or(
                                FromIrError::InternalInvariant {
                                    detail: "U gate missing target qubit",
                                    span: *span,
                                },
                            )?,
                            span: *span,
                        })
                    }
                    GateTarget::Standard(StandardGate::Cx) => {
                        let mut it = qargs.into_iter();
                        let control = it.next().ok_or(FromIrError::InternalInvariant {
                            detail: "CX gate missing control qubit",
                            span: *span,
                        })?;
                        let target = it.next().ok_or(FromIrError::InternalInvariant {
                            detail: "CX gate missing target qubit",
                            span: *span,
                        })?;
                        q::QOp::CxGate(q::CxGateOp {
                            control,
                            target,
                            span: *span,
                        })
                    }
                    GateTarget::Standard(std_gate) => {
                        self.record_standard_residual(std_gate, params, phase, *span)?;
                        let gate_name = self
                            .std_gate_names
                            .get(&std_gate)
                            .map_or_else(|| std_gate.canonical_name(), String::as_str);
                        q::QOp::GateCall(q::GateCallOp {
                            name: ident(&mut self.work, gate_name, *span)?,
                            has_param_parens: !lifted_params.is_empty(),
                            params: lifted_params,
                            qubits: qargs,
                            span: *span,
                        })
                    }
                    GateTarget::User(gate_id) => {
                        let Some(callee) = self.ir.gate(gate_id) else {
                            return Err(FromIrError::InternalInvariant {
                                detail: "verified gate call missing callee",
                                span: *span,
                            });
                        };
                        q::QOp::GateCall(q::GateCallOp {
                            name: ident(&mut self.work, &callee.name, *span)?,
                            has_param_parens: !lifted_params.is_empty(),
                            params: lifted_params,
                            qubits: qargs,
                            span: *span,
                        })
                    }
                    _ => {
                        return Err(FromIrError::UnsupportedFeature {
                            feature: "unknown_gate_target",
                            span: *span,
                        });
                    }
                };
                Ok(Some(qop))
            }
            Op::Measure {
                qubit,
                target,
                span,
            } => {
                let Some(dest) = target else {
                    return Err(FromIrError::UnsupportedFeature {
                        feature: "discarded_measure",
                        span: *span,
                    });
                };
                let AssignTarget::Clbit(clbit) = dest else {
                    return Err(FromIrError::UnsupportedFeature {
                        feature: "scalar_measure_target",
                        span: *span,
                    });
                };
                Ok(Some(q::QOp::Measure {
                    qubit: self.qubit_arg(*qubit, *span)?,
                    clbit: self.clbit_arg(*clbit, *span)?,
                    span: *span,
                }))
            }
            Op::Reset { qubit, span } => Ok(Some(q::QOp::Reset {
                target: self.qubit_arg(*qubit, *span)?,
                span: *span,
            })),
            Op::Barrier { span, .. } => Err(FromIrError::UnsupportedFeature {
                feature: "conditional_barrier",
                span: *span,
            }),
            Op::If { span, .. } => Err(FromIrError::UnsupportedFeature {
                feature: "nested_if",
                span: *span,
            }),
            _ => Err(FromIrError::UnsupportedFeature {
                feature: "op",
                span: op.span(),
            }),
        }
    }

    fn lift_barrier(
        &mut self,
        targets: &BarrierTargets,
        span: Span,
        stmts: &mut Vec<q::Stmt>,
    ) -> LiftResult<()> {
        match targets {
            BarrierTargets::All => {
                let total = self.ir.num_qubits();
                if total == 0 {
                    return Ok(());
                }
                self.lift_barrier_prefix(total, span, stmts)
            }
            BarrierTargets::Prefix(0) => Ok(()),
            BarrierTargets::Prefix(k) => self.lift_barrier_prefix(*k, span, stmts),
            BarrierTargets::Qubits(qs) if qs.is_empty() => Ok(()),
            BarrierTargets::Qubits(qs) => {
                debit(&mut self.statements, 1, span)?;
                debit(&mut self.work, qs.len(), span)?;
                debit(&mut self.barrier_bits, qs.len(), span)?;
                let mut args = reserved(qs.len(), span)?;
                for &qop in qs {
                    args.push(self.qubit_arg(qop, span)?);
                }
                push(stmts, q::Stmt::Barrier { qubits: args, span }, span)
            }
            _ => Err(FromIrError::UnsupportedFeature {
                feature: "barrier_targets",
                span,
            }),
        }
    }

    fn lift_barrier_prefix(
        &mut self,
        limit: u32,
        span: Span,
        stmts: &mut Vec<q::Stmt>,
    ) -> LiftResult<()> {
        let mut cursor = 0u32;
        let mut args = Vec::new();
        for &interval in &self.sorted_qregs {
            if cursor >= limit {
                break;
            }
            debit(&mut self.work, 1, span)?;
            if interval.offset > cursor {
                return Err(FromIrError::UncoveredQubit {
                    qubit: QubitId::new(cursor),
                    span,
                });
            }
            let reg = &self.ir.qregs()[interval.reg_idx];
            if interval.end == interval.offset {
                cursor = interval.end;
                continue;
            }
            if interval.end <= limit {
                push(
                    &mut args,
                    q::Argument::Register {
                        name: ident(&mut self.work, &reg.name, span)?,
                        span,
                    },
                    span,
                )?;
                cursor = interval.end;
            } else {
                let tail = (limit - interval.offset) as usize;
                debit(&mut self.work, tail, span)?;
                debit(&mut self.barrier_bits, tail, span)?;
                args.try_reserve(tail)
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                for bit in 0..(limit - interval.offset) {
                    args.push(q::Argument::Indexed {
                        name: ident(&mut self.work, &reg.name, span)?,
                        index: q::IntLiteral::new(bit.to_string(), span),
                        span,
                    });
                }
                cursor = limit;
                break;
            }
        }
        if cursor < limit {
            return Err(FromIrError::UncoveredQubit {
                qubit: QubitId::new(cursor),
                span,
            });
        }
        if !args.is_empty() {
            debit(&mut self.statements, 1, span)?;
            push(stmts, q::Stmt::Barrier { qubits: args, span }, span)?;
        }
        Ok(())
    }

    fn extract_if_condition(&mut self, id: ExprId, span: Span) -> LiftResult<(VarId, String)> {
        debit(&mut self.work, 3, span)?;
        let Some(ExprNode::Binary {
            op: ir::BinaryOp::Eq,
            lhs,
            rhs,
            ..
        }) = self.ir.expr(id)
        else {
            return Err(FromIrError::UnsupportedFeature {
                feature: "general_if_condition",
                span,
            });
        };
        let (var_id, val) = match (self.ir.expr(*lhs), self.ir.expr(*rhs)) {
            (Some(ExprNode::Var(v, _)), Some(ExprNode::UnsignedInt(u, _)))
            | (Some(ExprNode::UnsignedInt(u, _)), Some(ExprNode::Var(v, _))) => (*v, u.as_str()),
            _ => {
                return Err(FromIrError::UnsupportedFeature {
                    feature: "general_if_condition",
                    span,
                });
            }
        };
        Ok((var_id, copy_text(&mut self.work, val, span)?))
    }

    fn lift_if(
        &mut self,
        cond_expr: ExprId,
        then_block_id: ir::BlockId,
        span: Span,
        stmts: &mut Vec<q::Stmt>,
    ) -> LiftResult<()> {
        let (cond_var, cond_val) = self.extract_if_condition(cond_expr, span)?;
        let Some(cond_reg) = self.ir.var(cond_var) else {
            return Err(FromIrError::InternalInvariant {
                detail: "verified if condition missing classical register",
                span,
            });
        };
        let Some(then_block) = self.ir.block(then_block_id) else {
            return Err(FromIrError::InternalInvariant {
                detail: "verified if missing then block",
                span,
            });
        };

        let make_cond = |work: &mut Budget| -> LiftResult<q::IfCondition> {
            Ok(q::IfCondition {
                register: ident(work, &cond_reg.name, span)?,
                value: q::IntLiteral::new(copy_text(work, &cond_val, span)?, span),
                span,
            })
        };

        // Each conditional block has its own isolated global phase scope.
        let mut if_phase = PhaseScope::default();
        let mut raw_body: Vec<&Op> = Vec::new();
        let mut lifted_ops: Vec<q::QOp> = Vec::new();

        for op in &then_block.ops {
            debit(&mut self.work, 1, op.span())?;
            if let Some(qop) = self.lift_qop(op, &mut if_phase)? {
                push(&mut raw_body, op, op.span())?;
                push(&mut lifted_ops, qop, op.span())?;
            }
        }
        self.finish_phase_scope(
            &if_phase,
            "dropped uncontrolled global phase in conditional block",
        )?;

        if lifted_ops.is_empty() {
            return Ok(());
        }
        if lifted_ops.len() == 1 {
            debit(&mut self.statements, 1, span)?;
            let qop = lifted_ops.pop().ok_or(FromIrError::InternalInvariant {
                detail: "single-op if missing lifted operation",
                span,
            })?;
            return push(
                stmts,
                q::Stmt::If {
                    condition: make_cond(&mut self.work)?,
                    op: Box::new(qop),
                    span,
                },
                span,
            );
        }

        // First try lossless whole-register measurement broadcast folding
        // (mandatory whenever an earlier op writes the condition register,
        // and compact for any whole-register `if (c == k) measure q -> d;`).
        if let Some(folded) = self.try_fold_measure_broadcast(&raw_body, span)? {
            debit(&mut self.statements, 1, span)?;
            return push(
                stmts,
                q::Stmt::If {
                    condition: make_cond(&mut self.work)?,
                    op: Box::new(folded),
                    span,
                },
                span,
            );
        }

        // Splitting is semantically exact iff no operation before the last writes `cond_var`.
        let writes_cond_early = raw_body[..raw_body.len() - 1].iter().any(|op| {
            matches!(
                op,
                Op::Measure {
                    target: Some(AssignTarget::Clbit(c)),
                    ..
                } if c.var == cond_var
            )
        });
        if writes_cond_early {
            return Err(FromIrError::UnsupportedMultiOpIf { span });
        }

        debit(&mut self.statements, lifted_ops.len(), span)?;
        for qop in lifted_ops {
            push(
                stmts,
                q::Stmt::If {
                    condition: make_cond(&mut self.work)?,
                    op: Box::new(qop),
                    span,
                },
                span,
            )?;
        }
        Ok(())
    }

    fn try_fold_measure_broadcast(
        &mut self,
        ops: &[&Op],
        span: Span,
    ) -> LiftResult<Option<q::QOp>> {
        let Some(Op::Measure {
            qubit: QubitOperand::Static(first_q),
            target: Some(AssignTarget::Clbit(first_c)),
            ..
        }) = ops.first()
        else {
            return Ok(None);
        };
        let (qreg_idx, _) = self.resolve_qubit(*first_q, span)?;
        let qreg = &self.ir.qregs()[qreg_idx];
        let creg_var = first_c.var;
        let Some(creg) = self.ir.var(creg_var) else {
            return Ok(None);
        };
        let ClassicalType::BitReg(creg_len) = creg.ty else {
            return Ok(None);
        };
        if qreg.len == 0 || qreg.len != creg_len || ops.len() != creg_len as usize {
            return Ok(None);
        }

        let mut seen = reserved(ops.len(), span)?;
        seen.resize(ops.len(), false);
        for op in ops {
            let Op::Measure {
                qubit: QubitOperand::Static(qid),
                target: Some(AssignTarget::Clbit(clbit)),
                ..
            } = op
            else {
                return Ok(None);
            };
            let (r_idx, q_bit) = self.resolve_qubit(*qid, op.span())?;
            if r_idx != qreg_idx || clbit.var != creg_var || clbit.index != q_bit {
                return Ok(None);
            }
            let slot = q_bit as usize;
            if slot >= seen.len() || seen[slot] {
                return Ok(None);
            }
            seen[slot] = true;
        }

        Ok(Some(q::QOp::Measure {
            qubit: q::Argument::Register {
                name: ident(&mut self.work, &qreg.name, span)?,
                span,
            },
            clbit: q::Argument::Register {
                name: ident(&mut self.work, &creg.name, span)?,
                span,
            },
            span,
        }))
    }

    fn lift_param(
        &mut self,
        param: Param,
        gate: Option<&ir::GateDef>,
        span: Span,
    ) -> LiftResult<q::Expr> {
        match param {
            Param::Float(x) => lift_finite_f64(x, span),
            Param::Expr(id) => self.lift_expr(id, gate, span),
        }
    }

    /// Iteratively lifts an IR expression tree into an owned `qasm2::Expr` without recursion.
    fn lift_expr(
        &mut self,
        root: ExprId,
        gate: Option<&ir::GateDef>,
        fallback_span: Span,
    ) -> LiftResult<q::Expr> {
        enum Task {
            Visit(ExprId),
            Neg(Span),
            Binary(q::BinaryOp, Span),
            Math(q::MathFunc, Span),
        }

        // QASM 2 arithmetic is real. Replace closed integer subtrees before
        // lowering operators, including those nested in symbolic expressions.
        let mut integers = HashMap::new();
        super::lift_phase::eval_const_expr(
            self.ir,
            root,
            &mut self.work,
            fallback_span,
            Some(&mut integers),
        )?;
        let mut tasks = Vec::new();
        let mut values: Vec<q::Expr> = Vec::new();
        push(&mut tasks, Task::Visit(root), fallback_span)?;

        while let Some(task) = tasks.pop() {
            debit(&mut self.work, 1, fallback_span)?;
            match task {
                Task::Visit(id) => {
                    let Some(node) = integers.get(&id).or_else(|| self.ir.expr(id)) else {
                        return Err(FromIrError::InternalInvariant {
                            detail: "verified IR missing expression node",
                            span: fallback_span,
                        });
                    };
                    let span = node.span();
                    match node {
                        ExprNode::Float(x, s) => {
                            push(&mut values, lift_finite_f64(*x, *s)?, *s)?;
                        }
                        ExprNode::Int(n, s) => {
                            let expr = if *n >= 0 {
                                q::Expr::Int(q::IntLiteral::new(n.to_string(), *s))
                            } else {
                                q::Expr::Unary {
                                    op: q::UnaryOp::Neg,
                                    operand: Box::new(q::Expr::Int(q::IntLiteral::new(
                                        n.unsigned_abs().to_string(),
                                        *s,
                                    ))),
                                    span: *s,
                                }
                            };
                            push(&mut values, expr, *s)?;
                        }
                        ExprNode::UnsignedInt(u, s) => {
                            if !u.as_str().parse::<f64>().is_ok_and(f64::is_finite) {
                                return Err(FromIrError::NonFiniteConstant { span: *s });
                            }
                            push(
                                &mut values,
                                q::Expr::Int(q::IntLiteral::new(
                                    copy_text(&mut self.work, u.as_str(), *s)?,
                                    *s,
                                )),
                                *s,
                            )?;
                        }
                        ExprNode::Pi(s) => {
                            push(&mut values, q::Expr::Pi(*s), *s)?;
                        }
                        ExprNode::GateParam(pid, s) => {
                            let Some(g) = gate else {
                                return Err(FromIrError::InternalInvariant {
                                    detail: "gate formal parameter outside gate body",
                                    span: *s,
                                });
                            };
                            let Some(name) = g.params.get(pid.index()) else {
                                return Err(FromIrError::InternalInvariant {
                                    detail: "gate formal parameter index out of range",
                                    span: *s,
                                });
                            };
                            push(
                                &mut values,
                                q::Expr::Ident(ident(&mut self.work, name, *s)?),
                                *s,
                            )?;
                        }
                        ExprNode::Unary {
                            op: ir::UnaryOp::Neg,
                            operand,
                            span: s,
                        } => {
                            tasks
                                .try_reserve(2)
                                .map_err(|_| FromIrError::AllocationFailed { span: *s })?;
                            tasks.push(Task::Neg(*s));
                            tasks.push(Task::Visit(*operand));
                        }
                        ExprNode::Unary { span: s, .. } => {
                            return Err(FromIrError::UnsupportedFeature {
                                feature: "unary_expr_op",
                                span: *s,
                            });
                        }
                        ExprNode::Binary {
                            op,
                            lhs,
                            rhs,
                            span: s,
                        } => {
                            let qop = match op {
                                ir::BinaryOp::Add => q::BinaryOp::Add,
                                ir::BinaryOp::Sub => q::BinaryOp::Sub,
                                ir::BinaryOp::Mul => q::BinaryOp::Mul,
                                ir::BinaryOp::Div => q::BinaryOp::Div,
                                ir::BinaryOp::Pow => q::BinaryOp::Pow,
                                _ => {
                                    return Err(FromIrError::UnsupportedFeature {
                                        feature: "binary_expr_op",
                                        span: *s,
                                    });
                                }
                            };
                            tasks
                                .try_reserve(3)
                                .map_err(|_| FromIrError::AllocationFailed { span: *s })?;
                            tasks.push(Task::Binary(qop, *s));
                            tasks.push(Task::Visit(*rhs));
                            tasks.push(Task::Visit(*lhs));
                        }
                        ExprNode::MathCall {
                            func,
                            args,
                            span: s,
                        } => {
                            let qfunc = match func {
                                ir::MathFunc::Sin => q::MathFunc::Sin,
                                ir::MathFunc::Cos => q::MathFunc::Cos,
                                ir::MathFunc::Tan => q::MathFunc::Tan,
                                ir::MathFunc::Exp => q::MathFunc::Exp,
                                ir::MathFunc::Ln => q::MathFunc::Ln,
                                ir::MathFunc::Sqrt => q::MathFunc::Sqrt,
                                _ => {
                                    return Err(FromIrError::UnsupportedFeature {
                                        feature: "math_func",
                                        span: *s,
                                    });
                                }
                            };
                            let Some(&arg) = args.first() else {
                                return Err(FromIrError::InternalInvariant {
                                    detail: "unary math call missing argument",
                                    span: *s,
                                });
                            };
                            tasks
                                .try_reserve(2)
                                .map_err(|_| FromIrError::AllocationFailed { span: *s })?;
                            tasks.push(Task::Math(qfunc, *s));
                            tasks.push(Task::Visit(arg));
                        }
                        ExprNode::Var(_, s) | ExprNode::Clbit(_, s) => {
                            return Err(FromIrError::UnsupportedFeature {
                                feature: "dynamic_angle_expr",
                                span: *s,
                            });
                        }
                        ExprNode::Bool(_, s) => {
                            return Err(FromIrError::UnsupportedFeature {
                                feature: "bool_expr",
                                span: *s,
                            });
                        }
                        _ => {
                            return Err(FromIrError::UnsupportedFeature {
                                feature: "expr_node",
                                span,
                            });
                        }
                    }
                }
                Task::Neg(s) => {
                    let operand = values.pop().ok_or(FromIrError::InternalInvariant {
                        detail: "missing unary operand on lift value stack",
                        span: s,
                    })?;
                    push(
                        &mut values,
                        q::Expr::Unary {
                            op: q::UnaryOp::Neg,
                            operand: Box::new(operand),
                            span: s,
                        },
                        s,
                    )?;
                }
                Task::Binary(op, s) => {
                    let rhs = values.pop().ok_or(FromIrError::InternalInvariant {
                        detail: "missing rhs operand on lift value stack",
                        span: s,
                    })?;
                    let lhs = values.pop().ok_or(FromIrError::InternalInvariant {
                        detail: "missing lhs operand on lift value stack",
                        span: s,
                    })?;
                    push(
                        &mut values,
                        q::Expr::Binary {
                            op,
                            lhs: Box::new(lhs),
                            rhs: Box::new(rhs),
                            span: s,
                        },
                        s,
                    )?;
                }
                Task::Math(func, s) => {
                    let arg = values.pop().ok_or(FromIrError::InternalInvariant {
                        detail: "missing math arg on lift value stack",
                        span: s,
                    })?;
                    push(
                        &mut values,
                        q::Expr::MathCall {
                            func,
                            arg: Box::new(arg),
                            span: s,
                        },
                        s,
                    )?;
                }
            }
        }

        values.pop().ok_or(FromIrError::InternalInvariant {
            detail: "empty expression value stack after lift",
            span: fallback_span,
        })
    }
}

fn lift_finite_f64(value: f64, span: Span) -> LiftResult<q::Expr> {
    let mut expr = q::Expr::real(value).ok_or(FromIrError::NonFiniteConstant { span })?;
    // Attach the IR source span to the synthesized literal (and outer negation if negative).
    match &mut expr {
        q::Expr::Real(lit) => lit.span = span,
        q::Expr::Unary {
            operand,
            span: unary_span,
            ..
        } => {
            *unary_span = span;
            if let q::Expr::Real(lit) = operand.as_mut() {
                lit.span = span;
            }
        }
        _ => {}
    }
    Ok(expr)
}
