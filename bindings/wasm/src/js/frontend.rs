//! JS/TS frontend exports (`detectVersion`, `analyze`, `normalize`, `qasm2ToQasm3`, `qasm3ToQasm2`, `AnalysisResult`, `Program`).

use wasm_bindgen::prelude::*;

use crate::core::frontend as core_fe;

use super::dto::{
    AnalyzeOptionsDto, ConvertOptionsDto, DiagnosticDto, EmitOptionsDto, LowerOptionsDto,
    err_to_js, from_js_opt, to_js,
};
use super::ir::Circuit;

/// Detects the OpenQASM version header (`"2.0"`, `"3.0"`, `"3.1"`, or `undefined`).
#[wasm_bindgen(js_name = detectVersion)]
pub fn detect_version(source: &str) -> Option<String> {
    core_fe::detect_version(source).map(|v| v.as_str().to_string())
}

/// Verified OpenQASM program handle holding its source snapshot.
#[wasm_bindgen]
pub struct Program {
    inner: core_fe::Program,
}

#[wasm_bindgen]
impl Program {
    /// Effective OpenQASM version string (`"2.0"`, `"3.0"`, or `"3.1"`).
    #[wasm_bindgen(getter)]
    pub fn version(&self) -> String {
        self.inner.version().as_str().to_string()
    }

    /// Lowers this verified program into a verified `Circuit`.
    #[wasm_bindgen(js_name = toIr)]
    pub fn to_ir(&self, options: JsValue) -> Result<Circuit, JsValue> {
        let dto: LowerOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        let circuit = self.inner.to_ir(&opts).map_err(err_to_js)?;
        Ok(Circuit::from_core(circuit))
    }

    /// Emits this verified program as canonical OpenQASM source text.
    pub fn emit(&self, options: JsValue) -> Result<String, JsValue> {
        let dto: EmitOptionsDto = from_js_opt(options).map_err(err_to_js)?;
        let opts = dto.into_core().map_err(err_to_js)?;
        self.inner.emit(&opts).map_err(err_to_js)
    }
}

/// Result of `analyze()`, holding structured diagnostics and optional `Program`.
#[wasm_bindgen]
pub struct AnalysisResult {
    inner: core_fe::AnalysisResult,
}

#[wasm_bindgen]
impl AnalysisResult {
    /// Whether analysis succeeded with a verified program.
    #[wasm_bindgen(getter)]
    pub fn ok(&self) -> bool {
        self.inner.ok()
    }

    /// Effective OpenQASM version (`"2.0"`, `"3.0"`, `"3.1"`, or `undefined`).
    #[wasm_bindgen(getter)]
    pub fn version(&self) -> Option<String> {
        self.inner.version().map(|v| v.as_str().to_string())
    }

    /// Structured diagnostics (bounded by `limits.maxDiagnostics`).
    #[wasm_bindgen(getter)]
    pub fn diagnostics(&self) -> Result<JsValue, JsValue> {
        let dtos: Vec<DiagnosticDto> = self.inner.diagnostics().iter().map(Into::into).collect();
        to_js(&dtos)
    }

    /// Whether additional diagnostics were omitted.
    #[wasm_bindgen(getter, js_name = diagnosticsTruncated)]
    pub fn diagnostics_truncated(&self) -> bool {
        self.inner.diagnostics_truncated()
    }

    /// Renders diagnostics as plain (`rich = false`) or rich contextual text (`rich = true`).
    #[wasm_bindgen(js_name = renderDiagnostics)]
    pub fn render_diagnostics(&self, rich: Option<bool>) -> String {
        self.inner.render_diagnostics(rich.unwrap_or(false))
    }

    /// Takes ownership of the verified `Program` (returns `undefined` if failed or already taken).
    #[wasm_bindgen(js_name = takeProgram)]
    pub fn take_program(&mut self) -> Option<Program> {
        self.inner.take_program().map(|inner| Program { inner })
    }
}

/// Analyzes OpenQASM source text and returns an `AnalysisResult` handle.
#[wasm_bindgen]
pub fn analyze(source: &str, options: JsValue) -> Result<AnalysisResult, JsValue> {
    let dto: AnalyzeOptionsDto = from_js_opt(options).map_err(err_to_js)?;
    let opts = dto.into_core().map_err(err_to_js)?;
    let result = core_fe::analyze(source, &opts).map_err(err_to_js)?;
    Ok(AnalysisResult { inner: result })
}

/// Syntax-checks and canonically formats OpenQASM source text without resolving includes.
#[wasm_bindgen]
pub fn normalize(
    source: &str,
    analyze_options: JsValue,
    emit_options: JsValue,
) -> Result<String, JsValue> {
    let a_dto: AnalyzeOptionsDto = from_js_opt(analyze_options).map_err(err_to_js)?;
    let e_dto: EmitOptionsDto = from_js_opt(emit_options).map_err(err_to_js)?;
    let a_opts = a_dto.into_core().map_err(err_to_js)?;
    let e_opts = e_dto.into_core().map_err(err_to_js)?;
    core_fe::normalize(source, &a_opts, &e_opts).map_err(err_to_js)
}

/// Converts OpenQASM 2.0 source text into OpenQASM 3.0 / 3.1 via verified IR.
#[wasm_bindgen(js_name = qasm2ToQasm3)]
pub fn qasm2_to_qasm3(source: &str, options: JsValue) -> Result<String, JsValue> {
    let dto: ConvertOptionsDto = from_js_opt(options).map_err(err_to_js)?;
    let opts = dto.into_core().map_err(err_to_js)?;
    core_fe::qasm2_to_qasm3(source, &opts).map_err(err_to_js)
}

/// Converts OpenQASM 3.0 / 3.1 source text into OpenQASM 2.0 via verified IR.
#[wasm_bindgen(js_name = qasm3ToQasm2)]
pub fn qasm3_to_qasm2(source: &str, options: JsValue) -> Result<String, JsValue> {
    let dto: ConvertOptionsDto = from_js_opt(options).map_err(err_to_js)?;
    let opts = dto.into_core().map_err(err_to_js)?;
    core_fe::qasm3_to_qasm2(source, &opts).map_err(err_to_js)
}
