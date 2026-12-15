//! Pure-Rust simulator facade for QasmKit C/C++ bindings (`#![forbid(unsafe_code)]`).

use std::collections::HashSet;

use qasmkit_common::Span;
use qasmkit_ir::{BlockId, ExprId, ExprNode, Op, Param, StandardGate, VerifiedIr};
use qasmkit_sim::{
    CompileOptions, Complex, Complex32, ExecutionPlan as CorePlan, OutputKind, ParameterSlot,
    ParameterizedPlan as CoreParameterizedPlan, Pauli, PauliTerm, Precision, ResourceEstimate,
    ResourceLimits, RunOptions, SampleResult as CoreSampleResult, SamplingAlgorithm, SimError,
    Simulator as CoreSimulator, Statevector as CoreStatevector, Statevector32 as CoreStatevector32,
};

use super::ir::Circuit;
use super::{
    DEFAULT_MAX_DIAGNOSTICS, ErrorPhase, ErrorStatus, QasmError, SourceSnapshot,
    checked_u64_to_usize, convert_diagnostics, render_raw_diagnostics,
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
    /// Full statevector / Pauli expectation execution.
    Statevector,
    /// Statevector-based classical sampling.
    Samples,
    /// Exact Clifford stabilizer tableau sampling.
    StabilizerSamples,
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
#[derive(Clone, Debug)]
pub struct SimCompileOptions {
    /// Amplitude precision (default `Double`).
    pub precision: PrecisionKind,
    /// Adjacent gate fusion (default `false`).
    pub fusion: bool,
    /// Prefix state caching (default `false`).
    pub cache_prefix: bool,
    /// Shared terminal Clifford stabilizer projection (default `false`).
    pub stabilizer_joint: bool,
    /// Compress unreferenced qubits for sampling (default `false`).
    pub compress_qubits: bool,
    /// Independent sampling of disconnected static components (default `false`).
    pub split_components: bool,
    /// Maximum lowered instructions (default `1_000_000`).
    pub max_instructions: u64,
    /// Maximum compilation work budget (default `10_000_000`).
    pub max_work: u64,
}

impl Default for SimCompileOptions {
    fn default() -> Self {
        let d = CompileOptions::default();
        Self {
            precision: d.precision.into(),
            fusion: d.fusion,
            cache_prefix: d.cache_prefix,
            stabilizer_joint: d.stabilizer_joint,
            compress_qubits: d.compress_qubits,
            split_components: d.split_components,
            max_instructions: d.max_instructions as u64,
            max_work: d.max_work as u64,
        }
    }
}

/// Resource limits mapped to [`qasmkit_sim::ResourceLimits`].
#[derive(Clone, Copy, Debug)]
pub struct SimResourceLimits {
    /// Maximum concurrent execution threads (default `1`).
    pub max_threads: usize,
    /// Maximum simultaneously live managed bytes (default `512 MiB`).
    pub max_bytes: u64,
    /// Maximum sampling shots (default `1_000_000`).
    pub max_shots: u64,
    /// Maximum single output bytes (default `512 MiB`).
    pub max_output_bytes: u64,
    /// Maximum estimated execution work (default `1 << 34`).
    pub max_execution_work: u64,
}

impl Default for SimResourceLimits {
    fn default() -> Self {
        let d = ResourceLimits::default();
        Self {
            max_threads: d.max_threads,
            max_bytes: d.max_bytes,
            max_shots: d.max_shots,
            max_output_bytes: d.max_output_bytes,
            max_execution_work: d.max_execution_work,
        }
    }
}

/// Per-call sampling options mapped to [`qasmkit_sim::RunOptions`].
#[derive(Clone, Copy, Debug)]
pub struct SimRunOptions {
    /// Number of shots (must be >= 1, default `1`).
    pub shots: u64,
    /// Root Philox RNG seed (default `0`).
    pub seed: u64,
    /// Whether to retain per-shot outcomes in `memory` (default `false`).
    pub memory: bool,
}

impl Default for SimRunOptions {
    fn default() -> Self {
        let d = RunOptions::default();
        Self {
            shots: d.shots,
            seed: d.seed,
            memory: d.memory,
        }
    }
}

/// Compiled execution plan handle.
pub struct ExecutionPlan {
    plan: CorePlan,
    output_kind: OutputKindValue,
    snapshot: Option<SourceSnapshot>,
}

impl ExecutionPlan {
    /// Returns the output kind this plan was compiled for.
    pub fn output_kind(&self) -> OutputKindValue {
        self.output_kind
    }

    /// Returns logical qubit width.
    pub fn num_qubits(&self) -> usize {
        self.plan.num_qubits()
    }

    /// Returns largest local state width after optional sampling optimizations.
    pub fn execution_width(&self) -> usize {
        self.plan.execution_width()
    }

    /// Returns gate count after decomposition and before fusion.
    pub fn gate_count(&self) -> usize {
        self.plan.gate_count()
    }

    /// Returns emitted kernel count after optional fusion.
    pub fn kernel_count(&self) -> usize {
        self.plan.kernel_count()
    }

    /// Returns largest visible IR table estimate in bytes.
    pub fn estimated_ir_bytes(&self) -> usize {
        self.plan.estimated_ir_bytes()
    }

    /// Returns gate source spans in plan order.
    pub fn spans(&self) -> &[Span] {
        self.plan.spans()
    }

    /// Returns source spans for one emitted kernel.
    pub fn kernel_spans(&self, index: usize) -> Option<&[Span]> {
        self.plan.kernel_spans(index)
    }

    /// Borrows the underlying core plan.
    pub fn core_plan(&self) -> &CorePlan {
        &self.plan
    }
}

/// Reusable parameterized execution plan with deterministically ordered parameter slots.
pub struct ParameterizedPlan {
    inner: CoreParameterizedPlan,
    slots: Vec<ParameterSlot>,
    output_kind: OutputKindValue,
    snapshot: Option<SourceSnapshot>,
}

impl ParameterizedPlan {
    /// Returns the number of discovered bindable floating-point parameter slots.
    pub fn num_parameters(&self) -> usize {
        self.slots.len()
    }

    /// Returns the `idx`-th discovered parameter slot, if in bounds.
    pub fn parameter_slot(&self, idx: usize) -> Option<ParameterSlot> {
        self.slots.get(idx).copied()
    }

    /// Returns all discovered parameter slots.
    pub fn slots(&self) -> &[ParameterSlot] {
        &self.slots
    }

    /// Returns the output kind this plan was compiled for.
    pub fn output_kind(&self) -> OutputKindValue {
        self.output_kind
    }

    /// Returns logical qubit width.
    pub fn num_qubits(&self) -> usize {
        self.inner.plan().num_qubits()
    }

    /// Returns largest local state width.
    pub fn execution_width(&self) -> usize {
        self.inner.plan().execution_width()
    }

    /// Updates all discovered parameter slots in place by position.
    pub fn bind(&mut self, values: &[f64]) -> Result<(), QasmError> {
        if values.len() != self.slots.len() {
            return Err(QasmError::invalid_argument(format!(
                "expected {} parameter values, got {}",
                self.slots.len(),
                values.len()
            )));
        }
        for &v in values {
            if !v.is_finite() {
                return Err(QasmError::invalid_argument(
                    "parameter value must be finite",
                ));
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

    /// Updates explicitly addressed parameter slots in place.
    ///
    /// Omitted slots revert to their original IR literal values.
    pub fn bind_slots(&mut self, bindings: &[(ParameterSlot, f64)]) -> Result<(), QasmError> {
        self.inner
            .bind(bindings)
            .map(|_| ())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, self.snapshot.as_ref()))
    }
}

/// Classical sampling result handle wrapping [`qasmkit_sim::SampleResult`].
pub struct SampleResult {
    inner: CoreSampleResult,
}

impl SampleResult {
    /// Wraps a core sample result.
    pub fn from_core(inner: CoreSampleResult) -> Self {
        Self { inner }
    }

    /// Borrows the underlying core sample result.
    pub fn inner(&self) -> &CoreSampleResult {
        &self.inner
    }
}

/// Stateful simulator handle wrapping [`qasmkit_sim::Simulator`].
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
        let core_compile = build_compile_options(compile)?;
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
            snapshot: circuit.snapshot().cloned(),
        })
    }

    /// Compiles a circuit after substituting explicit parameter bindings in a private IR copy.
    pub fn compile_bound(
        &self,
        circuit: &Circuit,
        output: OutputKindValue,
        bindings: &[(ParameterSlot, f64)],
    ) -> Result<ExecutionPlan, QasmError> {
        let plan = self
            .inner
            .compile_bound(circuit.verified_ir(), output.into(), bindings)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Compile, err, circuit.snapshot()))?;
        Ok(ExecutionPlan {
            plan,
            output_kind: output,
            snapshot: circuit.snapshot().cloned(),
        })
    }

    /// Estimates pre-allocation resource costs for a compiled plan (unchecked).
    pub fn estimate_resources(&self, plan: &ExecutionPlan) -> Result<ResourceEstimate, QasmError> {
        self.inner
            .estimate_resources(&plan.plan)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Estimates pre-allocation resource costs for sampling a compiled plan (unchecked).
    pub fn estimate_run_resources(
        &self,
        plan: &ExecutionPlan,
        options: SimRunOptions,
    ) -> Result<ResourceEstimate, QasmError> {
        let run_opts = to_core_run_options(options)?;
        self.inner
            .estimate_run_resources(&plan.plan, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Estimates pre-allocation resource costs for Pauli expectation evaluation (unchecked).
    pub fn estimate_expectation_resources(
        &self,
        plan: &ExecutionPlan,
        terms: &[PauliTermInput],
    ) -> Result<ResourceEstimate, QasmError> {
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .estimate_expectation_resources(&plan.plan, &core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Evolves a compiled double-precision statevector plan.
    pub fn evolve(&self, plan: &ExecutionPlan) -> Result<Statevector, QasmError> {
        let sv = self
            .inner
            .evolve(&plan.plan)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(Statevector { inner: sv })
    }

    /// Evolves a compiled single-precision statevector plan.
    pub fn evolve_single(&self, plan: &ExecutionPlan) -> Result<Statevector32, QasmError> {
        let sv = self
            .inner
            .evolve_single(&plan.plan)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(Statevector32 { inner: sv })
    }

    /// Compiles and evolves a circuit in double precision.
    pub fn statevector(&self, circuit: &Circuit) -> Result<Statevector, QasmError> {
        let sv = self
            .inner
            .statevector(circuit.verified_ir())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, circuit.snapshot()))?;
        Ok(Statevector { inner: sv })
    }

    /// Compiles and evolves a circuit in single precision.
    pub fn statevector32(&self, circuit: &Circuit) -> Result<Statevector32, QasmError> {
        let sv = self
            .inner
            .statevector_single(circuit.verified_ir())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, circuit.snapshot()))?;
        Ok(Statevector32 { inner: sv })
    }

    /// Samples a compiled [`ExecutionPlan`].
    pub fn run(
        &self,
        plan: &ExecutionPlan,
        options: SimRunOptions,
    ) -> Result<SampleResult, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .run(&plan.plan, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(SampleResult::from_core(result))
    }

    /// Compiles and samples a [`Circuit`] using `auto`, `statevector`, or `stabilizer`.
    pub fn sample(
        &self,
        circuit: &Circuit,
        options: SimRunOptions,
        algorithm: SampleAlgorithmRequest,
    ) -> Result<SampleResult, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let ir = circuit.verified_ir();
        let result = match algorithm {
            SampleAlgorithmRequest::Auto => self.inner.sample_auto(ir, &run_opts),
            SampleAlgorithmRequest::Statevector => self.inner.sample(ir, &run_opts),
            SampleAlgorithmRequest::Stabilizer => self.inner.sample_stabilizer(ir, &run_opts),
        }
        .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, circuit.snapshot()))?;
        Ok(SampleResult::from_core(result))
    }

    /// Evaluates the Pauli expectation value `<psi|H|psi>` of a compiled statevector plan.
    pub fn expectation(
        &self,
        plan: &ExecutionPlan,
        terms: &[PauliTermInput],
    ) -> Result<f64, QasmError> {
        if plan.output_kind != OutputKindValue::Statevector {
            return Err(QasmError::invalid_argument(
                "expectation requires an ExecutionPlan compiled with output kind `statevector`",
            ));
        }
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&plan.plan, &core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))
    }

    /// Evaluates the same Pauli observable across multiple compiled statevector plans.
    pub fn expectation_batch(
        &self,
        plans: &[&ExecutionPlan],
        terms: &[PauliTermInput],
    ) -> Result<Vec<f64>, QasmError> {
        for plan in plans {
            if plan.output_kind != OutputKindValue::Statevector {
                return Err(QasmError::invalid_argument(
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
            snapshot: circuit.snapshot().cloned(),
        })
    }

    /// Evolves a [`ParameterizedPlan`] in double precision using its currently bound parameters.
    pub fn evolve_parameterized(&self, plan: &ParameterizedPlan) -> Result<Statevector, QasmError> {
        let sv = self
            .inner
            .evolve(plan.inner.plan())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(Statevector { inner: sv })
    }

    /// Evolves a [`ParameterizedPlan`] in single precision using its currently bound parameters.
    pub fn evolve_single_parameterized(
        &self,
        plan: &ParameterizedPlan,
    ) -> Result<Statevector32, QasmError> {
        let sv = self
            .inner
            .evolve_single(plan.inner.plan())
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(Statevector32 { inner: sv })
    }

    /// Samples a [`ParameterizedPlan`] using its currently bound parameters.
    pub fn run_parameterized(
        &self,
        plan: &ParameterizedPlan,
        options: SimRunOptions,
    ) -> Result<SampleResult, QasmError> {
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .run(plan.inner.plan(), &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, plan.snapshot.as_ref()))?;
        Ok(SampleResult::from_core(result))
    }

    /// Evaluates `<psi|H|psi>` on a [`ParameterizedPlan`] using its currently bound parameters.
    pub fn expectation_parameterized(
        &self,
        plan: &ParameterizedPlan,
        terms: &[PauliTermInput],
    ) -> Result<f64, QasmError> {
        if plan.output_kind != OutputKindValue::Statevector {
            return Err(QasmError::invalid_argument(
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
            return Err(QasmError::invalid_argument(
                "sweep_expectation requires a ParameterizedPlan compiled with output kind `statevector`",
            ));
        }
        let n_params = plan.slots.len();
        if n_params == 0 {
            if flat_params.is_empty() {
                return Ok(Vec::new());
            }
            return Err(QasmError::invalid_argument(
                "circuit has 0 parameter slots, cannot sweep non-empty flat_params",
            ));
        }
        if !flat_params.len().is_multiple_of(n_params) {
            return Err(QasmError::invalid_argument(format!(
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
        let core_terms = convert_pauli_terms(terms)?;
        let est = self
            .inner
            .estimate_expectation_resources(plan.inner.plan(), &core_terms)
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

/// Direct double-precision (`f64`) statevector handle.
pub struct Statevector {
    inner: CoreStatevector,
}

impl Statevector {
    /// Allocates the `|0...0>` basis state for `num_qubits`.
    pub fn zero(num_qubits: u32, limits: Option<&SimResourceLimits>) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        let n = usize::try_from(num_qubits)
            .map_err(|_| QasmError::invalid_argument("num_qubits exceeds platform range"))?;
        let inner = CoreStatevector::zero_with_limits(n, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self { inner })
    }

    /// Constructs a statevector from normalized amplitudes.
    pub fn from_amplitudes(
        amplitudes: &[Complex],
        limits: Option<&SimResourceLimits>,
    ) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        if !amplitudes.len().is_power_of_two() {
            return Err(QasmError::invalid_argument(
                "amplitude count must be a nonzero power of two",
            ));
        }
        let bytes = (amplitudes.len() as u64)
            .checked_mul(size_of::<Complex>() as u64)
            .ok_or_else(|| QasmError::budget("amplitude buffer size overflow"))?;
        if bytes > core_limits.max_bytes {
            return Err(QasmError::budget(format!(
                "statevector requires {bytes} bytes, limit is {}",
                core_limits.max_bytes
            )));
        }
        if bytes > core_limits.max_output_bytes {
            return Err(QasmError::budget(format!(
                "statevector output requires {bytes} bytes, limit is {}",
                core_limits.max_output_bytes
            )));
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(amplitudes.len())
            .map_err(|_| QasmError::budget("cannot allocate statevector amplitudes buffer"))?;
        owned.extend_from_slice(amplitudes);
        let inner = CoreStatevector::from_amplitudes_with_limits(owned, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self { inner })
    }

    /// Returns the number of qubits.
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits() as u32
    }

    /// Returns the number of amplitudes (`2^num_qubits`).
    pub fn len(&self) -> usize {
        self.inner.amplitudes().len()
    }

    /// Returns `true` if the statevector is empty (always `false` for valid states).
    pub fn is_empty(&self) -> bool {
        self.inner.amplitudes().is_empty()
    }

    /// Borrows the underlying `#[repr(C)]` `Complex` slice without copying.
    pub fn amplitudes(&self) -> &[Complex] {
        self.inner.amplitudes()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate: StandardGate,
        params: &[f64],
        qubits: &[u32],
    ) -> Result<(), QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        self.inner
            .apply(gate, params, &targets)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: u32, threshold: f64) -> Result<bool, QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_argument("qubit index exceeds platform range"))?;
        self.inner
            .measure(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: u32, threshold: f64) -> Result<(), QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_argument("qubit index exceeds platform range"))?;
        self.inner
            .reset(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(
        &self,
        qubits: &[u32],
        options: SimRunOptions,
    ) -> Result<SampleResult, QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .sample(&targets, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(SampleResult::from_core(result))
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

    /// Evaluates `<psi|H|psi>` directly on this statevector.
    pub fn expectation(&self, terms: &[PauliTermInput]) -> Result<f64, QasmError> {
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }
}

/// Direct single-precision (`f32`) statevector handle.
pub struct Statevector32 {
    inner: CoreStatevector32,
}

impl Statevector32 {
    /// Allocates the `|0...0>` basis state for `num_qubits`.
    pub fn zero(num_qubits: u32, limits: Option<&SimResourceLimits>) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        let n = usize::try_from(num_qubits)
            .map_err(|_| QasmError::invalid_argument("num_qubits exceeds platform range"))?;
        let inner = CoreStatevector32::zero_with_limits(n, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self { inner })
    }

    /// Constructs a single-precision statevector from normalized amplitudes.
    pub fn from_amplitudes(
        amplitudes: &[Complex32],
        limits: Option<&SimResourceLimits>,
    ) -> Result<Self, QasmError> {
        let core_limits = build_resource_limits(limits)?;
        if !amplitudes.len().is_power_of_two() {
            return Err(QasmError::invalid_argument(
                "amplitude count must be a nonzero power of two",
            ));
        }
        let bytes = (amplitudes.len() as u64)
            .checked_mul(size_of::<Complex32>() as u64)
            .ok_or_else(|| QasmError::budget("amplitude buffer size overflow"))?;
        if bytes > core_limits.max_bytes {
            return Err(QasmError::budget(format!(
                "statevector32 requires {bytes} bytes, limit is {}",
                core_limits.max_bytes
            )));
        }
        if bytes > core_limits.max_output_bytes {
            return Err(QasmError::budget(format!(
                "statevector32 output requires {bytes} bytes, limit is {}",
                core_limits.max_output_bytes
            )));
        }
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(amplitudes.len())
            .map_err(|_| QasmError::budget("cannot allocate statevector32 amplitudes buffer"))?;
        owned.extend_from_slice(amplitudes);
        let inner = CoreStatevector32::from_amplitudes_with_limits(owned, core_limits)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(Self { inner })
    }

    /// Returns the number of qubits.
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits() as u32
    }

    /// Returns the number of amplitudes (`2^num_qubits`).
    pub fn len(&self) -> usize {
        self.inner.amplitudes().len()
    }

    /// Returns `true` if the statevector is empty (always `false` for valid states).
    pub fn is_empty(&self) -> bool {
        self.inner.amplitudes().is_empty()
    }

    /// Borrows the underlying `#[repr(C)]` `Complex32` slice without copying.
    pub fn amplitudes(&self) -> &[Complex32] {
        self.inner.amplitudes()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate: StandardGate,
        params: &[f64],
        qubits: &[u32],
    ) -> Result<(), QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        self.inner
            .apply(gate, params, &targets)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: u32, threshold: f64) -> Result<bool, QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_argument("qubit index exceeds platform range"))?;
        self.inner
            .measure(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: u32, threshold: f64) -> Result<(), QasmError> {
        let q = usize::try_from(qubit)
            .map_err(|_| QasmError::invalid_argument("qubit index exceeds platform range"))?;
        self.inner
            .reset(q, threshold)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(
        &self,
        qubits: &[u32],
        options: SimRunOptions,
    ) -> Result<SampleResult, QasmError> {
        let targets = convert_qubit_indices(qubits)?;
        let run_opts = to_core_run_options(options)?;
        let result = self
            .inner
            .sample(&targets, &run_opts)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))?;
        Ok(SampleResult::from_core(result))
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

    /// Evaluates `<psi|H|psi>` directly on this statevector.
    pub fn expectation(&self, terms: &[PauliTermInput]) -> Result<f64, QasmError> {
        let core_terms = convert_pauli_terms(terms)?;
        self.inner
            .expectation(&core_terms)
            .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
    }
}

/// Validates a reconstructed [`ResourceEstimate`] against its embedded effective limits.
pub fn check_resource_estimate(est: &ResourceEstimate) -> Result<(), QasmError> {
    est.check()
        .map_err(|err| sim_error_to_qasm(ErrorPhase::Simulate, err, None))
}

/// Builds a [`ParameterSlot::Gate`] from raw block/operation/parameter coordinates.
pub fn make_gate_slot(block_id: u32, operation: usize, parameter: usize) -> ParameterSlot {
    ParameterSlot::Gate {
        block: BlockId::new(block_id),
        operation,
        parameter,
    }
}

/// Builds a [`ParameterSlot::Expression`] from a raw expression id.
pub fn make_expr_slot(expr_id: u32) -> ParameterSlot {
    ParameterSlot::Expression(ExprId::new(expr_id))
}

fn build_compile_options(opts: Option<&SimCompileOptions>) -> Result<CompileOptions, QasmError> {
    let mut core = CompileOptions::default();
    if let Some(c) = opts {
        core.precision = c.precision.into();
        core.fusion = c.fusion;
        core.cache_prefix = c.cache_prefix;
        core.stabilizer_joint = c.stabilizer_joint;
        core.compress_qubits = c.compress_qubits;
        core.split_components = c.split_components;
        core.max_instructions = checked_u64_to_usize(c.max_instructions, "max_instructions")?;
        core.max_work = checked_u64_to_usize(c.max_work, "max_work")?;
    }
    Ok(core)
}

fn build_resource_limits(limits: Option<&SimResourceLimits>) -> Result<ResourceLimits, QasmError> {
    let mut core = ResourceLimits::default();
    if let Some(l) = limits {
        if l.max_threads == 0 {
            return Err(QasmError::invalid_argument("max_threads must be positive"));
        }
        core.max_threads = l.max_threads;
        core.max_bytes = l.max_bytes;
        core.max_shots = l.max_shots;
        core.max_output_bytes = l.max_output_bytes;
        core.max_execution_work = l.max_execution_work;
    }
    Ok(core)
}

fn to_core_run_options(options: SimRunOptions) -> Result<RunOptions, QasmError> {
    if options.shots == 0 {
        return Err(QasmError::invalid_argument("shots must be positive"));
    }
    let mut core = RunOptions::default();
    core.shots = options.shots;
    core.seed = options.seed;
    core.memory = options.memory;
    Ok(core)
}

fn convert_qubit_indices(qubits: &[u32]) -> Result<Vec<usize>, QasmError> {
    let mut out = Vec::new();
    out.try_reserve_exact(qubits.len())
        .map_err(|_| QasmError::budget("cannot allocate qubit target buffer"))?;
    for &q in qubits {
        let idx = usize::try_from(q)
            .map_err(|_| QasmError::invalid_argument("qubit index exceeds platform range"))?;
        out.push(idx);
    }
    Ok(out)
}

fn convert_pauli_terms(terms: &[PauliTermInput]) -> Result<Vec<PauliTerm>, QasmError> {
    let mut out = Vec::new();
    out.try_reserve_exact(terms.len())
        .map_err(|_| QasmError::budget("cannot allocate Pauli terms buffer"))?;
    for term in terms {
        if !term.coeff.is_finite() {
            return Err(QasmError::invalid_argument(
                "Pauli term coefficient must be finite",
            ));
        }
        let mut ops = Vec::new();
        ops.try_reserve_exact(term.ops.len())
            .map_err(|_| QasmError::budget("cannot allocate Pauli operators buffer"))?;
        for &(qubit, pauli) in &term.ops {
            let q = usize::try_from(qubit)
                .map_err(|_| QasmError::invalid_argument("Pauli qubit exceeds platform range"))?;
            ops.push((q, pauli.into()));
        }
        out.push(PauliTerm::new(term.coeff, ops));
    }
    Ok(out)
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
                    collect_expr_float_slots(root_id, exprs, &mut seen_exprs, &mut slots);
                }
            }
        }
    }
    Ok(slots)
}

fn collect_expr_float_slots(
    root: ExprId,
    exprs: &[ExprNode],
    seen: &mut HashSet<ExprId>,
    slots: &mut Vec<ParameterSlot>,
) {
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
}

/// Maps a [`SimError`] into a structured [`QasmError`] with rendered diagnostics.
pub fn sim_error_to_qasm(
    default_phase: ErrorPhase,
    err: SimError,
    snapshot: Option<&SourceSnapshot>,
) -> QasmError {
    let (status, phase) = match &err {
        SimError::Limit { .. } | SimError::Overflow | SimError::Allocation => {
            (ErrorStatus::BudgetExceeded, ErrorPhase::Budget)
        }
        SimError::Invalid(_) => (ErrorStatus::InvalidArgument, ErrorPhase::InvalidInput),
        SimError::Unsupported { .. } => (ErrorStatus::Unsupported, default_phase),
        _ => (ErrorStatus::SimError, default_phase),
    };
    let raw = err.to_diagnostics();
    let (diagnostics, diagnostics_truncated) =
        convert_diagnostics(&raw, snapshot, DEFAULT_MAX_DIAGNOSTICS, false);
    let rendered = render_raw_diagnostics(&raw, snapshot, false);
    QasmError {
        status,
        phase,
        message: err.to_string(),
        diagnostics,
        diagnostics_truncated,
        rendered,
    }
}

/// Maps [`SamplingAlgorithm`] to `(tag, sorted_batch_size)`.
pub const fn sampling_algorithm_to_parts(alg: SamplingAlgorithm) -> (u32, usize) {
    match alg {
        SamplingAlgorithm::Trajectory => (0, 0),
        SamplingAlgorithm::Stabilizer => (1, 0),
        SamplingAlgorithm::StabilizerJoint => (2, 0),
        SamplingAlgorithm::Components => (3, 0),
        SamplingAlgorithm::ComponentMarginals => (4, 0),
        SamplingAlgorithm::Constant => (5, 0),
        SamplingAlgorithm::FullCdf => (6, 0),
        SamplingAlgorithm::MarginalCdf => (7, 0),
        SamplingAlgorithm::Sorted { batch_size } => (8, batch_size),
    }
}

/// Maps `(tag, sorted_batch_size)` back to [`SamplingAlgorithm`].
pub const fn sampling_algorithm_from_parts(
    tag: u32,
    batch_size: usize,
) -> Option<SamplingAlgorithm> {
    match tag {
        0 => Some(SamplingAlgorithm::Trajectory),
        1 => Some(SamplingAlgorithm::Stabilizer),
        2 => Some(SamplingAlgorithm::StabilizerJoint),
        3 => Some(SamplingAlgorithm::Components),
        4 => Some(SamplingAlgorithm::ComponentMarginals),
        5 => Some(SamplingAlgorithm::Constant),
        6 => Some(SamplingAlgorithm::FullCdf),
        7 => Some(SamplingAlgorithm::MarginalCdf),
        8 => Some(SamplingAlgorithm::Sorted { batch_size }),
        _ => None,
    }
}
