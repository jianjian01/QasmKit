//! Verified IR circuit handle, statistics, capabilities, and register metadata.

use qasmkit_common::{Diagnostic, Span, Version};
use qasmkit_ir::{
    BarrierTargets, ClassicalType, ClbitRef, Control, DepthEstimate, GateTarget, InlineBasis,
    InlineError, InlineOptions, IrBuilder, IrCapabilities, IrProfile, Modifier, Op, Param, QubitId,
    QubitOperand, QubitRegId, StandardGate, StatsOptions, VarId, VerifiedIr, VerifyOptions,
    analyze_stats, inline_gates,
};
use qasmkit_qasm2 as q2;
use qasmkit_qasm3 as q3;

use super::diagnostic::classify_error_phase;
use super::{
    DEFAULT_MAX_DIAGNOSTICS, ErrorPhase, QasmError, SourceSnapshot, VersionKind,
    checked_u64_to_u32, checked_u64_to_usize,
};

/// Parses a canonical [`StandardGate`] name (e.g. `"h"`, `"cx"`, `"rx"`, `"u"`).
pub fn parse_standard_gate(name: &str) -> Result<StandardGate, QasmError> {
    StandardGate::ALL
        .iter()
        .copied()
        .find(|g| g.canonical_name() == name)
        .ok_or_else(|| QasmError::invalid_input(format!("unknown standard gate `{name}`")))
}

/// Target gate basis for [`Circuit::inline_gates`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InlineBasisKind {
    /// Inline composite user gates while keeping standard and opaque calls.
    #[default]
    AllStandard,
    /// Inline and decompose into bare `{u, cx, gphase}`.
    UniversalUCx,
    /// Inline and allow only the listed canonical standard gate names.
    Custom(Vec<String>),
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

/// Gate modifier attached to a [`CircuitBuilder::gate`] call (outermost first).
#[derive(Clone, Debug, PartialEq)]
pub enum ModifierData {
    /// Hermitian adjoint (`inv @`).
    Inv,
    /// Matrix power (`pow(k) @`).
    Pow(f64),
    /// Positive controls (`ctrl @`).
    Ctrl(Vec<u32>),
    /// Negative controls (`negctrl @`).
    NegCtrl(Vec<u32>),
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
}

/// Coarse execution profile of a verified circuit (4 tiers matching [`IrProfile`]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum IrProfileKind {
    /// Pure unitary circuit (no measurement, reset, or control flow).
    PureUnitary,
    /// Static terminal-measurement circuit.
    Static,
    /// Circuit with branching, reset, or mid-circuit measurement.
    DynamicFeedback,
    /// Circuit requiring classical computation, dynamic angles, or general powers.
    FullHybrid,
}

impl IrProfileKind {
    /// Returns the canonical snake_case name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PureUnitary => "pure_unitary",
            Self::Static => "static",
            Self::DynamicFeedback => "dynamic_feedback",
            Self::FullHybrid => "full_hybrid",
        }
    }
}

impl From<IrProfile> for IrProfileKind {
    fn from(value: IrProfile) -> Self {
        match value {
            IrProfile::PureUnitary => Self::PureUnitary,
            IrProfile::Static => Self::Static,
            IrProfile::DynamicFeedback => Self::DynamicFeedback,
            IrProfile::FullHybrid => Self::FullHybrid,
        }
    }
}

/// Logical quantum depth estimate (exact for straight-line static circuits, else dynamic).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DepthEstimateData {
    /// Exact logical quantum layer count.
    Exact(u64),
    /// Non-static constructs prevent an exact straight-line layer count.
    Dynamic,
}

impl From<DepthEstimate> for DepthEstimateData {
    fn from(value: DepthEstimate) -> Self {
        match value {
            DepthEstimate::Exact(layers) => Self::Exact(layers),
            DepthEstimate::Dynamic => Self::Dynamic,
        }
    }
}

/// Quantum register range metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QregInfoData {
    /// Register name.
    pub name: String,
    /// First logical qubit index.
    pub offset: u32,
    /// Number of qubits in this register.
    pub length: u32,
}

/// Named gate occurrence count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateCountData {
    /// Canonical standard gate name or user gate name.
    pub name: String,
    /// Reachable invocation count.
    pub count: u64,
}

/// Complete syntactic and structural statistics matching [`qasmkit_ir::CircuitStats`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CircuitStatsData {
    /// Total logical qubits.
    pub num_qubits: u32,
    /// Number of quantum registers.
    pub num_qregs: u64,
    /// Total classical bits across all variables and registers.
    pub num_clbits: u64,
    /// Number of classical variables and registers.
    pub num_vars: u64,
    /// Number of composite user gate definitions.
    pub num_gate_defs: u64,
    /// Number of opaque gate definitions.
    pub num_opaque_defs: u64,
    /// Number of reachable basic blocks.
    pub num_blocks: u64,
    /// Total operations across reachable blocks.
    pub total_ops: u64,
    /// Reachable calls per standard gate.
    pub standard_gate_counts: Vec<GateCountData>,
    /// Reachable calls per user/opaque gate.
    pub user_gate_counts: Vec<GateCountData>,
    /// Reachable 1-qubit gate calls.
    pub single_qubit_gates: u64,
    /// Reachable 2-qubit gate calls.
    pub two_qubit_gates: u64,
    /// Reachable >=3-qubit gate calls.
    pub multi_qubit_gates: u64,
    /// Reachable `measure` operations.
    pub measure_count: u64,
    /// Reachable `reset` operations.
    pub reset_count: u64,
    /// Reachable `barrier` operations.
    pub barrier_count: u64,
    /// Reachable control-flow operations (`if`).
    pub control_flow_ops: u64,
    /// Logical quantum depth estimate.
    pub depth: DepthEstimateData,
    /// Execution profile tier.
    pub profile: IrProfileKind,
    /// Required capability names.
    pub requirements: Vec<String>,
}

/// Converts [`IrCapabilities`] into stable requirement names (matching Python binding).
pub fn capability_names(caps: IrCapabilities) -> Vec<String> {
    let flags = [
        (IrCapabilities::MEASURE, "measure"),
        (IrCapabilities::MID_CIRCUIT_MEASURE, "mid_circuit_measure"),
        (IrCapabilities::RESET, "reset"),
        (IrCapabilities::FORWARD_BRANCH, "forward_branch"),
        (IrCapabilities::ELSE_OR_SWITCH, "else_or_switch"),
        (IrCapabilities::CLASSICAL_COMPUTE, "classical_compute"),
        (IrCapabilities::DYNAMIC_ANGLES, "dynamic_angles"),
        (IrCapabilities::GATE_MODIFIERS, "gate_modifiers"),
        (IrCapabilities::USER_GATES, "user_gates"),
        (IrCapabilities::OPAQUE_GATES, "opaque_gates"),
        (IrCapabilities::GLOBAL_PHASE, "global_phase"),
        (IrCapabilities::HARDWARE_QUBITS, "hardware_qubits"),
        (IrCapabilities::GENERAL_POWER, "general_power"),
    ];
    flags
        .into_iter()
        .filter(|&(flag, _)| caps.contains(flag))
        .map(|(_, name)| name.to_string())
        .collect()
}

/// Verified circuit handle holding immutable [`VerifiedIr`] and optional [`SourceSnapshot`].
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

    /// Returns the 4-tier execution profile.
    pub fn profile(&self) -> IrProfileKind {
        self.ir.profile().into()
    }

    /// Returns the list of required capability names.
    pub fn requirements(&self) -> Vec<String> {
        capability_names(self.ir.capabilities())
    }

    /// Returns declared quantum register ranges.
    pub fn qregs(&self) -> Vec<QregInfoData> {
        self.ir
            .qregs()
            .iter()
            .map(|r| QregInfoData {
                name: r.name.clone(),
                offset: r.offset,
                length: r.len,
            })
            .collect()
    }

    /// Looks up the physical qubit binding for `logical`, or returns an error if out of range.
    pub fn physical_qubit(&self, logical: u32) -> Result<Option<u32>, QasmError> {
        if logical >= self.ir.num_qubits() {
            return Err(QasmError::invalid_input(format!(
                "logical qubit index {logical} out of range (num_qubits = {})",
                self.ir.num_qubits()
            )));
        }
        let idx = usize::try_from(logical)
            .map_err(|_| QasmError::invalid_input("logical qubit index exceeds platform range"))?;
        Ok(self.ir.hardware_qubits().get(idx).copied().flatten())
    }

    /// Computes syntactic and structural circuit statistics without expanding user gates.
    pub fn stats(&self, max_work: Option<u64>) -> Result<CircuitStatsData, QasmError> {
        let mut opts = StatsOptions::default();
        if let Some(limit) = max_work {
            opts.max_work = checked_u64_to_usize(limit, "stats.max_work")?;
        }
        let stats = analyze_stats(&self.ir, &opts).map_err(|err| {
            QasmError::from_diagnostics(
                ErrorPhase::Stats,
                &[err.to_diagnostic()],
                self.snapshot.as_ref(),
                DEFAULT_MAX_DIAGNOSTICS,
                false,
            )
        })?;

        let standard_gate_counts = stats
            .standard_gate_counts
            .into_iter()
            .map(|(gate, count)| GateCountData {
                name: gate.canonical_name().to_string(),
                count: count as u64,
            })
            .collect();
        let gates = self.ir.gates();
        let user_gate_counts = stats
            .user_gate_counts
            .into_iter()
            .map(|(gate_id, count)| {
                let name = gates
                    .get(gate_id.index())
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| format!("gate#{}", gate_id.index()));
                GateCountData {
                    name,
                    count: count as u64,
                }
            })
            .collect();

        Ok(CircuitStatsData {
            num_qubits: stats.num_qubits,
            num_qregs: stats.num_qregs as u64,
            num_clbits: stats.num_clbits,
            num_vars: stats.num_vars as u64,
            num_gate_defs: stats.num_gate_defs as u64,
            num_opaque_defs: stats.num_opaque_defs as u64,
            num_blocks: stats.num_blocks as u64,
            total_ops: stats.total_ops as u64,
            standard_gate_counts,
            user_gate_counts,
            single_qubit_gates: stats.single_qubit_gates as u64,
            two_qubit_gates: stats.two_qubit_gates as u64,
            multi_qubit_gates: stats.multi_qubit_gates as u64,
            measure_count: stats.measure_count as u64,
            reset_count: stats.reset_count as u64,
            barrier_count: stats.barrier_count as u64,
            control_flow_ops: stats.control_flow_ops as u64,
            depth: stats.depth.into(),
            profile: stats.profile.into(),
            requirements: capability_names(stats.capabilities),
        })
    }

    /// Inlines composite user gates and optionally decomposes into a target gate basis.
    pub fn inline_gates(&self, options: &InlineOptionsData) -> Result<Circuit, QasmError> {
        let mut opts = InlineOptions::default();
        opts.basis = match &options.basis {
            InlineBasisKind::AllStandard => InlineBasis::AllStandard,
            InlineBasisKind::UniversalUCx => InlineBasis::UniversalUCx,
            InlineBasisKind::Custom(names) => {
                let mut gates = Vec::new();
                gates
                    .try_reserve_exact(names.len())
                    .map_err(|_| QasmError::budget("cannot allocate custom basis buffer"))?;
                for name in names {
                    gates.push(parse_standard_gate(name)?);
                }
                InlineBasis::Custom(gates)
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
                    return Err(QasmError::invalid_input(
                        "to_qasm3 version must be `3.0` or `3.1`",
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

/// Programmatic IR circuit builder producing a sourceless verified [`Circuit`].
pub struct CircuitBuilder {
    inner: Option<IrBuilder>,
}

impl Default for CircuitBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl CircuitBuilder {
    /// Creates an empty circuit builder with a single entry block.
    pub fn new() -> Self {
        Self {
            inner: Some(IrBuilder::new()),
        }
    }

    fn inner_mut(&mut self) -> Result<&mut IrBuilder, QasmError> {
        self.inner
            .as_mut()
            .ok_or_else(|| QasmError::invalid_input("CircuitBuilder has already been built"))
    }

    fn inner_ref(&self) -> Result<&IrBuilder, QasmError> {
        self.inner
            .as_ref()
            .ok_or_else(|| QasmError::invalid_input("CircuitBuilder has already been built"))
    }

    /// Declares a quantum register and returns its register handle (`QubitRegId` raw index).
    pub fn add_qreg(&mut self, name: &str, length: u32) -> Result<u32, QasmError> {
        let id = self
            .inner_mut()?
            .add_qreg(name, length, Span::DUMMY)
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))?;
        checked_u64_to_u32(id.index() as u64, "qreg_id")
    }

    /// Resolves `(reg_id, index)` to a logical qubit index (`QubitId` raw index).
    pub fn qubit(&self, reg_id: u32, index: u32) -> Result<u32, QasmError> {
        let q = self
            .inner_ref()?
            .qubit(QubitRegId::new(reg_id), index, Span::DUMMY)
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::InvalidInput, &[err]))?;
        checked_u64_to_u32(q.index() as u64, "qubit_id")
    }

    /// Declares a scalar classical bit variable and returns its `VarId` raw index.
    pub fn add_bit(&mut self, name: &str) -> Result<u32, QasmError> {
        let id = self
            .inner_mut()?
            .add_bit(name, Span::DUMMY)
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))?;
        checked_u64_to_u32(id.index() as u64, "var_id")
    }

    /// Declares a classical bit register and returns its `VarId` raw index.
    pub fn add_bit_reg(&mut self, name: &str, length: u32) -> Result<u32, QasmError> {
        let id = self
            .inner_mut()?
            .add_bit_reg(name, length, Span::DUMMY)
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))?;
        checked_u64_to_u32(id.index() as u64, "var_id")
    }

    /// Appends a standard gate call with optional modifiers (`inv`, `pow`, `ctrl`, `negctrl`).
    pub fn gate(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: &[u32],
        modifiers: &[ModifierData],
    ) -> Result<(), QasmError> {
        let std_gate = parse_standard_gate(gate_name)?;
        for &p in params {
            if !p.is_finite() {
                return Err(QasmError::invalid_input("gate parameter must be finite"));
            }
        }
        let mut ir_params = Vec::new();
        ir_params
            .try_reserve_exact(params.len())
            .map_err(|_| QasmError::budget("cannot allocate gate parameters"))?;
        ir_params.extend(params.iter().copied().map(Param::Float));

        let mut ir_targets = Vec::new();
        ir_targets
            .try_reserve_exact(qubits.len())
            .map_err(|_| QasmError::budget("cannot allocate gate targets"))?;
        ir_targets.extend(
            qubits
                .iter()
                .copied()
                .map(|q| QubitOperand::Static(QubitId::new(q))),
        );

        let mut ir_modifiers = Vec::new();
        ir_modifiers
            .try_reserve_exact(modifiers.len())
            .map_err(|_| QasmError::budget("cannot allocate gate modifiers"))?;
        for m in modifiers {
            match m {
                ModifierData::Inv => ir_modifiers.push(Modifier::Inv),
                ModifierData::Pow(k) => {
                    if !k.is_finite() {
                        return Err(QasmError::invalid_input("pow exponent must be finite"));
                    }
                    ir_modifiers.push(Modifier::Pow(Param::Float(*k)));
                }
                ModifierData::Ctrl(ctrls) => {
                    if ctrls.is_empty() {
                        return Err(QasmError::invalid_input(
                            "ctrl modifier requires at least one control qubit",
                        ));
                    }
                    let mut group = Vec::new();
                    group
                        .try_reserve_exact(ctrls.len())
                        .map_err(|_| QasmError::budget("cannot allocate control qubits"))?;
                    group.extend(
                        ctrls
                            .iter()
                            .copied()
                            .map(|q| Control::positive(QubitOperand::Static(QubitId::new(q)))),
                    );
                    ir_modifiers.push(Modifier::Controls(group));
                }
                ModifierData::NegCtrl(ctrls) => {
                    if ctrls.is_empty() {
                        return Err(QasmError::invalid_input(
                            "negctrl modifier requires at least one control qubit",
                        ));
                    }
                    let mut group = Vec::new();
                    group
                        .try_reserve_exact(ctrls.len())
                        .map_err(|_| QasmError::budget("cannot allocate control qubits"))?;
                    group.extend(
                        ctrls
                            .iter()
                            .copied()
                            .map(|q| Control::negative(QubitOperand::Static(QubitId::new(q)))),
                    );
                    ir_modifiers.push(Modifier::Controls(group));
                }
            }
        }

        self.inner_mut()?
            .entry()
            .push(Op::GateCall {
                target: GateTarget::Standard(std_gate),
                modifiers: ir_modifiers,
                params: ir_params,
                targets: ir_targets,
                span: Span::DUMMY,
            })
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))?;
        Ok(())
    }

    /// Appends a measurement operation.
    ///
    /// - `var_id = None`: discard measurement outcome.
    /// - `var_id = Some(v), bit_index = None`: measure into scalar `Bit` variable `v`.
    /// - `var_id = Some(v), bit_index = Some(idx)`: measure into `BitReg` element `v[idx]`.
    pub fn measure(
        &mut self,
        qubit: u32,
        var_id: Option<u32>,
        bit_index: Option<u32>,
    ) -> Result<(), QasmError> {
        let q = QubitId::new(qubit);
        let builder = self.inner_mut()?;
        match (var_id, bit_index) {
            (None, Some(_)) => Err(QasmError::invalid_input(
                "bit_index cannot be specified without var_id",
            )),
            (None, None) => builder
                .entry()
                .measure(q, None, Span::DUMMY)
                .map(|_| ())
                .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err])),
            (Some(v), None) => builder
                .entry()
                .measure_var(q, VarId::new(v), Span::DUMMY)
                .map(|_| ())
                .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err])),
            (Some(v), Some(idx)) => builder
                .entry()
                .measure(q, Some(ClbitRef::new(VarId::new(v), idx)), Span::DUMMY)
                .map(|_| ())
                .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err])),
        }
    }

    /// Appends a `reset` operation on `qubit`.
    pub fn reset(&mut self, qubit: u32) -> Result<(), QasmError> {
        self.inner_mut()?
            .entry()
            .reset(QubitId::new(qubit), Span::DUMMY)
            .map(|_| ())
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))
    }

    /// Appends a `barrier` across all qubits (`None`) or the explicit `qubits` list (`Some`).
    pub fn barrier(&mut self, qubits: Option<&[u32]>) -> Result<(), QasmError> {
        let targets = match qubits {
            None => BarrierTargets::All,
            Some(qs) => {
                let mut list = Vec::new();
                list.try_reserve_exact(qs.len())
                    .map_err(|_| QasmError::budget("cannot allocate barrier targets"))?;
                list.extend(
                    qs.iter()
                        .copied()
                        .map(|q| QubitOperand::Static(QubitId::new(q))),
                );
                BarrierTargets::Qubits(list)
            }
        };
        self.inner_mut()?
            .entry()
            .barrier(targets, Span::DUMMY)
            .map(|_| ())
            .map_err(|err| ir_errors_to_qasm(ErrorPhase::Verify, &[err]))
    }

    /// Consumes this builder, verifies the IR under `options`, and returns a sourceless [`Circuit`].
    pub fn build(&mut self, options: Option<&VerifyOptionsData>) -> Result<Circuit, QasmError> {
        let mut opts = VerifyOptions::default();
        if let Some(o) = options {
            if let Some(v) = o.max_ops {
                opts.max_ops = checked_u64_to_usize(v, "verify.max_ops")?;
            }
            if let Some(v) = o.max_work {
                opts.max_work = checked_u64_to_usize(v, "verify.max_work")?;
            }
            if let Some(v) = o.max_operands {
                opts.max_operands = checked_u64_to_usize(v, "verify.max_operands")?;
            }
            if let Some(v) = o.max_expr_nodes {
                opts.max_expr_nodes = checked_u64_to_usize(v, "verify.max_expr_nodes")?;
            }
            if let Some(v) = o.max_expr_depth {
                opts.max_expr_depth = checked_u64_to_usize(v, "verify.max_expr_depth")?;
            }
        }
        let builder = self
            .inner
            .take()
            .ok_or_else(|| QasmError::invalid_input("CircuitBuilder has already been built"))?;
        let ir = builder
            .build_verified(&opts)
            .map_err(|errs| ir_errors_to_qasm(ErrorPhase::Verify, &errs))?;
        Ok(Circuit::from_verified(ir, None))
    }
}

fn ir_errors_to_qasm(default_phase: ErrorPhase, errors: &[qasmkit_ir::IrError]) -> QasmError {
    let diags: Vec<Diagnostic> = errors
        .iter()
        .map(qasmkit_ir::IrError::to_diagnostic)
        .collect();
    let phase = if errors.iter().any(|e| e.code == "IR001") {
        ErrorPhase::Budget
    } else {
        default_phase
    };
    QasmError::from_diagnostics(phase, &diags, None, DEFAULT_MAX_DIAGNOSTICS, false)
}
