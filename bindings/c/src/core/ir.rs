//! Verified IR circuit handle, statistics, transforms, budgeted bigint conversion,
//! and full programmatic `CircuitBuilder`.

use qasmkit_common::{Diagnostic, Span, Version};
use qasmkit_ir::{
    AssignTarget, BarrierTargets, Block, BlockId, CircuitStats, ClassicalType, ClassicalVar,
    ExprId, ExprNode, GateBarrierTargets, GateBodyOp, GateDef, GateDefKind, GateId, GateQubitId,
    GateTarget, InlineBasis, InlineError, InlineOptions, IoKind, IrCapabilities, IrError,
    IrProgram, Modifier, Op, Param, QubitId, QubitOperand, QubitReg, QubitRegId, StandardGate,
    StatsError, StatsOptions, VarId, VarScope, VerifiedIr, VerifyOptions, analyze_stats,
    inline_gates,
};
use qasmkit_qasm2 as q2;
use qasmkit_qasm3 as q3;

use super::diagnostic::classify_error_phase;
use super::{
    DEFAULT_MAX_DIAGNOSTICS, ErrorPhase, QasmError, SourceSnapshot, VersionKind,
    checked_u64_to_usize, checked_usize_to_u32,
};

/// Default work budget for decimal-to-binary limb conversion (`1_000_000` limb steps).
pub const DEFAULT_BIGINT_LIMB_WORK_BUDGET: usize = 1_000_000;

/// Target gate basis for [`Circuit::inline_gates`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InlineBasisKind {
    /// Inline composite user gates while keeping standard and opaque calls.
    #[default]
    AllStandard,
    /// Inline and decompose into bare `{u, cx, gphase}`.
    UniversalUCx,
    /// Inline and allow only the listed standard gates.
    Custom(Vec<StandardGate>),
}

/// Options for [`Circuit::inline_gates`].
#[derive(Clone, Debug, Default)]
pub struct InlineOptionsData {
    /// Target gate basis.
    pub basis: InlineBasisKind,
    /// Allow unmodified opaque gate calls in output (default `true`).
    pub allow_opaque: Option<bool>,
    /// Maximum emitted operations.
    pub max_inlined_ops: Option<u64>,
    /// Maximum composite call nesting depth.
    pub max_call_depth: Option<u64>,
    /// Maximum integer power unrolling count.
    pub max_pow_unroll: Option<u32>,
    /// Maximum generated expression nodes.
    pub max_generated_exprs: Option<u64>,
    /// Maximum cumulative pass work.
    pub max_work: Option<u64>,
    /// Drop unreferenced gate definitions after inlining (default `true`).
    pub prune_unused_gates: Option<bool>,
}

/// OpenQASM 2 primitive `U` convention.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum UGateConventionKind {
    /// Qiskit real-leading-entry convention (default).
    #[default]
    Qiskit,
    /// OpenQASM 2 paper SU(2) convention.
    SpecSu2,
}

impl From<UGateConventionKind> for q2::UGateConvention {
    fn from(value: UGateConventionKind) -> Self {
        match value {
            UGateConventionKind::Qiskit => Self::Qiskit,
            UGateConventionKind::SpecSu2 => Self::SpecSu2,
        }
    }
}

/// Options for [`Circuit::to_qasm2`].
#[derive(Clone, Debug, Default)]
pub struct ToQasm2Options {
    /// Primitive `U` convention.
    pub u_convention: Option<UGateConventionKind>,
    /// Explicitly opt into dropping unrepresentable uncontrolled global phase.
    pub drop_uncontrolled_gphase: Option<bool>,
    /// Emit self-contained gate definitions instead of requiring `qelib1.inc`.
    pub synthesize_standard_gate_defs: Option<bool>,
    /// Maximum emitted statements.
    pub max_statements: Option<u64>,
    /// Maximum lifting work.
    pub max_work: Option<u64>,
    /// Maximum expanded barrier qubits.
    pub max_barrier_qubits: Option<u64>,
    /// Maximum output bytes.
    pub max_bytes: Option<u64>,
}

/// Initial quantum state contract for [`Circuit::to_qasm3`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum LiftInputKind {
    /// Prove reset on every path before first use (default).
    #[default]
    RequireReset,
    /// Host supplies initial state; emit no extra resets.
    HostPrepared,
    /// Authorize emitting explicit `reset` statements for uninitialized wires.
    ResetToZero,
}

impl From<LiftInputKind> for q3::LiftInput {
    fn from(value: LiftInputKind) -> Self {
        match value {
            LiftInputKind::RequireReset => Self::RequireReset,
            LiftInputKind::HostPrepared => Self::HostPrepared,
            LiftInputKind::ResetToZero => Self::ResetToZero,
        }
    }
}

/// Options for [`Circuit::to_qasm3`].
#[derive(Clone, Debug, Default)]
pub struct ToQasm3Options {
    /// Target version (`Qasm30` or `Qasm31`, default `Qasm30`).
    pub version: Option<VersionKind>,
    /// Initial quantum state contract.
    pub input: Option<LiftInputKind>,
    /// Maximum UTF-8 output bytes.
    pub max_bytes: Option<u64>,
    /// Maximum work budget.
    pub max_work: Option<u64>,
}

/// Verification budget options for [`CircuitBuilder::build`].
#[derive(Clone, Debug, Default)]
pub struct VerifyOptionsData {
    /// Maximum IR operations.
    pub max_ops: Option<u64>,
    /// Maximum verification work.
    pub max_work: Option<u64>,
    /// Maximum total operands.
    pub max_operands: Option<u64>,
    /// Maximum expression nodes.
    pub max_expr_nodes: Option<u64>,
    /// Maximum expression tree depth.
    pub max_expr_depth: Option<u64>,
    /// Allow non-finite float constants during verification.
    pub allow_non_finite_const: Option<bool>,
}

/// Converts a canonical unsigned base-10 ASCII string into little-endian `u64` limbs
/// under an explicit work budget.
///
/// Always returns at least 1 limb (`"0"` -> `vec![0]`), with no trailing zero limbs
/// for non-zero values.
pub fn decimal_to_limbs_le(decimal: &str, max_work: usize) -> Result<Vec<u64>, QasmError> {
    if decimal.is_empty() || !decimal.bytes().all(|b| b.is_ascii_digit()) {
        return Err(QasmError::invalid_argument(
            "invalid unsigned decimal integer string",
        ));
    }
    if let Ok(v) = decimal.parse::<u64>() {
        return Ok(vec![v]);
    }
    if let Ok(v) = decimal.parse::<u128>() {
        let lo = v as u64;
        let hi = (v >> 64) as u64;
        return if hi == 0 {
            Ok(vec![lo])
        } else {
            Ok(vec![lo, hi])
        };
    }

    let mut work_left = max_work;
    let mut limbs: Vec<u64> = Vec::new();
    let bytes = decimal.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let chunk_len = (bytes.len() - pos).min(9);
        let mut chunk_val: u64 = 0;
        let mut factor: u128 = 1;
        for &b in &bytes[pos..pos + chunk_len] {
            chunk_val = chunk_val * 10 + u64::from(b - b'0');
            factor *= 10;
        }
        pos += chunk_len;

        let mut carry = u128::from(chunk_val);
        for limb in &mut limbs {
            if work_left == 0 {
                return Err(QasmError::budget(
                    "bigint decimal-to-limbs conversion work budget exceeded",
                ));
            }
            work_left -= 1;
            let prod = u128::from(*limb) * factor + carry;
            *limb = prod as u64;
            carry = prod >> 64;
        }
        if carry > 0 {
            limbs
                .try_reserve(1)
                .map_err(|_| QasmError::budget("cannot allocate bigint limbs buffer"))?;
            limbs.push(carry as u64);
        }
    }
    if limbs.is_empty() {
        limbs.push(0);
    }
    Ok(limbs)
}

/// Verified circuit handle holding immutable [`VerifiedIr`] and optional [`SourceSnapshot`].
///
/// Immutable and thread-safe (`Send + Sync`).
pub struct Circuit {
    ir: VerifiedIr,
    snapshot: Option<SourceSnapshot>,
}

impl Circuit {
    /// Creates a `Circuit` handle from verified IR and an optional source snapshot.
    pub fn from_verified(ir: VerifiedIr, snapshot: Option<SourceSnapshot>) -> Self {
        Self { ir, snapshot }
    }

    /// Borrows the underlying [`VerifiedIr`].
    pub fn verified_ir(&self) -> &VerifiedIr {
        &self.ir
    }

    /// Borrows the optional [`SourceSnapshot`].
    pub fn snapshot(&self) -> Option<&SourceSnapshot> {
        self.snapshot.as_ref()
    }

    /// Returns total logical qubits.
    pub fn num_qubits(&self) -> u32 {
        self.ir.num_qubits()
    }

    /// Returns total declared classical bits across all variables and registers.
    pub fn num_clbits(&self) -> u64 {
        self.ir.vars().iter().fold(0u64, |acc, var| match var.ty {
            ClassicalType::Bit => acc.saturating_add(1),
            ClassicalType::BitReg(len) => acc.saturating_add(u64::from(len)),
            _ => acc,
        })
    }

    /// Returns the cached [`IrCapabilities`].
    pub fn capabilities(&self) -> IrCapabilities {
        self.ir.capabilities()
    }

    /// Looks up the physical qubit binding for `logical`, or returns an error if out of range.
    pub fn physical_qubit(&self, logical: u32) -> Result<Option<u32>, QasmError> {
        if logical >= self.ir.num_qubits() {
            return Err(QasmError::invalid_argument(format!(
                "logical qubit index {logical} out of range (num_qubits = {})",
                self.ir.num_qubits()
            )));
        }
        let idx = usize::try_from(logical).map_err(|_| {
            QasmError::invalid_argument("logical qubit index exceeds platform range")
        })?;
        Ok(self.ir.hardware_qubits().get(idx).copied().flatten())
    }

    /// Computes syntactic and structural circuit statistics without expanding user gates.
    pub fn stats(&self, max_work: Option<u64>) -> Result<CircuitStats, QasmError> {
        let mut opts = StatsOptions::default();
        if let Some(limit) = max_work {
            opts.max_work = checked_u64_to_usize(limit, "stats.max_work")?;
        }
        analyze_stats(&self.ir, &opts).map_err(|err| {
            let phase = match &err {
                StatsError::ResourceLimit { .. } | StatsError::AllocationFailed { .. } => {
                    ErrorPhase::Budget
                }
                _ => ErrorPhase::Stats,
            };
            QasmError::from_diagnostics(
                phase,
                &[err.to_diagnostic()],
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })
    }

    /// Inlines composite user gates and optionally decomposes into a target gate basis.
    pub fn inline_gates(&self, options: &InlineOptionsData) -> Result<Circuit, QasmError> {
        let mut opts = InlineOptions::default();
        opts.basis = match &options.basis {
            InlineBasisKind::AllStandard => InlineBasis::AllStandard,
            InlineBasisKind::UniversalUCx => InlineBasis::UniversalUCx,
            InlineBasisKind::Custom(gates) => {
                let mut buf = Vec::new();
                buf.try_reserve_exact(gates.len())
                    .map_err(|_| QasmError::budget("cannot allocate custom basis buffer"))?;
                buf.extend_from_slice(gates);
                InlineBasis::Custom(buf)
            }
        };
        if let Some(v) = options.allow_opaque {
            opts.allow_opaque = v;
        }
        if let Some(v) = options.max_inlined_ops {
            opts.max_inlined_ops = checked_u64_to_usize(v, "inline.max_inlined_ops")?;
        }
        if let Some(v) = options.max_call_depth {
            opts.max_call_depth = checked_u64_to_usize(v, "inline.max_call_depth")?;
        }
        if let Some(v) = options.max_pow_unroll {
            opts.max_pow_unroll = v;
        }
        if let Some(v) = options.max_generated_exprs {
            opts.max_generated_exprs = checked_u64_to_usize(v, "inline.max_generated_exprs")?;
        }
        if let Some(v) = options.max_work {
            opts.max_work = checked_u64_to_usize(v, "inline.max_work")?;
        }
        if let Some(v) = options.prune_unused_gates {
            opts.prune_unused_gates = v;
        }

        let inlined = inline_gates(&self.ir, &opts).map_err(|err| {
            let phase = match &err {
                InlineError::ResourceLimit { .. } => ErrorPhase::Budget,
                _ => ErrorPhase::Inline,
            };
            let diags = err.to_diagnostics();
            QasmError::from_diagnostics(
                phase,
                &diags,
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })?;
        Ok(Circuit::from_verified(inlined, self.snapshot.clone()))
    }

    /// Lifts and emits this circuit as canonical OpenQASM 2.0 source text.
    pub fn to_qasm2(&self, options: &ToQasm2Options) -> Result<String, QasmError> {
        let mut lift_opts = q2::FromIrOptions::default();
        if let Some(v) = options.u_convention {
            lift_opts.u_convention = v.into();
        }
        if let Some(v) = options.drop_uncontrolled_gphase {
            lift_opts.drop_uncontrolled_gphase = v;
        }
        if let Some(v) = options.synthesize_standard_gate_defs {
            lift_opts.synthesize_standard_gate_defs = v;
        }
        if let Some(v) = options.max_statements {
            lift_opts.max_statements = checked_u64_to_usize(v, "to_qasm2.max_statements")?;
        }
        if let Some(v) = options.max_work {
            lift_opts.max_work = checked_u64_to_usize(v, "to_qasm2.max_work")?;
        }
        if let Some(v) = options.max_barrier_qubits {
            lift_opts.max_barrier_qubits = checked_u64_to_usize(v, "to_qasm2.max_barrier_qubits")?;
        }

        let lifted = q2::from_ir(&self.ir, &lift_opts).map_err(|err| {
            let mut diags = err.to_diagnostics();
            if diags.is_empty() {
                diags.push(Diagnostic::error(err.to_string()));
            }
            let phase = match &err {
                q2::FromIrError::ResourceLimit { .. }
                | q2::FromIrError::AllocationFailed { .. } => ErrorPhase::Budget,
                _ => classify_error_phase(ErrorPhase::Lift, &diags),
            };
            QasmError::from_diagnostics(
                phase,
                &diags,
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })?;

        let mut emit_opts = q2::EmitOptions::default();
        if let Some(v) = options.max_bytes {
            emit_opts.max_output_bytes = Some(checked_u64_to_usize(v, "to_qasm2.max_bytes")?);
        }
        q2::emit_program(&lifted.program, &emit_opts).map_err(|err| {
            let phase = match err {
                q2::EmitError::OutputTooLarge { .. } => ErrorPhase::Budget,
                _ => ErrorPhase::Emit,
            };
            QasmError::from_diagnostics(
                phase,
                &[Diagnostic::error(err.to_string())],
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })
    }

    /// Lifts and emits this circuit as canonical OpenQASM 3.0 / 3.1 source text.
    pub fn to_qasm3(&self, options: &ToQasm3Options) -> Result<String, QasmError> {
        let mut lift_opts = q3::LiftOptions::default();
        if let Some(v) = options.version {
            lift_opts.version = match v {
                VersionKind::Qasm30 => Version::new(3, 0),
                VersionKind::Qasm31 => Version::new(3, 1),
                VersionKind::Qasm20 => {
                    return Err(QasmError::invalid_argument(
                        "to_qasm3 version must be 3.0 or 3.1",
                    ));
                }
            };
        }
        if let Some(v) = options.input {
            lift_opts.input = v.into();
        }
        if let Some(v) = options.max_bytes {
            lift_opts.max_bytes = checked_u64_to_usize(v, "to_qasm3.max_bytes")?;
        }
        if let Some(v) = options.max_work {
            lift_opts.max_work = checked_u64_to_usize(v, "to_qasm3.max_work")?;
        }

        q3::from_ir_with_options(&self.ir, &lift_opts).map_err(|diag| {
            let phase = classify_error_phase(ErrorPhase::Lift, std::slice::from_ref(&diag));
            QasmError::from_diagnostics(
                phase,
                &[diag],
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })
    }
}

fn ir_errors_to_qasm(default_phase: ErrorPhase, errors: &[IrError]) -> QasmError {
    let diags: Vec<Diagnostic> = errors.iter().map(IrError::to_diagnostic).collect();
    let phase = classify_error_phase(default_phase, &diags);
    QasmError::from_diagnostics(phase, &diags, None, DEFAULT_MAX_DIAGNOSTICS, false)
}

fn append_checked<T>(pool: &mut Vec<T>, item: T, name: &str) -> Result<u32, QasmError> {
    let idx = checked_usize_to_u32(pool.len(), name)?;
    if idx == u32::MAX {
        return Err(QasmError::budget(format!("{name} capacity exceeded")));
    }
    pool.try_reserve(1)
        .map_err(|_| QasmError::budget(format!("cannot allocate {name} storage")))?;
    pool.push(item);
    Ok(idx)
}

/// Full programmatic IR circuit builder producing sourceless verified [`Circuit`] handles.
///
/// Non-consuming: [`CircuitBuilder::build`] fallibly clones and verifies the
/// underlying [`IrProgram`], leaving the builder intact whether verification
/// succeeds or fails.
#[derive(Debug, Default)]
pub struct CircuitBuilder {
    program: IrProgram,
}

impl CircuitBuilder {
    /// Creates an empty circuit builder with a single entry block (`block_id == 0`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares a quantum register and returns its `QubitRegId` raw index.
    pub fn add_qreg(&mut self, name: &str, len: u32) -> Result<u32, QasmError> {
        let offset = self.program.num_qubits;
        let total = offset
            .checked_add(len)
            .ok_or_else(|| QasmError::budget("total qubit count overflows u32"))?;
        let reg = QubitReg::new(name, offset, len, Span::DUMMY);
        let id = append_checked(&mut self.program.qregs, reg, "qregs")?;
        if !self.program.hardware_qubits.is_empty() {
            let new_len = usize::try_from(total)
                .map_err(|_| QasmError::budget("hardware_qubits length exceeds usize"))?;
            self.program
                .hardware_qubits
                .try_reserve(new_len.saturating_sub(self.program.hardware_qubits.len()))
                .map_err(|_| QasmError::budget("cannot grow hardware_qubits table"))?;
            self.program.hardware_qubits.resize(new_len, None);
        }
        self.program.num_qubits = total;
        Ok(id)
    }

    /// Resolves `(qreg_id, index)` to a logical qubit index (`QubitId` raw index).
    pub fn qubit(&self, qreg_id: u32, index: u32) -> Result<u32, QasmError> {
        let reg = self
            .program
            .qreg(QubitRegId::new(qreg_id))
            .filter(|r| index < r.len)
            .ok_or_else(|| {
                QasmError::invalid_argument(format!(
                    "invalid qreg_id {qreg_id} or qubit index {index}"
                ))
            })?;
        Ok(reg.offset + index)
    }

    /// Binds a logical qubit to a physical hardware qubit index.
    pub fn bind_physical_qubit(
        &mut self,
        logical_qubit: u32,
        physical_qubit: u32,
    ) -> Result<(), QasmError> {
        if logical_qubit >= self.program.num_qubits {
            return Err(QasmError::invalid_argument(format!(
                "logical qubit {logical_qubit} out of range (num_qubits = {})",
                self.program.num_qubits
            )));
        }
        let num_qubits = usize::try_from(self.program.num_qubits)
            .map_err(|_| QasmError::budget("num_qubits exceeds platform usize"))?;
        if self.program.hardware_qubits.is_empty() {
            self.program
                .hardware_qubits
                .try_reserve_exact(num_qubits)
                .map_err(|_| QasmError::budget("cannot allocate hardware_qubits table"))?;
            self.program.hardware_qubits.resize(num_qubits, None);
        }
        let idx = usize::try_from(logical_qubit)
            .map_err(|_| QasmError::invalid_argument("logical qubit exceeds platform usize"))?;
        self.program.hardware_qubits[idx] = Some(physical_qubit);
        Ok(())
    }

    /// Declares a mutable scalar classical bit variable.
    pub fn add_bit(&mut self, name: &str) -> Result<u32, QasmError> {
        self.add_var(name, ClassicalType::Bit, false, None)
    }

    /// Declares a mutable classical bit register of length `len`.
    pub fn add_bit_reg(&mut self, name: &str, len: u32) -> Result<u32, QasmError> {
        self.add_var(name, ClassicalType::BitReg(len), false, None)
    }

    /// Declares a classical variable with optional `const` qualifier and initializer expression.
    pub fn add_var(
        &mut self,
        name: &str,
        ty: ClassicalType,
        is_const: bool,
        init: Option<u32>,
    ) -> Result<u32, QasmError> {
        let var = ClassicalVar {
            name: name.to_string(),
            ty,
            scope: VarScope::Global,
            io: IoKind::Local,
            is_const,
            init: init.map(ExprId::new),
            span: Span::DUMMY,
        };
        append_checked(&mut self.program.vars, var, "vars")
    }

    /// Appends an [`ExprNode`] to the expression pool and returns its `ExprId` raw index.
    pub fn add_expr(&mut self, node: ExprNode) -> Result<u32, QasmError> {
        append_checked(&mut self.program.exprs, node, "exprs")
    }

    /// Declares an opaque user gate and returns its `GateId` raw index.
    pub fn declare_opaque_gate(
        &mut self,
        name: &str,
        params: Vec<String>,
        qubits: Vec<String>,
    ) -> Result<u32, QasmError> {
        let def = GateDef::opaque(name, params, qubits, Span::DUMMY);
        append_checked(&mut self.program.gates, def, "gates")
    }

    /// Declares a composite user gate with an initially empty body and returns its `GateId`.
    pub fn begin_composite_gate(
        &mut self,
        name: &str,
        params: Vec<String>,
        qubits: Vec<String>,
    ) -> Result<u32, QasmError> {
        let def = GateDef::composite(name, params, qubits, Vec::new(), Span::DUMMY);
        append_checked(&mut self.program.gates, def, "gates")
    }

    /// Appends a gate call operation to a composite gate's body.
    pub fn gate_body_add_gate(
        &mut self,
        gate_id: u32,
        target: GateTarget,
        modifiers: Vec<Modifier<GateQubitId>>,
        params: Vec<Param>,
        targets: Vec<GateQubitId>,
    ) -> Result<(), QasmError> {
        let gate = self
            .program
            .gates
            .get_mut(GateId::new(gate_id).index())
            .ok_or_else(|| QasmError::invalid_argument(format!("invalid gate_id {gate_id}")))?;
        let GateDefKind::Composite { body } = &mut gate.kind else {
            return Err(QasmError::invalid_argument(format!(
                "gate_id {gate_id} is opaque and cannot accept body operations"
            )));
        };
        let op = GateBodyOp::GateCall {
            target,
            modifiers,
            params,
            targets,
            span: Span::DUMMY,
        };
        let _ = append_checked(body, op, "gate_body_ops")?;
        Ok(())
    }

    /// Appends a barrier operation to a composite gate's body.
    pub fn gate_body_add_barrier(
        &mut self,
        gate_id: u32,
        targets: GateBarrierTargets,
    ) -> Result<(), QasmError> {
        let gate = self
            .program
            .gates
            .get_mut(GateId::new(gate_id).index())
            .ok_or_else(|| QasmError::invalid_argument(format!("invalid gate_id {gate_id}")))?;
        let GateDefKind::Composite { body } = &mut gate.kind else {
            return Err(QasmError::invalid_argument(format!(
                "gate_id {gate_id} is opaque and cannot accept body operations"
            )));
        };
        let op = GateBodyOp::Barrier {
            targets,
            span: Span::DUMMY,
        };
        let _ = append_checked(body, op, "gate_body_ops")?;
        Ok(())
    }

    /// Returns the raw `BlockId` of the entry block.
    pub fn entry_block(&self) -> u32 {
        self.program.entry.index() as u32
    }

    /// Allocates a new empty basic block and returns its `BlockId` raw index.
    pub fn add_block(&mut self) -> Result<u32, QasmError> {
        append_checked(&mut self.program.blocks, Block::default(), "blocks")
    }

    /// Appends an arbitrary top-level [`Op`] to `block_id`.
    pub fn block_add_op(&mut self, block_id: u32, op: Op) -> Result<(), QasmError> {
        let block = self
            .program
            .blocks
            .get_mut(BlockId::new(block_id).index())
            .ok_or_else(|| QasmError::invalid_argument(format!("invalid block_id {block_id}")))?;
        let _ = append_checked(&mut block.ops, op, "block_ops")?;
        Ok(())
    }

    /// Appends a gate call with optional modifiers and parameters to `block_id`.
    pub fn block_add_gate(
        &mut self,
        block_id: u32,
        target: GateTarget,
        modifiers: Vec<Modifier<QubitOperand>>,
        params: Vec<Param>,
        targets: Vec<QubitOperand>,
    ) -> Result<(), QasmError> {
        self.block_add_op(
            block_id,
            Op::GateCall {
                target,
                modifiers,
                params,
                targets,
                span: Span::DUMMY,
            },
        )
    }

    /// Appends a measurement operation to `block_id`.
    pub fn block_add_measure(
        &mut self,
        block_id: u32,
        qubit: QubitId,
        target: Option<AssignTarget>,
    ) -> Result<(), QasmError> {
        self.block_add_op(
            block_id,
            Op::Measure {
                qubit: QubitOperand::Static(qubit),
                target,
                span: Span::DUMMY,
            },
        )
    }

    /// Appends a qubit reset operation to `block_id`.
    pub fn block_add_reset(&mut self, block_id: u32, qubit: QubitId) -> Result<(), QasmError> {
        self.block_add_op(
            block_id,
            Op::Reset {
                qubit: QubitOperand::Static(qubit),
                span: Span::DUMMY,
            },
        )
    }

    /// Appends a barrier operation to `block_id`.
    pub fn block_add_barrier(
        &mut self,
        block_id: u32,
        targets: BarrierTargets,
    ) -> Result<(), QasmError> {
        self.block_add_op(
            block_id,
            Op::Barrier {
                targets,
                span: Span::DUMMY,
            },
        )
    }

    /// Appends a structured `if` / `if-else` branch operation to `block_id`.
    pub fn block_add_if_else(
        &mut self,
        block_id: u32,
        condition: ExprId,
        then_block: BlockId,
        else_block: Option<BlockId>,
    ) -> Result<(), QasmError> {
        self.block_add_op(
            block_id,
            Op::If {
                condition,
                then_block,
                else_block,
                span: Span::DUMMY,
            },
        )
    }

    /// Non-consumingly clones and verifies the built program into an immutable [`Circuit`].
    pub fn build(&self, options: &VerifyOptionsData) -> Result<Circuit, QasmError> {
        let mut opts = VerifyOptions::default();
        if let Some(v) = options.max_ops {
            opts.max_ops = checked_u64_to_usize(v, "verify.max_ops")?;
        }
        if let Some(v) = options.max_work {
            opts.max_work = checked_u64_to_usize(v, "verify.max_work")?;
        }
        if let Some(v) = options.max_operands {
            opts.max_operands = checked_u64_to_usize(v, "verify.max_operands")?;
        }
        if let Some(v) = options.max_expr_nodes {
            opts.max_expr_nodes = checked_u64_to_usize(v, "verify.max_expr_nodes")?;
        }
        if let Some(v) = options.max_expr_depth {
            opts.max_expr_depth = checked_u64_to_usize(v, "verify.max_expr_depth")?;
        }
        if let Some(v) = options.allow_non_finite_const {
            opts.allow_non_finite_const = v;
        }

        let cloned = self
            .program
            .try_clone()
            .map_err(|_| QasmError::budget("cannot clone IR program for verification"))?;
        let verified = cloned
            .into_verified(&opts)
            .map_err(|(_, errors)| ir_errors_to_qasm(ErrorPhase::Verify, &errors))?;
        Ok(Circuit::from_verified(verified, None))
    }
}

/// Helper to build a `VarId` cleanly in tests or FFI.
pub const fn var_id(raw: u32) -> VarId {
    VarId::new(raw)
}
