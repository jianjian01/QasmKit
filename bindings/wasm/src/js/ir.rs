//! JS/TS IR exports (`Circuit`, `CircuitBuilder`).

use wasm_bindgen::prelude::*;

use crate::core::QasmError;
use crate::core::ir as core_ir;

use super::dto::{
    CircuitStatsDto, InlineOptionsDto, ModifierDto, QregInfoDto, StatsOptionsDto,
    ToQasm2OptionsDto, ToQasm3OptionsDto, VerifyOptionsDto, err_to_js, from_js_opt,
    parse_js_opt_u32, parse_js_opt_u32_array, parse_js_u32, parse_js_u32_array, to_js,
};

/// Verified IR circuit handle.
#[wasm_bindgen]
pub struct Circuit {
    inner: core_ir::Circuit,
}

impl Circuit {
    pub(crate) fn from_core(inner: core_ir::Circuit) -> Self {
        Self { inner }
    }

    pub(crate) fn as_core(&self) -> &core_ir::Circuit {
        &self.inner
    }
}

#[wasm_bindgen]
impl Circuit {
    /// Total logical qubits.
    #[wasm_bindgen(getter, js_name = numQubits)]
    pub fn num_qubits(&self) -> u32 {
        self.inner.num_qubits()
    }

    /// Total declared classical bits.
    #[wasm_bindgen(getter, js_name = numClbits)]
    pub fn num_clbits(&self) -> u64 {
        self.inner.num_clbits()
    }

    /// Coarse 4-tier execution profile (`"pure_unitary"`, `"static"`, `"dynamic_feedback"`, `"full_hybrid"`).
    #[wasm_bindgen(getter)]
    pub fn profile(&self) -> String {
        self.inner.profile().as_str().to_string()
    }

    /// Required execution capability names.
    #[wasm_bindgen(getter)]
    pub fn requirements(&self) -> Result<JsValue, JsValue> {
        to_js(&self.inner.requirements())
    }

    /// Declared quantum register ranges.
    #[wasm_bindgen(getter)]
    pub fn qregs(&self) -> Result<JsValue, JsValue> {
        let dtos: Vec<QregInfoDto> = self.inner.qregs().into_iter().map(Into::into).collect();
        to_js(&dtos)
    }

    /// Looks up the physical qubit binding for `logical`, or returns `undefined`.
    #[wasm_bindgen(js_name = physicalQubit)]
    pub fn physical_qubit(&self, logical: JsValue) -> Result<Option<u32>, JsValue> {
        let logical = parse_js_u32(&logical, "logical").map_err(err_to_js)?;
        self.inner.physical_qubit(logical).map_err(err_to_js)
    }

    /// Computes syntactic and structural circuit statistics without expanding user gates.
    pub fn stats(&self, options: JsValue) -> Result<JsValue, JsValue> {
        let dto: StatsOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let max_work = dto
            .max_work
            .map(|v| v.to_u64("stats.maxWork"))
            .transpose()
            .map_err(err_to_js)?;
        let stats = self.inner.stats(max_work).map_err(err_to_js)?;
        let out = CircuitStatsDto::from(stats);
        to_js(&out)
    }

    /// Inlines composite user gates and optionally decomposes into a target gate basis.
    #[wasm_bindgen(js_name = inlineGates)]
    pub fn inline_gates(&self, options: JsValue) -> Result<Circuit, JsValue> {
        let dto: InlineOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let circuit = self.inner.inline_gates(&opts).map_err(err_to_js)?;
        Ok(Circuit::from_core(circuit))
    }

    /// Lifts and emits this circuit as canonical OpenQASM 2.0 source text.
    #[wasm_bindgen(js_name = toQasm2)]
    pub fn to_qasm2(&self, options: JsValue) -> Result<String, JsValue> {
        let dto: ToQasm2OptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        self.inner.to_qasm2(&opts).map_err(err_to_js)
    }

    /// Lifts and emits this circuit as canonical OpenQASM 3.0 / 3.1 source text.
    #[wasm_bindgen(js_name = toQasm3)]
    pub fn to_qasm3(&self, options: JsValue) -> Result<String, JsValue> {
        let dto: ToQasm3OptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        self.inner.to_qasm3(&opts).map_err(err_to_js)
    }
}

/// Programmatic IR circuit builder producing a sourceless verified `Circuit`.
#[wasm_bindgen]
pub struct CircuitBuilder {
    inner: core_ir::CircuitBuilder,
}

impl Default for CircuitBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl CircuitBuilder {
    /// Creates an empty circuit builder with a single entry block.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            inner: core_ir::CircuitBuilder::new(),
        }
    }

    /// Declares a quantum register and returns its register ID.
    #[wasm_bindgen(js_name = addQreg)]
    pub fn add_qreg(&mut self, name: &str, length: JsValue) -> Result<u32, JsValue> {
        let length = parse_js_u32(&length, "length").map_err(err_to_js)?;
        self.inner.add_qreg(name, length).map_err(err_to_js)
    }

    /// Resolves `(regId, index)` to a logical qubit index.
    pub fn qubit(&self, reg_id: JsValue, index: JsValue) -> Result<u32, JsValue> {
        let reg_id = parse_js_u32(&reg_id, "regId").map_err(err_to_js)?;
        let index = parse_js_u32(&index, "index").map_err(err_to_js)?;
        self.inner.qubit(reg_id, index).map_err(err_to_js)
    }

    /// Declares a scalar classical bit variable and returns its variable ID.
    #[wasm_bindgen(js_name = addBit)]
    pub fn add_bit(&mut self, name: &str) -> Result<u32, JsValue> {
        self.inner.add_bit(name).map_err(err_to_js)
    }

    /// Declares a classical bit register and returns its variable ID.
    #[wasm_bindgen(js_name = addBitReg)]
    pub fn add_bit_reg(&mut self, name: &str, length: JsValue) -> Result<u32, JsValue> {
        let length = parse_js_u32(&length, "length").map_err(err_to_js)?;
        self.inner.add_bit_reg(name, length).map_err(err_to_js)
    }

    /// Appends a standard gate call with optional modifiers.
    pub fn gate(
        &mut self,
        gate_name: &str,
        params: &[f64],
        qubits: JsValue,
        modifiers: JsValue,
    ) -> Result<(), JsValue> {
        let qubits = parse_js_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        let mods: Vec<core_ir::ModifierData> = if modifiers.is_undefined() || modifiers.is_null() {
            Vec::new()
        } else {
            let dtos: Vec<ModifierDto> =
                serde_wasm_bindgen::from_value(modifiers).map_err(|e| {
                    err_to_js(QasmError::invalid_input(format!("invalid modifiers: {e}")))
                })?;
            dtos.into_iter().map(Into::into).collect()
        };
        self.inner
            .gate(gate_name, params, &qubits, &mods)
            .map_err(err_to_js)
    }

    /// Appends a measurement operation.
    pub fn measure(
        &mut self,
        qubit: JsValue,
        var_id: JsValue,
        bit_index: JsValue,
    ) -> Result<(), JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        let var_id = parse_js_opt_u32(&var_id, "varId").map_err(err_to_js)?;
        let bit_index = parse_js_opt_u32(&bit_index, "bitIndex").map_err(err_to_js)?;
        self.inner
            .measure(qubit, var_id, bit_index)
            .map_err(err_to_js)
    }

    /// Appends a `reset` operation on `qubit`.
    pub fn reset(&mut self, qubit: JsValue) -> Result<(), JsValue> {
        let qubit = parse_js_u32(&qubit, "qubit").map_err(err_to_js)?;
        self.inner.reset(qubit).map_err(err_to_js)
    }

    /// Appends a `barrier` across all qubits (`undefined`/`null`) or the given qubit indices.
    pub fn barrier(&mut self, qubits: JsValue) -> Result<(), JsValue> {
        let qubits = parse_js_opt_u32_array(&qubits, "qubits").map_err(err_to_js)?;
        self.inner.barrier(qubits.as_deref()).map_err(err_to_js)
    }

    /// Consumes this builder, verifies the IR, and returns a verified `Circuit`.
    pub fn build(&mut self, options: JsValue) -> Result<Circuit, JsValue> {
        let dto: VerifyOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let circuit = self.inner.build(Some(&opts)).map_err(err_to_js)?;
        Ok(Circuit::from_core(circuit))
    }
}
