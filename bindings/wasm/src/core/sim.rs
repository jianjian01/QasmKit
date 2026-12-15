//! Simulator facade with WASM32 memory/output guardrails.

use std::collections::HashSet;
use std::fmt::Write as _;

use qasmkit_ir::{ExprId, ExprNode, Op, Param, VerifiedIr};
use qasmkit_sim::{
    CompileOptions, ExecutionPlan as CorePlan, OutputKind, ParameterSlot,
    ParameterizedPlan as CoreParameterizedPlan, Pauli, PauliTerm, Precision, ResourceEstimate,
    ResourceLimits, RunOptions, SampleResult as CoreSampleResult, SamplingAlgorithm, SimError,
    Simulator as CoreSimulator, Statevector as CoreStatevector, Statevector32 as CoreStatevector32,
};

use super::ir::{Circuit, parse_standard_gate};
use super::{
    DEFAULT_MAX_DIAGNOSTICS, DEFAULT_SIM_MAX_BYTES, DEFAULT_SIM_MAX_EXECUTION_WORK,
    DEFAULT_SIM_MAX_OUTPUT_BYTES, DEFAULT_SIM_MAX_SHOTS, DEFAULT_SIM_MAX_THREADS, ErrorPhase,
    QasmError, SourceSnapshot, checked_u64_to_u32, checked_u64_to_usize,
};

/// Floating-point amplitude precision.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PrecisionKind {
    /// 64-bit IEEE-754 double precision (`f64`, 16 bytes/amplitude).
    #[default]
    Double,
    /// 32-bit IEEE-754 single precision (`f32`, 8 bytes/amplitude).
    Single,
}

impl PrecisionKind {
    /// Returns `"double"` or `"single"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Double => "double",
            Self::Single => "single",
        }
    }
}

impl From<PrecisionKind> for Precision {
    fn from(value: PrecisionKind) -> Self {
        match value {
            PrecisionKind::Double => Self::Double,
            PrecisionKind::Single => Self::Single,
        }
    }
}

impl From<Precision> for PrecisionKind {
    fn from(value: Precision) -> Self {
        match value {
            Precision::Double => Self::Double,
            Precision::Single => Self::Single,
        }
    }
}

/// Target execution output kind for [`Simulator::compile`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OutputKindValue {
    /// Statevector / expectation value execution.
    Statevector,
    /// Statevector-based classical sampling.
    Samples,
    /// Clifford stabilizer tableau sampling.
    StabilizerSamples,
}

impl OutputKindValue {
    /// Returns `"statevector"`, `"samples"`, or `"stabilizer_samples"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Statevector => "statevector",
            Self::Samples => "samples",
            Self::StabilizerSamples => "stabilizer_samples",
        }
    }
}

impl From<OutputKindValue> for OutputKind {
    fn from(value: OutputKindValue) -> Self {
        match value {
            OutputKindValue::Statevector => Self::Statevector,
            OutputKindValue::Samples => Self::Samples,
            OutputKindValue::StabilizerSamples => Self::StabilizerSamples,
        }
    }
}

/// Sampling backend selection for [`Simulator::sample`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum SampleAlgorithmRequest {
    /// Automatically choose stabilizer or statevector sampling (`sample_auto`).
    #[default]
    Auto,
    /// Force statevector sampling (`sample`).
    Statevector,
    /// Force Clifford stabilizer sampling (`sample_stabilizer`).
    Stabilizer,
}

/// Single-qubit Pauli operator.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PauliKind {
    /// Identity `I`.
    I,
    /// Pauli `X`.
    X,
    /// Pauli `Y`.
    Y,
    /// Pauli `Z`.
    Z,
}

impl From<PauliKind> for Pauli {
    fn from(value: PauliKind) -> Self {
        match value {
            PauliKind::I => Self::I,
            PauliKind::X => Self::X,
            PauliKind::Y => Self::Y,
            PauliKind::Z => Self::Z,
        }
    }
}

/// One weighted tensor-product Pauli observable term.
#[derive(Clone, Debug, PartialEq)]
pub struct PauliTermInput {
    /// Real scalar coefficient.
    pub coeff: f64,
    /// `(qubit_index, pauli_op)` factors.
    pub ops: Vec<(u32, PauliKind)>,
}

/// Compilation options mapped to [`qasmkit_sim::CompileOptions`].
#[derive(Clone, Debug, Default)]
pub struct SimCompileOptions {
    /// Amplitude precision.
    pub precision: Option<PrecisionKind>,
    /// Adjacent gate fusion.
    pub fusion: Option<bool>,
    /// Prefix state caching.
    pub cache_prefix: Option<bool>,
    /// Shared terminal Clifford stabilizer projection.
    pub stabilizer_joint: Option<bool>,
    /// Compress unreferenced qubits for sampling.
    pub compress_qubits: Option<bool>,
    /// Independent sampling of disconnected static components.
    pub split_components: Option<bool>,
    /// Maximum lowered instructions.
    pub max_instructions: Option<u64>,
    /// Maximum compilation work budget.
    pub max_work: Option<u64>,
}

/// Resource limits mapped to [`qasmkit_sim::ResourceLimits`] with WASM32 defaults.
#[derive(Clone, Debug, Default)]
pub struct SimResourceLimits {
    /// Requested thread count (always clamped to 1 on wasm targets).
    pub max_threads: Option<u32>,
    /// Maximum simultaneously live managed bytes (default `256 MiB`).
    pub max_bytes: Option<u64>,
    /// Maximum sampling shots (default `1_000_000`).
    pub max_shots: Option<u64>,
    /// Maximum single output bytes (default `64 MiB`).
    pub max_output_bytes: Option<u64>,
    /// Maximum estimated execution work (default `1 << 30`).
    pub max_execution_work: Option<u64>,
}

/// Per-call sampling options mapped to [`qasmkit_sim::RunOptions`].
#[derive(Clone, Copy, Debug)]
pub struct SimRunOptions {
    /// Number of shots (must be >= 1).
    pub shots: u64,
    /// Root Philox RNG seed (default `0`).
    pub seed: u64,
    /// Whether to retain per-shot outcomes in `memory` (default `false`).
    pub memory: bool,
}

impl Default for SimRunOptions {
    fn default() -> Self {
        Self {
            shots: 1,
            seed: 0,
            memory: false,
        }
    }
}

/// Classical register layout entry in a [`SampleResultData`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassicalRegisterLayoutData {
    /// Variable/register name.
    pub name: String,
    /// Bit offset from least-significant bit.
    pub offset: u64,
    /// Bit width.
    pub width: u64,
}

/// Execution metadata for a sampling run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleMetadataData {
    /// Precision used during execution.
    pub precision: PrecisionKind,
    /// Execution thread count.
    pub threads: u32,
    /// Requested shots.
    pub shots: u64,
    /// Root RNG seed.
    pub seed: u64,
    /// RNG stream version identifier.
    pub rng: String,
    /// Selected sampling algorithm name.
    pub algorithm: String,
    /// Logical circuit qubit count.
    pub num_qubits: u32,
    /// Largest simulated width in qubits.
    pub execution_width: u32,
    /// Number of circuit evolutions performed.
    pub evolutions: u64,
}

/// Classical sampling result with layout, counts, optional per-shot memory, and metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleResultData {
    /// Classical register layout in IR declaration order.
    pub layout: Vec<ClassicalRegisterLayoutData>,
    /// `(msb_first_bitstring, count)` pairs in order of first occurrence.
    pub counts: Vec<(String, u64)>,
    /// Optional per-shot bitstrings in shot order.
    pub memory: Option<Vec<String>>,
    /// Execution and reproducibility metadata.
    pub metadata: SampleMetadataData,
}

/// Compiled execution plan handle caching binding-level metadata (`output_kind`, `num_clbits`).
pub struct ExecutionPlan {
    plan: CorePlan,
    output_kind: OutputKindValue,
    num_clbits: u64,
    snapshot: Option<SourceSnapshot>,
}

impl ExecutionPlan {
    /// Returns the output kind this plan was compiled for.
    pub fn output_kind(&self) -> OutputKindValue {
        self.output_kind
    }

    /// Returns total logical qubits.
    pub fn num_qubits(&self) -> u32 {
        self.plan.num_qubits() as u32
    }

    /// Returns total declared classical bits.
    pub fn num_clbits(&self) -> u64 {
        self.num_clbits
    }

    /// Returns the execution width in qubits.
    pub fn execution_width(&self) -> u32 {
        self.plan.execution_width() as u32
    }

    /// Returns the amplitude precision of this plan.
    pub fn precision(&self) -> PrecisionKind {
        self.plan.compile_options().precision.into()
    }
}

/// Pre-allocation resource cost estimate matching [`qasmkit_sim::ResourceEstimate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceEstimateData {
    /// Amplitude precision.
    pub precision: PrecisionKind,
    /// Maximum concurrent execution threads.
    pub threads: u32,
    /// Worker buffer bytes.
    pub worker_bytes: u64,
    /// Prefix cache bytes.
    pub prefix_bytes: u64,
    /// Immutable plan bytes.
    pub plan_bytes: u64,
    /// Statevector buffer bytes.
    pub state_bytes: u64,
    /// Sampling shots (0 for statevector execution).
    pub shots: u64,
    /// Selected sampling algorithm, if applicable.
    pub algorithm: Option<String>,
    /// Classical trajectory bytes.
    pub classical_bytes: u64,
    /// Measurement table / batch bytes.
    pub measurement_bytes: u64,
    /// Temporary count index bytes.
    pub index_bytes: u64,
    /// Classical register layout bytes.
    pub layout_bytes: u64,
    /// Worst-case count storage bytes.
    pub counts_bytes: u64,
    /// Optional per-shot memory bytes.
    pub memory_bytes: u64,
    /// Combined output bytes.
    pub output_bytes: u64,
    /// Peak simultaneously live managed bytes.
    pub peak_bytes: u64,
    /// Estimated execution work units.
    pub execution_work: u64,
    /// Whether this estimate satisfies the effective resource limits.
    pub within_limits: bool,
}

impl ResourceEstimateData {
    fn from_core(est: ResourceEstimate) -> Result<Self, QasmError> {
        Ok(Self {
            precision: est.precision.into(),
            threads: checked_u64_to_u32(est.threads as u64, "estimate.threads")?,
            worker_bytes: est.worker_bytes,
            prefix_bytes: est.prefix_bytes,
            plan_bytes: est.plan_bytes,
            state_bytes: est.state_bytes,
            shots: est.shots,
            algorithm: est.algorithm.map(|a| algorithm_name(a).to_string()),
            classical_bytes: est.classical_bytes,
            measurement_bytes: est.measurement_bytes,
            index_bytes: est.index_bytes,
            layout_bytes: est.layout_bytes,
            counts_bytes: est.counts_bytes,
            memory_bytes: est.memory_bytes,
            output_bytes: est.output_bytes,
            peak_bytes: est.peak_bytes,
            execution_work: est.execution_work,
            within_limits: est.check().is_ok(),
        })
    }
}

/// Reusable parameterized execution plan indexed by deterministically discovered parameter slots.
pub struct ParameterizedPlan {
    inner: CoreParameterizedPlan,
    slots: Vec<ParameterSlot>,
    output_kind: OutputKindValue,
    num_clbits: u64,
    snapshot: Option<SourceSnapshot>,
}

impl ParameterizedPlan {
    /// Returns the number of discovered bindable floating-point parameter slots.
    pub fn num_parameters(&self) -> u32 {
        self.slots.len() as u32
    }

    /// Returns the output kind this plan was compiled for.
    pub fn output_kind(&self) -> OutputKindValue {
        self.output_kind
    }

    /// Returns total logical qubits.
    pub fn num_qubits(&self) -> u32 {
        self.inner.plan().num_qubits() as u32
    }

    /// Returns total declared classical bits.
    pub fn num_clbits(&self) -> u64 {
        self.num_clbits
    }

    /// Returns the amplitude precision of this plan.
    pub fn precision(&self) -> PrecisionKind {
        self.inner.plan().compile_options().precision.into()
    }

    /// Updates all parameter slots in place with `values` (length must equal `num_parameters()`).
    pub fn bind(&mut self, values: &[f64]) -> Result<(), QasmError> {
        if values.len() != self.slots.len() {
            return Err(QasmError::invalid_input(format!(
                "expected {} parameter values, got {}",
                self.slots.len(),
                values.len()
            )));
        }
        for &v in values {
            if !v.is_finite() {
                return Err(QasmError::invalid_input("parameter value must be finite"));
            }
        }
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(self.slots.len())
            .map_err(|_| QasmError::budget("cannot allocate parameter bindings buffer"))?;
        for (&slot, &val) in self.slots.iter().zip(values.iter()) {
            bindings.push((slot, val));
        }
        self.inner
            .bind(&bindings)
            .map(|_| ())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, self.snapshot.as_ref()))
    }
}

fn build_resource_limits(limits: Option<&SimResourceLimits>) -> Result<ResourceLimits, QasmError> {
    let mut core_limits = ResourceLimits::default();
    core_limits.max_threads = DEFAULT_SIM_MAX_THREADS;
    core_limits.max_bytes = DEFAULT_SIM_MAX_BYTES;
    core_limits.max_shots = DEFAULT_SIM_MAX_SHOTS;
    core_limits.max_output_bytes = DEFAULT_SIM_MAX_OUTPUT_BYTES;
    core_limits.max_execution_work = DEFAULT_SIM_MAX_EXECUTION_WORK;

    if let Some(l) = limits {
        if let Some(threads) = l.max_threads {
            if threads == 0 {
                return Err(QasmError::invalid_input("max_threads must be positive"));
            }
            core_limits.max_threads = if cfg!(target_family = "wasm") {
                1
            } else {
                threads as usize
            };
        }
        if let Some(v) = l.max_bytes {
            core_limits.max_bytes = v;
        }
        if let Some(v) = l.max_shots {
            core_limits.max_shots = v;
        }
        if let Some(v) = l.max_output_bytes {
            core_limits.max_output_bytes = v;
        }
        if let Some(v) = l.max_execution_work {
            core_limits.max_execution_work = v;
        }
    }
    Ok(core_limits)
}

/// Discovers bindable floating-point parameter slots in deterministic entry-block order.
fn discover_parameter_slots(ir: &VerifiedIr) -> Result<Vec<ParameterSlot>, QasmError> {
    let entry = ir.entry();
    let ops = &ir.blocks()[entry.index()].ops;
    let exprs = ir.exprs();
    let mut slots = Vec::new();
    let mut seen_exprs = HashSet::new();

    for (op_idx, op) in ops.iter().enumerate() {
        let Op::GateCall { params, .. } = op else {
            continue;
        };
        for (param_idx, param) in params.iter().enumerate() {
            match *param {
                Param::Float(_) => {
                    slots.push(ParameterSlot::Gate {
                        block: entry,
                        operation: op_idx,
                        parameter: param_idx,
                    });
                }
                Param::Expr(root_id) => {
                    collect_expr_float_slots(root_id, exprs, &mut seen_exprs, &mut slots)?;
                }
            }
        }
    }
    if u32::try_from(slots.len()).is_err() {
        return Err(QasmError::budget("parameter slot count exceeds u32 range"));
    }
    Ok(slots)
}

fn collect_expr_float_slots(
    root: ExprId,
    exprs: &[ExprNode],
    seen: &mut HashSet<ExprId>,
    slots: &mut Vec<ParameterSlot>,
) -> Result<(), QasmError> {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = exprs.get(id.index()) else {
            continue;
        };
        match node {
            ExprNode::Float(..) => {
                if seen.insert(id) {
                    slots.push(ParameterSlot::Expression(id));
                }
            }
            ExprNode::Unary { operand, .. } => {
                stack.push(*operand);
            }
            ExprNode::Binary { lhs, rhs, .. } => {
                // Push rhs first so lhs is visited first (left-to-right DFS).
                stack.push(*rhs);
                stack.push(*lhs);
            }
            ExprNode::MathCall { args, .. } => {
                for &arg in args.iter().rev() {
                    stack.push(arg);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Stateful simulator handle with WASM32 default resource limits.
pub struct Simulator {
    inner: CoreSimulator,
    max_output_bytes: u64,
    max_execution_work: u64,
}

impl Simulator {
    /// Constructs a new simulator with optional compilation options and resource limits.
    pub fn new(
        compile: Option<&SimCompileOptions>,
        limits: Option<&SimResourceLimits>,
    ) -> Result<Self, QasmError> {
        let mut core_compile = CompileOptions::default();
        if let Some(c) = compile {
            if let Some(p) = c.precision {
                core_compile.precision = p.into();
            }
            if let Some(v) = c.fusion {
                core_compile.fusion = v;
            }
            if let Some(v) = c.cache_prefix {
                core_compile.cache_prefix = v;
            }
            if let Some(v) = c.stabilizer_joint {
                core_compile.stabilizer_joint = v;
            }
            if let Some(v) = c.compress_qubits {
                core_compile.compress_qubits = v;
            }
            if let Some(v) = c.split_components {
                core_compile.split_components = v;
            }
            if let Some(v) = c.max_instructions {
                core_compile.max_instructions =
                    checked_u64_to_usize(v, "compile.max_instructions")?;
            }
            if let Some(v) = c.max_work {
                core_compile.max_work = checked_u64_to_usize(v, "compile.max_work")?;
            }
        }

        let core_limits = build_resource_limits(limits)?;
        let max_output_bytes = core_limits.max_output_bytes;
        let max_execution_work = core_limits.max_execution_work;
        Ok(Self {
            inner: CoreSimulator::new(core_compile, core_limits),
            max_output_bytes,
            max_execution_work,
        })
    }

    /// Compiles a verified circuit into a reusable [`ExecutionPlan`].
    pub fn compile(
        &self,
        circuit: &Circuit,
        output: OutputKindValue,
    ) -> Result<ExecutionPlan, QasmError> {
        let plan = self
            .inner
            .compile(circuit.verified_ir(), output.into())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Compile, err, circuit.snapshot()))?;
        Ok(ExecutionPlan {
            plan,
            output_kind: output,
            num_clbits: circuit.num_clbits(),
            snapshot: circuit.snapshot().cloned(),
        })
    }

    /// Samples a compiled [`ExecutionPlan`].
    pub fn run(
        &self,
        plan: &ExecutionPlan,
        options: SimRunOptions,
    ) -> Result<SampleResultData, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .run(&plan.plan, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        convert_sample_result(result, self.max_output_bytes)
    }

    /// Compiles and samples a [`Circuit`] using `auto`, `statevector`, or `stabilizer`.
    pub fn sample(
        &self,
        circuit: &Circuit,
        options: SimRunOptions,
        algorithm: SampleAlgorithmRequest,
    ) -> Result<SampleResultData, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let ir = circuit.verified_ir();
        let result = match algorithm {
            SampleAlgorithmRequest::Auto => self.inner.sample_auto(ir, &run_opts),
            SampleAlgorithmRequest::Statevector => self.inner.sample(ir, &run_opts),
            SampleAlgorithmRequest::Stabilizer => self.inner.sample_stabilizer(ir, &run_opts),
        }
        .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, circuit.snapshot()))?;
        convert_sample_result(result, self.max_output_bytes)
    }

    /// Evaluates the expectation value `<psi|H|psi>` of a compiled statevector plan.
    pub fn expectation(
        &self,
        plan: &ExecutionPlan,
        terms: &[PauliTermInput],
    ) -> Result<f64, QasmError> {
        if plan.output_kind != OutputKindValue::Statevector {
            return Err(QasmError::invalid_input(
                "expectation requires an ExecutionPlan compiled with output kind `statevector`",
            ));
        }
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&plan.plan, &core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Estimates pre-allocation resource costs for a compiled plan.
    pub fn estimate_resources(
        &self,
        plan: &ExecutionPlan,
    ) -> Result<ResourceEstimateData, QasmError> {
        let est = self
            .inner
            .estimate_resources(&plan.plan)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        ResourceEstimateData::from_core(est)
    }

    /// Estimates pre-allocation resource costs for sampling a compiled plan with `options`.
    pub fn estimate_run_resources(
        &self,
        plan: &ExecutionPlan,
        options: SimRunOptions,
    ) -> Result<ResourceEstimateData, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let est = self
            .inner
            .estimate_run_resources(&plan.plan, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        ResourceEstimateData::from_core(est)
    }

    /// Evaluates the same Pauli observable across multiple compiled statevector plans.
    pub fn expectation_batch(
        &self,
        plans: &[&ExecutionPlan],
        terms: &[PauliTermInput],
    ) -> Result<Vec<f64>, QasmError> {
        for plan in plans {
            if plan.output_kind != OutputKindValue::Statevector {
                return Err(QasmError::invalid_input(
                    "expectation_batch requires every ExecutionPlan to have output kind `statevector`",
                ));
            }
        }
        let core_terms = convert_pauli_terms(terms)?;
        let mut core_plans = Vec::new();
        core_plans
            .try_reserve_exact(plans.len())
            .map_err(|_| QasmError::budget("cannot allocate plan slice buffer"))?;
        for plan in plans {
            core_plans.push(&plan.plan);
        }
        self.inner
            .expectation_batch(&core_plans, &core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Compiles a static standard-gate circuit into a reusable [`ParameterizedPlan`].
    pub fn compile_parameterized(
        &self,
        circuit: &Circuit,
        output: OutputKindValue,
    ) -> Result<ParameterizedPlan, QasmError> {
        let ir = circuit.verified_ir();
        let slots = discover_parameter_slots(ir)?;
        let inner = self
            .inner
            .compile_parameterized(ir, output.into())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Compile, err, circuit.snapshot()))?;
        Ok(ParameterizedPlan {
            inner,
            slots,
            output_kind: output,
            num_clbits: circuit.num_clbits(),
            snapshot: circuit.snapshot().cloned(),
        })
    }

    /// Samples a compiled [`ParameterizedPlan`] using its currently bound parameter values.
    pub fn run_parameterized(
        &self,
        plan: &ParameterizedPlan,
        options: SimRunOptions,
    ) -> Result<SampleResultData, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .run(plan.inner.plan(), &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        convert_sample_result(result, self.max_output_bytes)
    }

    /// Evaluates `<psi|H|psi>` on a [`ParameterizedPlan`] using its currently bound parameter values.
    pub fn expectation_parameterized(
        &self,
        plan: &ParameterizedPlan,
        terms: &[PauliTermInput],
    ) -> Result<f64, QasmError> {
        if plan.output_kind != OutputKindValue::Statevector {
            return Err(QasmError::invalid_input(
                "expectation_parameterized requires output kind `statevector`",
            ));
        }
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(plan.inner.plan(), &core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Sweeps a flattened row-major matrix of parameter sets `[set0..., set1..., ...]`
    /// and returns one expectation value per parameter set.
    pub fn sweep_expectation(
        &self,
        plan: &mut ParameterizedPlan,
        flat_params: &[f64],
        terms: &[PauliTermInput],
    ) -> Result<Vec<f64>, QasmError> {
        if plan.output_kind != OutputKindValue::Statevector {
            return Err(QasmError::invalid_input(
                "sweep_expectation requires a ParameterizedPlan compiled with output kind `statevector`",
            ));
        }
        let n_params = plan.slots.len();
        if n_params == 0 {
            if flat_params.is_empty() {
                return Ok(Vec::new());
            }
            return Err(QasmError::invalid_input(
                "circuit has 0 parameter slots, cannot sweep non-empty flat_params",
            ));
        }
        if !flat_params.len().is_multiple_of(n_params) {
            return Err(QasmError::invalid_input(format!(
                "flat_params length {} is not a multiple of num_parameters ({n_params})",
                flat_params.len()
            )));
        }
        let num_sets = flat_params.len() / n_params;
        let out_bytes = (num_sets as u64)
            .checked_mul(size_of::<f64>() as u64)
            .ok_or_else(|| QasmError::budget("sweep_expectation output size overflow"))?;
        if out_bytes > self.max_output_bytes {
            return Err(QasmError::budget(format!(
                "sweep_expectation output requires {out_bytes} bytes, exceeding max_output_bytes ({})",
                self.max_output_bytes
            )));
        }
        let est = self
            .inner
            .estimate_resources(plan.inner.plan())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        let per_set_work = est.execution_work.max(1);
        let total_work = (num_sets as u64)
            .checked_mul(per_set_work)
            .ok_or_else(|| QasmError::budget("sweep_expectation cumulative work overflow"))?;
        if total_work > self.max_execution_work {
            return Err(QasmError::budget(format!(
                "sweep_expectation cumulative work {total_work} ({num_sets} sets x {per_set_work}) exceeds max_execution_work ({})",
                self.max_execution_work
            )));
        }
        let core_terms = convert_pauli_terms(terms)?;
        let mut results = Vec::new();
        results
            .try_reserve_exact(num_sets)
            .map_err(|_| QasmError::budget("cannot allocate sweep results buffer"))?;
        for chunk in flat_params.chunks_exact(n_params) {
            plan.bind(chunk)?;
            let val = self
                .inner
                .expectation(plan.inner.plan(), &core_terms)
                .map_err(|err| {
                    sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref())
                })?;
            results.push(val);
        }
        Ok(results)
    }
}

/// Direct double-precision (`f64`) statevector handle with explicit WASM32 memory/output guardrails.
pub struct Statevector {
    inner: CoreStatevector,
    limits: ResourceLimits,
}

impl Statevector {
    /// Allocates the `|0...0>` basis state for `num_qubits`.
    pub fn zero(num_qubits: u32, limits: Option<&SimResourceLimits>) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        let n = usize::try_from(num_qubits)
            .map_err(|_| QasmError::invalid_input("num_qubits exceeds platform range"))?;
        let inner = CoreStatevector::zero_with_limits(n, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self {
            inner,
            limits: core_limits,
        })
    }

    /// Returns the number of qubits.
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits() as u32
    }

    /// Returns the number of amplitudes (`2^num_qubits`).
    pub fn num_amplitudes(&self) -> usize {
        self.inner.amplitudes().len()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: &[u32],
    ) -> Result<(), QasmError> {
        let gate = parse_standard_gate(gate_name)?;
        let targets = convert_qubit_indices(qubits)?;
        self.inner
            .apply(gate, params, &targets)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: u32, threshold: f64) -> Result<bool, QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_input("qubit index exceeds platform range"))?;
        self.inner
            .measure(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: u32, threshold: f64) -> Result<(), QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_input("qubit index exceeds platform range"))?;
        self.inner
            .reset(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(
        &self,
        qubits: &[u32],
        options: SimRunOptions,
    ) -> Result<SampleResultData, QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .sample(&targets, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        convert_sample_result(result, self.limits.max_output_bytes)
    }

    /// Returns the computational-basis probability at `basis_index`.
    pub fn probability(&self, basis_index: u64) -> Result<f64, QasmError> {
        let idx = checked_u64_to_usize(basis_index, "basis_index")?;
        self.inner
            .probability(idx)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Returns all computational-basis probabilities in ascending basis order.
    pub fn probabilities(&self) -> Result<Vec<f64>, QasmError> {
        self.inner
            .probabilities()
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Returns interleaved `[re0, im0, re1, im1, ...]` amplitudes after checking output & peak budgets.
    pub fn amplitudes_interleaved(&self) -> Result<Vec<f64>, QasmError> {
        let amps = self.inner.amplitudes();
        let len = amps
            .len()
            .checked_mul(2)
            .ok_or_else(|| QasmError::budget("amplitude output length overflow"))?;
        let out_bytes = (len as u64)
            .checked_mul(size_of::<f64>() as u64)
            .ok_or_else(|| QasmError::budget("amplitude output byte size overflow"))?;
        let state_bytes = (amps.len() as u64).saturating_mul(16);
        let peak = state_bytes
            .checked_add(out_bytes)
            .ok_or_else(|| QasmError::budget("amplitude peak byte size overflow"))?;
        if out_bytes > self.limits.max_output_bytes {
            return Err(QasmError::budget(format!(
                "amplitudes output requires {out_bytes} bytes, exceeding max_output_bytes ({})",
                self.limits.max_output_bytes
            )));
        }
        if peak > self.limits.max_bytes {
            return Err(QasmError::budget(format!(
                "amplitudes copy requires {peak} peak bytes, exceeding max_bytes ({})",
                self.limits.max_bytes
            )));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| QasmError::budget("cannot allocate interleaved amplitudes buffer"))?;
        for z in amps {
            out.push(z.re);
            out.push(z.im);
        }
        Ok(out)
    }

    /// Writes interleaved `[re0, im0, ...]` directly into caller-provided `dst` without allocating.
    pub fn write_amplitudes_into(&self, dst: &mut [f64]) -> Result<usize, QasmError> {
        let amps = self.inner.amplitudes();
        let needed = amps
            .len()
            .checked_mul(2)
            .ok_or_else(|| QasmError::budget("amplitude length overflow"))?;
        if dst.len() < needed {
            return Err(QasmError::invalid_input(format!(
                "destination buffer length {} is smaller than required {needed}",
                dst.len()
            )));
        }
        for (i, z) in amps.iter().enumerate() {
            dst[2 * i] = z.re;
            dst[2 * i + 1] = z.im;
        }
        Ok(needed)
    }

    /// Writes computational-basis probabilities directly into caller-provided `dst` without allocating.
    pub fn write_probabilities_into(&self, dst: &mut [f64]) -> Result<usize, QasmError> {
        let amps = self.inner.amplitudes();
        let needed = amps.len();
        if dst.len() < needed {
            return Err(QasmError::invalid_input(format!(
                "destination buffer length {} is smaller than required {needed}",
                dst.len()
            )));
        }
        for (slot, z) in dst.iter_mut().zip(amps.iter()) {
            *slot = z.norm_squared();
        }
        Ok(needed)
    }

    /// Evaluates the Pauli observable expectation value `<psi|H|psi>`.
    pub fn expectation(&self, terms: &[PauliTermInput]) -> Result<f64, QasmError> {
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }
}

/// Direct single-precision (`f32`) statevector handle with explicit WASM32 memory/output guardrails.
pub struct Statevector32 {
    inner: CoreStatevector32,
    limits: ResourceLimits,
}

impl Statevector32 {
    /// Allocates the `|0...0>` basis state for `num_qubits`.
    pub fn zero(num_qubits: u32, limits: Option<&SimResourceLimits>) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        let n = usize::try_from(num_qubits)
            .map_err(|_| QasmError::invalid_input("num_qubits exceeds platform range"))?;
        let inner = CoreStatevector32::zero_with_limits(n, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self {
            inner,
            limits: core_limits,
        })
    }

    /// Returns the number of qubits.
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits() as u32
    }

    /// Returns the number of amplitudes (`2^num_qubits`).
    pub fn num_amplitudes(&self) -> usize {
        self.inner.amplitudes().len()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: &[u32],
    ) -> Result<(), QasmError> {
        let gate = parse_standard_gate(gate_name)?;
        let targets = convert_qubit_indices(qubits)?;
        self.inner
            .apply(gate, params, &targets)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: u32, threshold: f64) -> Result<bool, QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_input("qubit index exceeds platform range"))?;
        self.inner
            .measure(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: u32, threshold: f64) -> Result<(), QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_input("qubit index exceeds platform range"))?;
        self.inner
            .reset(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(
        &self,
        qubits: &[u32],
        options: SimRunOptions,
    ) -> Result<SampleResultData, QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .sample(&targets, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        convert_sample_result(result, self.limits.max_output_bytes)
    }

    /// Returns the computational-basis probability at `basis_index`.
    pub fn probability(&self, basis_index: u64) -> Result<f64, QasmError> {
        let idx = checked_u64_to_usize(basis_index, "basis_index")?;
        self.inner
            .probability(idx)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Returns all computational-basis probabilities in ascending basis order.
    pub fn probabilities(&self) -> Result<Vec<f64>, QasmError> {
        self.inner
            .probabilities()
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Returns interleaved `[re0, im0, re1, im1, ...]` amplitudes (`f32`) after checking output & peak budgets.
    pub fn amplitudes_interleaved(&self) -> Result<Vec<f32>, QasmError> {
        let amps = self.inner.amplitudes();
        let len = amps
            .len()
            .checked_mul(2)
            .ok_or_else(|| QasmError::budget("amplitude output length overflow"))?;
        let out_bytes = (len as u64)
            .checked_mul(size_of::<f32>() as u64)
            .ok_or_else(|| QasmError::budget("amplitude output byte size overflow"))?;
        let state_bytes = (amps.len() as u64).saturating_mul(8);
        let peak = state_bytes
            .checked_add(out_bytes)
            .ok_or_else(|| QasmError::budget("amplitude peak byte size overflow"))?;
        if out_bytes > self.limits.max_output_bytes {
            return Err(QasmError::budget(format!(
                "amplitudes output requires {out_bytes} bytes, exceeding max_output_bytes ({})",
                self.limits.max_output_bytes
            )));
        }
        if peak > self.limits.max_bytes {
            return Err(QasmError::budget(format!(
                "amplitudes copy requires {peak} peak bytes, exceeding max_bytes ({})",
                self.limits.max_bytes
            )));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| QasmError::budget("cannot allocate interleaved amplitudes buffer"))?;
        for z in amps {
            out.push(z.re);
            out.push(z.im);
        }
        Ok(out)
    }

    /// Writes interleaved `[re0, im0, ...]` (`f32`) directly into caller-provided `dst` without allocating.
    pub fn write_amplitudes_into(&self, dst: &mut [f32]) -> Result<usize, QasmError> {
        let amps = self.inner.amplitudes();
        let needed = amps
            .len()
            .checked_mul(2)
            .ok_or_else(|| QasmError::budget("amplitude length overflow"))?;
        if dst.len() < needed {
            return Err(QasmError::invalid_input(format!(
                "destination buffer length {} is smaller than required {needed}",
                dst.len()
            )));
        }
        for (i, z) in amps.iter().enumerate() {
            dst[2 * i] = z.re;
            dst[2 * i + 1] = z.im;
        }
        Ok(needed)
    }

    /// Writes computational-basis probabilities directly into caller-provided `dst` without allocating.
    pub fn write_probabilities_into(&self, dst: &mut [f64]) -> Result<usize, QasmError> {
        let amps = self.inner.amplitudes();
        let needed = amps.len();
        if dst.len() < needed {
            return Err(QasmError::invalid_input(format!(
                "destination buffer length {} is smaller than required {needed}",
                dst.len()
            )));
        }
        for (slot, z) in dst.iter_mut().zip(amps.iter()) {
            *slot = z.norm_squared();
        }
        Ok(needed)
    }

    /// Evaluates the Pauli observable expectation value `<psi|H|psi>`.
    pub fn expectation(&self, terms: &[PauliTermInput]) -> Result<f64, QasmError> {
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }
}

fn convert_qubit_indices(qubits: &[u32]) -> Result<Vec<usize>, QasmError> {
    let mut out = Vec::new();
    out.try_reserve_exact(qubits.len())
        .map_err(|_| QasmError::budget("cannot allocate qubit index buffer"))?;
    for &q in qubits {
        let idx = usize::try_from(q)
            .map_err(|_| QasmError::invalid_input("qubit index exceeds platform range"))?;
        out.push(idx);
    }
    Ok(out)
}

fn to_core_run_options(options: SimRunOptions) -> Result<RunOptions, QasmError> {
    if options.shots == 0 {
        return Err(QasmError::invalid_input("shots must be positive (>= 1)"));
    }
    Ok(RunOptions::new(options.shots)
        .with_seed(options.seed)
        .with_memory(options.memory))
}

fn convert_pauli_terms(terms: &[PauliTermInput]) -> Result<Vec<PauliTerm>, QasmError> {
    let mut out = Vec::new();
    out.try_reserve_exact(terms.len())
        .map_err(|_| QasmError::budget("cannot allocate Pauli term buffer"))?;
    for term in terms {
        if !term.coeff.is_finite() {
            return Err(QasmError::invalid_input(
                "Pauli term coefficient must be finite",
            ));
        }
        let mut ops = Vec::new();
        ops.try_reserve_exact(term.ops.len())
            .map_err(|_| QasmError::budget("cannot allocate Pauli operator buffer"))?;
        for &(qubit, op) in &term.ops {
            let q = usize::try_from(qubit).map_err(|_| {
                QasmError::invalid_input("Pauli qubit index exceeds platform range")
            })?;
            ops.push((q, op.into()));
        }
        out.push(PauliTerm::new(term.coeff, ops));
    }
    Ok(out)
}

fn algorithm_name(alg: SamplingAlgorithm) -> &'static str {
    match alg {
        SamplingAlgorithm::Trajectory => "trajectory",
        SamplingAlgorithm::Stabilizer => "stabilizer",
        SamplingAlgorithm::StabilizerJoint => "stabilizer_joint",
        SamplingAlgorithm::Components => "components",
        SamplingAlgorithm::ComponentMarginals => "component_marginals",
        SamplingAlgorithm::Constant => "constant",
        SamplingAlgorithm::FullCdf => "full_cdf",
        SamplingAlgorithm::MarginalCdf => "marginal_cdf",
        SamplingAlgorithm::Sorted { .. } => "sorted",
    }
}

fn check_string_expansion(
    width: usize,
    entries: usize,
    max_output_bytes: u64,
    label: &str,
) -> Result<(), QasmError> {
    let required = (width as u64)
        .saturating_add(64)
        .saturating_mul(entries as u64);
    if required > max_output_bytes {
        return Err(QasmError::budget(format!(
            "expanded {label} requires ~{required} bytes, exceeding max_output_bytes ({max_output_bytes})"
        )));
    }
    Ok(())
}

fn convert_sample_result(
    result: CoreSampleResult,
    max_output_bytes: u64,
) -> Result<SampleResultData, QasmError> {
    if let Some((bits, _)) = result.counts.first() {
        check_string_expansion(
            bits.width(),
            result.counts.len(),
            max_output_bytes,
            "sample counts",
        )?;
    }
    if let Some(mem) = &result.memory
        && let Some(bits) = mem.first()
    {
        check_string_expansion(bits.width(), mem.len(), max_output_bytes, "sample memory")?;
    }

    let layout = result
        .layout
        .into_iter()
        .map(|reg| ClassicalRegisterLayoutData {
            name: reg.name,
            offset: reg.offset as u64,
            width: reg.width as u64,
        })
        .collect();

    let mut counts = Vec::new();
    counts
        .try_reserve_exact(result.counts.len())
        .map_err(|_| QasmError::budget("cannot allocate formatted counts buffer"))?;
    for (bits, count) in result.counts {
        let mut s = String::new();
        s.try_reserve_exact(bits.width())
            .map_err(|_| QasmError::budget("cannot allocate bitstring"))?;
        let _ = write!(s, "{bits}");
        counts.push((s, count));
    }

    let memory = match result.memory {
        Some(mem) => {
            let mut formatted = Vec::new();
            formatted
                .try_reserve_exact(mem.len())
                .map_err(|_| QasmError::budget("cannot allocate formatted memory buffer"))?;
            for bits in mem {
                let mut s = String::new();
                s.try_reserve_exact(bits.width())
                    .map_err(|_| QasmError::budget("cannot allocate memory bitstring"))?;
                let _ = write!(s, "{bits}");
                formatted.push(s);
            }
            Some(formatted)
        }
        None => None,
    };

    let meta = result.metadata;
    let metadata = SampleMetadataData {
        precision: meta.precision.into(),
        threads: checked_u64_to_u32(meta.threads as u64, "metadata.threads")?,
        shots: meta.shots,
        seed: meta.seed,
        rng: meta.rng.to_string(),
        algorithm: algorithm_name(meta.algorithm).to_string(),
        num_qubits: checked_u64_to_u32(meta.num_qubits as u64, "metadata.num_qubits")?,
        execution_width: checked_u64_to_u32(
            meta.execution_width as u64,
            "metadata.execution_width",
        )?,
        evolutions: meta.evolutions as u64,
    };

    Ok(SampleResultData {
        layout,
        counts,
        memory,
        metadata,
    })
}

fn sim_error_to_qasm(
    default_phase: ErrorPhase,
    err: SimError,
    snapshot: Option<&SourceSnapshot>,
) -> QasmError {
    let phase = match &err {
        SimError::Limit { .. } | SimError::Allocation | SimError::Overflow => ErrorPhase::Budget,
        SimError::Invalid(_) => ErrorPhase::InvalidInput,
        _ => default_phase,
    };
    let diags = err.to_diagnostics();
    QasmError::from_diagnostics(phase, &diags, snapshot, DEFAULT_MAX_DIAGNOSTICS, false)
}
