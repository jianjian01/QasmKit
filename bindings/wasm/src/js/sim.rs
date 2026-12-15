//! JS/TS simulator exports (`Simulator`, `ExecutionPlan`, `ParameterizedPlan`, `Statevector`, `Statevector32`).

use std::rc::Rc;

use js_sys::{Float32Array, Float64Array};
use wasm_bindgen::prelude::*;

use crate::core::QasmError;
use crate::core::sim as core_sim;

use super::dto::{
    JsU64, PauliTermDto, ResourceEstimateDto, RunOptionsDto, SampleResultDto, SimCompileOptionsDto,
    SimResourceLimitsDto, err_to_js, from_js_opt, parse_js_u32, parse_js_u32_array,
    parse_output_kind, parse_sample_algorithm, to_js,
};
use super::ir::Circuit;

fn parse_pauli_terms(terms: JsValue) -> Result<Vec<core_sim::PauliTermInput>, JsValue> {
    let dtos: Vec<PauliTermDto> = serde_wasm_bindgen::from_value(terms).map_err(|e| {
        err_to_js(QasmError::invalid_input(format!(
            "invalid Pauli terms: {e}"
        )))
    })?;
    dtos.into_iter()
        .map(PauliTermDto::into_core)
        .collect::<Result<_, _>>()
        .map_err(err_to_js)
}

/// Compiled execution plan handle.
#[wasm_bindgen]
pub struct ExecutionPlan {
    inner: Rc<core_sim::ExecutionPlan>,
}

#[wasm_bindgen]
impl ExecutionPlan {
    /// Target output kind (`"statevector"`, `"samples"`, or `"stabilizer_samples"`).
    #[wasm_bindgen(getter, js_name = outputKind)]
    pub fn output_kind(&self) -> String {
        self.inner.output_kind().as_str().to_string()
    }

    /// Logical circuit qubit count.
    #[wasm_bindgen(getter, js_name = numQubits)]
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    /// Total declared classical bits.
    #[wasm_bindgen(getter, js_name = numClbits)]
    pub fn num_clbits(&self) -> u64 {
        self.inner.num_clbits()
    }

    /// Execution width in qubits.
    #[wasm_bindgen(getter, js_name = executionWidth)]
    pub fn execution_width(&self) -> u32 {
        self.inner.execution_width()
    }

    /// Amplitude precision (`"double"` or `"single"`).
    #[wasm_bindgen(getter)]
    pub fn precision(&self) -> String {
        self.inner.precision().as_str().to_string()
    }

    /// Internal cheap Rc clone used by the JS wrapper for `expectationBatch`.
    #[wasm_bindgen(js_name = _cloneHandle)]
    pub fn clone_handle(&self) -> ExecutionPlan {
        ExecutionPlan {
            inner: Rc::clone(&self.inner),
        }
    }
}

/// Reusable parameterized execution plan handle indexed by parameter slot order.
#[wasm_bindgen]
pub struct ParameterizedPlan {
    inner: core_sim::ParameterizedPlan,
}

#[wasm_bindgen]
impl ParameterizedPlan {
    /// Number of discovered bindable floating-point parameter slots.
    #[wasm_bindgen(getter, js_name = numParameters)]
    pub fn num_parameters(&self) -> u32 {
        self.inner.num_parameters()
    }

    /// Target output kind (`"statevector"` or `"samples"`).
    #[wasm_bindgen(getter, js_name = outputKind)]
    pub fn output_kind(&self) -> String {
        self.inner.output_kind().as_str().to_string()
    }

    /// Logical circuit qubit count.
    #[wasm_bindgen(getter, js_name = numQubits)]
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    /// Total declared classical bits.
    #[wasm_bindgen(getter, js_name = numClbits)]
    pub fn num_clbits(&self) -> u64 {
        self.inner.num_clbits()
    }

    /// Amplitude precision (`"double"` or `"single"`).
    #[wasm_bindgen(getter)]
    pub fn precision(&self) -> String {
        self.inner.precision().as_str().to_string()
    }

    /// Updates all parameter slots in place with `values` (`Float64Array` or number array).
    pub fn bind(&mut self, values: &[f64]) -> Result<(), JsValue> {
        self.inner.bind(values).map_err(err_to_js)
    }
}

/// Stateful simulator handle with WASM32 memory/output guardrails.
#[wasm_bindgen]
pub struct Simulator {
    inner: core_sim::Simulator,
}

#[wasm_bindgen]
impl Simulator {
    /// Creates a simulator with optional compile options and resource limits.
    #[wasm_bindgen(constructor)]
    pub fn new(compile: JsValue, limits: JsValue) -> Result<Simulator, JsValue> {
        let compile_dto: SimCompileOptionsDto = from_js_opt(compile).map_err(err_to_js)?;
        let limits_dto: SimResourceLimitsDto = from_js_opt(limits).map_err(err_to_js)?;
        let compile_core = compile_dto.into_core().map_err(err_to_js)?;
        let limits_core = limits_dto.into_core().map_err(err_to_js)?;
        let inner =
            core_sim::Simulator::new(Some(&compile_core), Some(&limits_core)).map_err(err_to_js)?;
        Ok(Self { inner })
    }

    /// Compiles a verified circuit into a reusable `ExecutionPlan`.
    pub fn compile(&self, circuit: &Circuit, output_kind: &str) -> Result<ExecutionPlan, JsValue> {
        let kind = parse_output_kind(output_kind).map_err(err_to_js)?;
        let plan = self
            .inner
            .compile(circuit.as_core(), kind)
            .map_err(err_to_js)?;
        Ok(ExecutionPlan {
            inner: Rc::new(plan),
        })
    }

    /// Estimates pre-allocation resource costs for a compiled plan.
    #[wasm_bindgen(js_name = estimateResources)]
    pub fn estimate_resources(&self, plan: &ExecutionPlan) -> Result<JsValue, JsValue> {
        let est = self
            .inner
            .estimate_resources(&plan.inner)
            .map_err(err_to_js)?;
        let dto = ResourceEstimateDto::from(est);
        to_js(&dto)
    }

    /// Estimates pre-allocation resource costs for sampling a compiled plan.
    #[wasm_bindgen(js_name = estimateRunResources)]
    pub fn estimate_run_resources(
        &self,
        plan: &ExecutionPlan,
        options: JsValue,
    ) -> Result<JsValue, JsValue> {
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let est = self
            .inner
            .estimate_run_resources(&plan.inner, opts)
            .map_err(err_to_js)?;
        let out = ResourceEstimateDto::from(est);
        to_js(&out)
    }

    /// Executes a compiled sampling plan.
    pub fn run(&self, plan: &ExecutionPlan, options: JsValue) -> Result<JsValue, JsValue> {
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let res = self.inner.run(&plan.inner, opts).map_err(err_to_js)?;
        let out = SampleResultDto::from(res);
        to_js(&out)
    }

    /// Compiles and samples a circuit using `"auto"` (default), `"statevector"`, or `"stabilizer"`.
    pub fn sample(
        &self,
        circuit: &Circuit,
        options: JsValue,
        algorithm: Option<String>,
    ) -> Result<JsValue, JsValue> {
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let alg = parse_sample_algorithm(algorithm.as_deref()).map_err(err_to_js)?;
        let res = self
            .inner
            .sample(circuit.as_core(), opts, alg)
            .map_err(err_to_js)?;
        let out = SampleResultDto::from(res);
        to_js(&out)
    }

    /// Evaluates `<psi|H|psi>` on a compiled statevector plan.
    pub fn expectation(&self, plan: &ExecutionPlan, terms: JsValue) -> Result<f64, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        self.inner
            .expectation(&plan.inner, &core_terms)
            .map_err(err_to_js)
    }

    /// Internal batch expectation entry point consuming temporary Rc-cloned `ExecutionPlan` handles.
    #[wasm_bindgen(js_name = _expectationBatch)]
    pub fn expectation_batch_internal(
        &self,
        plans: Vec<ExecutionPlan>,
        terms: JsValue,
    ) -> Result<Float64Array, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        let refs: Vec<&core_sim::ExecutionPlan> = plans.iter().map(|p| p.inner.as_ref()).collect();
        let values = self
            .inner
            .expectation_batch(&refs, &core_terms)
            .map_err(err_to_js)?;
        Ok(Float64Array::from(values.as_slice()))
    }

    /// Compiles a static standard-gate circuit into a reusable `ParameterizedPlan`.
    #[wasm_bindgen(js_name = compileParameterized)]
    pub fn compile_parameterized(
        &self,
        circuit: &Circuit,
        output_kind: &str,
    ) -> Result<ParameterizedPlan, JsValue> {
        let kind = parse_output_kind(output_kind).map_err(err_to_js)?;
        let inner = self
            .inner
            .compile_parameterized(circuit.as_core(), kind)
            .map_err(err_to_js)?;
        Ok(ParameterizedPlan { inner })
    }

    /// Samples a `ParameterizedPlan` using its currently bound parameter values.
    #[wasm_bindgen(js_name = runParameterized)]
    pub fn run_parameterized(
        &self,
        plan: &ParameterizedPlan,
        options: JsValue,
    ) -> Result<JsValue, JsValue> {
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let res = self
            .inner
            .run_parameterized(&plan.inner, opts)
            .map_err(err_to_js)?;
        let out = SampleResultDto::from(res);
        to_js(&out)
    }

    /// Evaluates `<psi|H|psi>` on a `ParameterizedPlan` using its currently bound parameter values.
    #[wasm_bindgen(js_name = expectationParameterized)]
    pub fn expectation_parameterized(
        &self,
        plan: &ParameterizedPlan,
        terms: JsValue,
    ) -> Result<f64, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        self.inner
            .expectation_parameterized(&plan.inner, &core_terms)
            .map_err(err_to_js)
    }

    /// Sweeps a flattened row-major `Float64Array` of parameter sets and returns a `Float64Array` of expectation values.
    #[wasm_bindgen(js_name = sweepExpectation)]
    pub fn sweep_expectation(
        &self,
        plan: &mut ParameterizedPlan,
        flat_params: &[f64],
        terms: JsValue,
    ) -> Result<Float64Array, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        let values = self
            .inner
            .sweep_expectation(&mut plan.inner, flat_params, &core_terms)
            .map_err(err_to_js)?;
        Ok(Float64Array::from(values.as_slice()))
    }
}

/// Direct double-precision (`f64`) statevector handle.
#[wasm_bindgen]
pub struct Statevector {
    inner: core_sim::Statevector,
}

#[wasm_bindgen]
impl Statevector {
    /// Allocates the `|0...0>` basis state for `numQubits` under WASM32 default or explicit limits.
    pub fn zero(num_qubits: JsValue, limits: JsValue) -> Result<Statevector, JsValue> {
        let num_qubits = parse_js_u32(&num_qubits, "numQubits").map_err(err_to_js)?;
        let limits_dto: SimResourceLimitsDto = from_js_opt(limits).map_err(err_to_js)?;
        let limits_core = limits_dto.into_core().map_err(err_to_js)?;
        let inner =
            core_sim::Statevector::zero(num_qubits, Some(&limits_core)).map_err(err_to_js)?;
        Ok(Self { inner })
    }

    /// Number of qubits.
    #[wasm_bindgen(getter, js_name = numQubits)]
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: JsValue,
    ) -> Result<(), JsValue> {
        let qubits = parse_js_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        self.inner
            .apply(gate_name, params, &qubits)
            .map_err(err_to_js)
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: JsValue, threshold: f64) -> Result<bool, JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        self.inner.measure(qubit, threshold).map_err(err_to_js)
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: JsValue, threshold: f64) -> Result<(), JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        self.inner.reset(qubit, threshold).map_err(err_to_js)
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(&self, qubits: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
        let qubits = parse_js_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let res = self.inner.sample(&qubits, opts).map_err(err_to_js)?;
        let out = SampleResultDto::from(res);
        to_js(&out)
    }

    /// Returns the computational-basis probability at `basisIndex`.
    pub fn probability(&self, basis_index: JsValue) -> Result<f64, JsValue> {
        let idx_dto: JsU64 = serde_wasm_bindgen::from_value(basis_index)
            .map_err(|e| err_to_js(QasmError::invalid_input(format!("invalid basisIndex: {e}"))))?;
        let idx = idx_dto.to_u64("basisIndex").map_err(err_to_js)?;
        self.inner.probability(idx).map_err(err_to_js)
    }

    /// Returns all computational-basis probabilities as a `Float64Array`.
    pub fn probabilities(&self) -> Result<Float64Array, JsValue> {
        let probs = self.inner.probabilities().map_err(err_to_js)?;
        Ok(Float64Array::from(probs.as_slice()))
    }

    /// Returns interleaved `[re0, im0, re1, im1, ...]` amplitudes as a `Float64Array`.
    pub fn amplitudes(&self) -> Result<Float64Array, JsValue> {
        let amps = self.inner.amplitudes_interleaved().map_err(err_to_js)?;
        Ok(Float64Array::from(amps.as_slice()))
    }

    /// Writes interleaved `[re0, im0, ...]` directly into a caller-provided `Float64Array`.
    #[wasm_bindgen(js_name = writeAmplitudesInto)]
    pub fn write_amplitudes_into(&self, dst: &mut [f64]) -> Result<usize, JsValue> {
        self.inner.write_amplitudes_into(dst).map_err(err_to_js)
    }

    /// Writes computational-basis probabilities directly into a caller-provided `Float64Array`.
    #[wasm_bindgen(js_name = writeProbabilitiesInto)]
    pub fn write_probabilities_into(&self, dst: &mut [f64]) -> Result<usize, JsValue> {
        self.inner.write_probabilities_into(dst).map_err(err_to_js)
    }

    /// Evaluates `<psi|H|psi>` on this statevector.
    pub fn expectation(&self, terms: JsValue) -> Result<f64, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        self.inner.expectation(&core_terms).map_err(err_to_js)
    }
}

/// Direct single-precision (`f32`) statevector handle.
#[wasm_bindgen]
pub struct Statevector32 {
    inner: core_sim::Statevector32,
}

#[wasm_bindgen]
impl Statevector32 {
    /// Allocates the `|0...0>` basis state for `numQubits` under WASM32 default or explicit limits.
    pub fn zero(num_qubits: JsValue, limits: JsValue) -> Result<Statevector32, JsValue> {
        let num_qubits = parse_js_u32(&num_qubits, "numQubits").map_err(err_to_js)?;
        let limits_dto: SimResourceLimitsDto = from_js_opt(limits).map_err(err_to_js)?;
        let limits_core = limits_dto.into_core().map_err(err_to_js)?;
        let inner =
            core_sim::Statevector32::zero(num_qubits, Some(&limits_core)).map_err(err_to_js)?;
        Ok(Self { inner })
    }

    /// Number of qubits.
    #[wasm_bindgen(getter, js_name = numQubits)]
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    /// Applies a canonical standard gate in place.
    pub fn apply(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: JsValue,
    ) -> Result<(), JsValue> {
        let qubits = parse_js_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        self.inner
            .apply(gate_name, params, &qubits)
            .map_err(err_to_js)
    }

    /// Measures `qubit` in the computational basis using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn measure(&mut self, qubit: JsValue, threshold: f64) -> Result<bool, JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        self.inner.measure(qubit, threshold).map_err(err_to_js)
    }

    /// Measures and resets `qubit` to `|0>` using uniform draw `threshold` in `[0.0, 1.0)`.
    pub fn reset(&mut self, qubit: JsValue, threshold: f64) -> Result<(), JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        self.inner.reset(qubit, threshold).map_err(err_to_js)
    }

    /// Samples computational-basis outcomes of `qubits` without mutating this state.
    pub fn sample(&self, qubits: JsValue, options: JsValue) -> Result<JsValue, JsValue> {
        let qubits = parse_js_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        let dto: RunOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let res = self.inner.sample(&qubits, opts).map_err(err_to_js)?;
        let out = SampleResultDto::from(res);
        to_js(&out)
    }

    /// Returns the computational-basis probability at `basisIndex`.
    pub fn probability(&self, basis_index: JsValue) -> Result<f64, JsValue> {
        let idx_dto: JsU64 = serde_wasm_bindgen::from_value(basis_index)
            .map_err(|e| err_to_js(QasmError::invalid_input(format!("invalid basisIndex: {e}"))))?;
        let idx = idx_dto.to_u64("basisIndex").map_err(err_to_js)?;
        self.inner.probability(idx).map_err(err_to_js)
    }

    /// Returns all computational-basis probabilities as a `Float64Array`.
    pub fn probabilities(&self) -> Result<Float64Array, JsValue> {
        let probs = self.inner.probabilities().map_err(err_to_js)?;
        Ok(Float64Array::from(probs.as_slice()))
    }

    /// Returns interleaved `[re0, im0, re1, im1, ...]` amplitudes as a `Float32Array`.
    pub fn amplitudes(&self) -> Result<Float32Array, JsValue> {
        let amps = self.inner.amplitudes_interleaved().map_err(err_to_js)?;
        Ok(Float32Array::from(amps.as_slice()))
    }

    /// Writes interleaved `[re0, im0, ...]` directly into a caller-provided `Float32Array`.
    #[wasm_bindgen(js_name = writeAmplitudesInto)]
    pub fn write_amplitudes_into(&self, dst: &mut [f32]) -> Result<usize, JsValue> {
        self.inner.write_amplitudes_into(dst).map_err(err_to_js)
    }

    /// Writes computational-basis probabilities directly into a caller-provided `Float64Array`.
    #[wasm_bindgen(js_name = writeProbabilitiesInto)]
    pub fn write_probabilities_into(&self, dst: &mut [f64]) -> Result<usize, JsValue> {
        self.inner.write_probabilities_into(dst).map_err(err_to_js)
    }

    /// Evaluates `<psi|H|psi>` on this statevector.
    pub fn expectation(&self, terms: JsValue) -> Result<f64, JsValue> {
        let core_terms = parse_pauli_terms(terms)?;
        self.inner.expectation(&core_terms).map_err(err_to_js)
    }
}
