//! Serde DTOs strictly scoped to the `js` feature boundary.

use std::collections::BTreeMap;
use std::fmt;

use js_sys::{Array, Uint32Array};
use serde::de::Visitor;
use serde::{Deserialize, Deserializer, Serialize};
use wasm_bindgen::{JsCast, JsValue};

use crate::core::diagnostic::{
    DiagnosticData, DiagnosticLabelData, DiagnosticSpanData, Utf16PosData,
};
use crate::core::frontend::{
    AnalyzeMode, AnalyzeOptions, ConvertOptions, EmitOptionsData, LowerOptions,
};
use crate::core::ir::{
    CircuitStatsData, DepthEstimateData, GateCountData, InlineBasisKind, InlineOptionsData,
    LiftInputKind, ModifierData, QregInfoData, ToQasm2Options, ToQasm3Options, UGateConventionKind,
    VerifyOptionsData,
};
use crate::core::sim::{
    ClassicalRegisterLayoutData, OutputKindValue, PauliKind, PauliTermInput, PrecisionKind,
    ResourceEstimateData, SampleAlgorithmRequest, SampleMetadataData, SampleResultData,
    SimCompileOptions, SimResourceLimits, SimRunOptions,
};
use crate::core::{InputLimits, QasmError, VersionKind, checked_u64_to_usize};

const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991; // 2^53 - 1

/// Parses a JS `number`, `bigint`, or decimal `string` `u64` safely.
pub(crate) enum JsU64 {
    Exact(u64),
    Num(f64),
    Str(String),
    Invalid(String),
}

impl<'de> Deserialize<'de> for JsU64 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct JsU64Visitor;

        impl Visitor<'_> for JsU64Visitor {
            type Value = JsU64;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a non-negative safe integer, BigInt, or decimal string")
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                Ok(JsU64::Exact(v))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                if v < 0 {
                    Ok(JsU64::Invalid("must be a non-negative integer".to_string()))
                } else {
                    Ok(JsU64::Exact(v as u64))
                }
            }

            fn visit_u128<E>(self, v: u128) -> Result<Self::Value, E> {
                match u64::try_from(v) {
                    Ok(val) => Ok(JsU64::Exact(val)),
                    Err(_) => Ok(JsU64::Invalid(
                        "must be a non-negative 64-bit integer".to_string(),
                    )),
                }
            }

            fn visit_i128<E>(self, v: i128) -> Result<Self::Value, E> {
                match u64::try_from(v) {
                    Ok(val) => Ok(JsU64::Exact(val)),
                    Err(_) => Ok(JsU64::Invalid(
                        "must be a non-negative 64-bit integer".to_string(),
                    )),
                }
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(JsU64::Num(v))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(JsU64::Str(v.to_string()))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(JsU64::Str(v))
            }
        }

        deserializer.deserialize_any(JsU64Visitor)
    }
}

impl JsU64 {
    pub(crate) fn to_u64(&self, field: &str) -> Result<u64, QasmError> {
        match self {
            Self::Exact(v) => Ok(*v),
            Self::Num(n) => {
                if !n.is_finite() || *n < 0.0 || n.fract() != 0.0 {
                    return Err(QasmError::invalid_input(format!(
                        "`{field}` must be a non-negative integer"
                    )));
                }
                if *n > MAX_SAFE_INTEGER_U64 as f64 {
                    return Err(QasmError::invalid_input(format!(
                        "`{field}` exceeds JS Number.MAX_SAFE_INTEGER; pass a decimal string or BigInt"
                    )));
                }
                Ok(*n as u64)
            }
            Self::Str(s) => {
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(QasmError::invalid_input(format!(
                        "`{field}` must be a non-negative 64-bit integer"
                    )));
                }
                s.parse::<u64>().map_err(|_| {
                    QasmError::invalid_input(format!(
                        "`{field}` must be a non-negative 64-bit integer"
                    ))
                })
            }
            Self::Invalid(msg) => Err(QasmError::invalid_input(format!("`{field}` {msg}"))),
        }
    }
}

/// Validates a JS `number` at the WASM boundary as an exact `u32` (rejecting NaN, negatives, floats, and `> u32::MAX`).
pub(crate) fn parse_js_u32(val: &JsValue, field: &str) -> Result<u32, QasmError> {
    let Some(n) = val.as_f64() else {
        return Err(QasmError::invalid_input(format!(
            "`{field}` must be a non-negative 32-bit integer"
        )));
    };
    if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n > u32::MAX as f64 {
        return Err(QasmError::invalid_input(format!(
            "`{field}` must be an integer in 0..={}",
            u32::MAX
        )));
    }
    Ok(n as u32)
}

/// Validates an optional JS `number` (`undefined`/`null` -> `None`) as an exact `u32`.
pub(crate) fn parse_js_opt_u32(val: &JsValue, field: &str) -> Result<Option<u32>, QasmError> {
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    parse_js_u32(val, field).map(Some)
}

/// Validates a JS `Array` or `Uint32Array` as `Vec<u32>` without silent modulo wrapping.
pub(crate) fn parse_js_u32_array(val: &JsValue, field: &str) -> Result<Vec<u32>, QasmError> {
    if val.is_instance_of::<Uint32Array>() {
        let arr: Uint32Array = val.clone().unchecked_into();
        return Ok(arr.to_vec());
    }
    if Array::is_array(val) {
        let arr = Array::from(val);
        let len = arr.length() as usize;
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| QasmError::budget(format!("cannot allocate `{field}` buffer")))?;
        for i in 0..arr.length() {
            let elem = arr.get(i);
            out.push(parse_js_u32(&elem, field)?);
        }
        return Ok(out);
    }
    Err(QasmError::invalid_input(format!(
        "`{field}` must be an Array or Uint32Array of non-negative 32-bit integers"
    )))
}

/// Validates an optional JS `Array` or `Uint32Array` (`undefined`/`null` -> `None`).
pub(crate) fn parse_js_opt_u32_array(
    val: &JsValue,
    field: &str,
) -> Result<Option<Vec<u32>>, QasmError> {
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    parse_js_u32_array(val, field).map(Some)
}

/// Converts a [`QasmError`] into a structured JS object thrown as an exception.
pub(crate) fn err_to_js(err: QasmError) -> JsValue {
    let dto = QasmErrorDto::from(&err);
    serde_wasm_bindgen::to_value(&dto).unwrap_or_else(|_| JsValue::from_str(&err.message))
}

/// Serializes any `Serialize` DTO into a JS object using JSON-compatible maps.
pub(crate) fn to_js<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    let serializer = serde_wasm_bindgen::Serializer::json_compatible();
    value
        .serialize(&serializer)
        .map_err(|e| err_to_js(QasmError::invalid_input(e.to_string())))
}

/// Deserializes an optional JS options object (`undefined` / `null` -> `Default`).
pub(crate) fn from_js_opt<T: for<'de> Deserialize<'de> + Default>(
    val: JsValue,
) -> Result<T, QasmError> {
    if val.is_undefined() || val.is_null() {
        return Ok(T::default());
    }
    serde_wasm_bindgen::from_value(val)
        .map_err(|e| QasmError::invalid_input(format!("invalid options: {e}")))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Utf16PosDto {
    pub line: u32,
    pub character: u32,
}

impl From<Utf16PosData> for Utf16PosDto {
    fn from(v: Utf16PosData) -> Self {
        Self {
            line: v.line,
            character: v.character,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticSpanDto {
    pub source_id: String,
    pub filename: String,
    pub start_byte: u32,
    pub end_byte: u32,
    pub start_utf16: Utf16PosDto,
    pub end_utf16: Utf16PosDto,
}

impl From<&DiagnosticSpanData> for DiagnosticSpanDto {
    fn from(v: &DiagnosticSpanData) -> Self {
        Self {
            source_id: v.source_id.clone(),
            filename: v.filename.clone(),
            start_byte: v.start_byte,
            end_byte: v.end_byte,
            start_utf16: v.start_utf16.into(),
            end_utf16: v.end_utf16.into(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticLabelDto {
    pub style: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<DiagnosticSpanDto>,
}

impl From<&DiagnosticLabelData> for DiagnosticLabelDto {
    fn from(v: &DiagnosticLabelData) -> Self {
        Self {
            style: v.style.as_str(),
            message: v.message.clone(),
            span: v.span.as_ref().map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticDto {
    pub severity: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    pub labels: Vec<DiagnosticLabelDto>,
    pub notes: Vec<String>,
}

impl From<&DiagnosticData> for DiagnosticDto {
    fn from(v: &DiagnosticData) -> Self {
        Self {
            severity: v.severity.as_str(),
            code: v.code.clone(),
            message: v.message.clone(),
            labels: v.labels.iter().map(Into::into).collect(),
            notes: v.notes.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QasmErrorDto {
    pub phase: &'static str,
    pub message: String,
    pub diagnostics: Vec<DiagnosticDto>,
    pub diagnostics_truncated: bool,
    pub rendered: String,
}

impl From<&QasmError> for QasmErrorDto {
    fn from(v: &QasmError) -> Self {
        Self {
            phase: v.phase.as_str(),
            message: v.message.clone(),
            diagnostics: v.diagnostics.iter().map(Into::into).collect(),
            diagnostics_truncated: v.diagnostics_truncated,
            rendered: v.rendered.clone(),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InputLimitsDto {
    pub max_bytes: Option<JsU64>,
    pub max_total_include_bytes: Option<JsU64>,
    pub max_includes: Option<u32>,
    pub max_diagnostics: Option<u32>,
}

impl InputLimitsDto {
    pub(crate) fn into_core(self) -> Result<InputLimits, QasmError> {
        let mut limits = InputLimits::default();
        if let Some(v) = self.max_bytes {
            limits.max_bytes = checked_u64_to_usize(v.to_u64("limits.maxBytes")?, "maxBytes")?;
        }
        if let Some(v) = self.max_total_include_bytes {
            limits.max_total_include_bytes = checked_u64_to_usize(
                v.to_u64("limits.maxTotalIncludeBytes")?,
                "maxTotalIncludeBytes",
            )?;
        }
        if let Some(v) = self.max_includes {
            limits.max_includes = v as usize;
        }
        if let Some(v) = self.max_diagnostics {
            limits.max_diagnostics = v as usize;
        }
        Ok(limits)
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AnalyzeOptionsDto {
    pub version: Option<String>,
    pub filename: Option<String>,
    pub source_id: Option<String>,
    pub mode: Option<String>,
    pub includes: Option<BTreeMap<String, String>>,
    pub limits: Option<InputLimitsDto>,
}

impl AnalyzeOptionsDto {
    pub(crate) fn into_core(self) -> Result<AnalyzeOptions, QasmError> {
        let version = match self.version.as_deref() {
            None | Some("auto") => None,
            Some(v) => Some(VersionKind::parse(v)?),
        };
        let mode = match self.mode.as_deref() {
            None | Some("strict") => AnalyzeMode::Strict,
            Some("relaxed") => AnalyzeMode::Relaxed,
            Some(other) => {
                return Err(QasmError::invalid_input(format!(
                    "unsupported mode `{other}`; expected \"strict\" or \"relaxed\""
                )));
            }
        };
        let includes = self
            .includes
            .map(|m| m.into_iter().collect())
            .unwrap_or_default();
        let limits = match self.limits {
            Some(l) => l.into_core()?,
            None => InputLimits::default(),
        };
        Ok(AnalyzeOptions {
            version,
            filename: self.filename,
            source_id: self.source_id,
            mode,
            includes,
            limits,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LowerOptionsDto {
    pub max_ops: Option<JsU64>,
    pub max_work: Option<JsU64>,
    pub allow_uninitialized: Option<bool>,
}

impl LowerOptionsDto {
    pub(crate) fn into_core(self) -> Result<LowerOptions, QasmError> {
        Ok(LowerOptions {
            max_ops: self.max_ops.map(|v| v.to_u64("lower.maxOps")).transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("lower.maxWork"))
                .transpose()?,
            allow_uninitialized: self.allow_uninitialized,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatsOptionsDto {
    pub max_work: Option<JsU64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QregInfoDto {
    pub name: String,
    pub offset: u32,
    pub length: u32,
}

impl From<QregInfoData> for QregInfoDto {
    fn from(v: QregInfoData) -> Self {
        Self {
            name: v.name,
            offset: v.offset,
            length: v.length,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GateCountDto {
    pub name: String,
    pub count: u64,
}

impl From<GateCountData> for GateCountDto {
    fn from(v: GateCountData) -> Self {
        Self {
            name: v.name,
            count: v.count,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum DepthEstimateDto {
    Exact { value: u64 },
    Dynamic,
}

impl From<DepthEstimateData> for DepthEstimateDto {
    fn from(v: DepthEstimateData) -> Self {
        match v {
            DepthEstimateData::Exact(value) => Self::Exact { value },
            DepthEstimateData::Dynamic => Self::Dynamic,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CircuitStatsDto {
    pub num_qubits: u32,
    pub num_qregs: u64,
    pub num_clbits: u64,
    pub num_vars: u64,
    pub num_gate_defs: u64,
    pub num_opaque_defs: u64,
    pub num_blocks: u64,
    pub total_ops: u64,
    pub standard_gate_counts: Vec<GateCountDto>,
    pub user_gate_counts: Vec<GateCountDto>,
    pub single_qubit_gates: u64,
    pub two_qubit_gates: u64,
    pub multi_qubit_gates: u64,
    pub measure_count: u64,
    pub reset_count: u64,
    pub barrier_count: u64,
    pub control_flow_ops: u64,
    pub depth: DepthEstimateDto,
    pub profile: &'static str,
    pub requirements: Vec<String>,
}

impl From<CircuitStatsData> for CircuitStatsDto {
    fn from(v: CircuitStatsData) -> Self {
        Self {
            num_qubits: v.num_qubits,
            num_qregs: v.num_qregs,
            num_clbits: v.num_clbits,
            num_vars: v.num_vars,
            num_gate_defs: v.num_gate_defs,
            num_opaque_defs: v.num_opaque_defs,
            num_blocks: v.num_blocks,
            total_ops: v.total_ops,
            standard_gate_counts: v.standard_gate_counts.into_iter().map(Into::into).collect(),
            user_gate_counts: v.user_gate_counts.into_iter().map(Into::into).collect(),
            single_qubit_gates: v.single_qubit_gates,
            two_qubit_gates: v.two_qubit_gates,
            multi_qubit_gates: v.multi_qubit_gates,
            measure_count: v.measure_count,
            reset_count: v.reset_count,
            barrier_count: v.barrier_count,
            control_flow_ops: v.control_flow_ops,
            depth: v.depth.into(),
            profile: v.profile.as_str(),
            requirements: v.requirements,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SimCompileOptionsDto {
    pub precision: Option<String>,
    pub fusion: Option<bool>,
    pub cache_prefix: Option<bool>,
    pub stabilizer_joint: Option<bool>,
    pub compress_qubits: Option<bool>,
    pub split_components: Option<bool>,
    pub max_instructions: Option<JsU64>,
    pub max_work: Option<JsU64>,
}

impl SimCompileOptionsDto {
    pub(crate) fn into_core(self) -> Result<SimCompileOptions, QasmError> {
        let precision = match self.precision.as_deref() {
            None => None,
            Some("double") => Some(PrecisionKind::Double),
            Some("single") => Some(PrecisionKind::Single),
            Some(other) => {
                return Err(QasmError::invalid_input(format!(
                    "unsupported precision `{other}`; expected \"double\" or \"single\""
                )));
            }
        };
        Ok(SimCompileOptions {
            precision,
            fusion: self.fusion,
            cache_prefix: self.cache_prefix,
            stabilizer_joint: self.stabilizer_joint,
            compress_qubits: self.compress_qubits,
            split_components: self.split_components,
            max_instructions: self
                .max_instructions
                .map(|v| v.to_u64("compile.maxInstructions"))
                .transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("compile.maxWork"))
                .transpose()?,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SimResourceLimitsDto {
    pub max_threads: Option<u32>,
    pub max_bytes: Option<JsU64>,
    pub max_shots: Option<JsU64>,
    pub max_output_bytes: Option<JsU64>,
    pub max_execution_work: Option<JsU64>,
}

impl SimResourceLimitsDto {
    pub(crate) fn into_core(self) -> Result<SimResourceLimits, QasmError> {
        Ok(SimResourceLimits {
            max_threads: self.max_threads,
            max_bytes: self
                .max_bytes
                .map(|v| v.to_u64("limits.maxBytes"))
                .transpose()?,
            max_shots: self
                .max_shots
                .map(|v| v.to_u64("limits.maxShots"))
                .transpose()?,
            max_output_bytes: self
                .max_output_bytes
                .map(|v| v.to_u64("limits.maxOutputBytes"))
                .transpose()?,
            max_execution_work: self
                .max_execution_work
                .map(|v| v.to_u64("limits.maxExecutionWork"))
                .transpose()?,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunOptionsDto {
    pub shots: Option<JsU64>,
    pub seed: Option<JsU64>,
    pub memory: Option<bool>,
}

impl RunOptionsDto {
    pub(crate) fn into_core(self) -> Result<SimRunOptions, QasmError> {
        let shots = match self.shots {
            Some(v) => v.to_u64("run.shots")?,
            None => 1,
        };
        let seed = match self.seed {
            Some(v) => v.to_u64("run.seed")?,
            None => 0,
        };
        Ok(SimRunOptions {
            shots,
            seed,
            memory: self.memory.unwrap_or(false),
        })
    }
}

pub(crate) fn parse_output_kind(s: &str) -> Result<OutputKindValue, QasmError> {
    match s {
        "statevector" => Ok(OutputKindValue::Statevector),
        "samples" => Ok(OutputKindValue::Samples),
        "stabilizer_samples" => Ok(OutputKindValue::StabilizerSamples),
        _ => Err(QasmError::invalid_input(format!(
            "unsupported outputKind `{s}`; expected \"statevector\", \"samples\", or \"stabilizer_samples\""
        ))),
    }
}

pub(crate) fn parse_sample_algorithm(s: Option<&str>) -> Result<SampleAlgorithmRequest, QasmError> {
    match s {
        None | Some("auto") => Ok(SampleAlgorithmRequest::Auto),
        Some("statevector") => Ok(SampleAlgorithmRequest::Statevector),
        Some("stabilizer") => Ok(SampleAlgorithmRequest::Stabilizer),
        Some(other) => Err(QasmError::invalid_input(format!(
            "unsupported sampling algorithm `{other}`; expected \"auto\", \"statevector\", or \"stabilizer\""
        ))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PauliOpDto {
    pub qubit: u32,
    pub op: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PauliTermDto {
    pub coeff: f64,
    pub ops: Vec<PauliOpDto>,
}

impl PauliTermDto {
    pub(crate) fn into_core(self) -> Result<PauliTermInput, QasmError> {
        let mut ops = Vec::with_capacity(self.ops.len());
        for factor in self.ops {
            let op = match factor.op.as_str() {
                "I" | "i" => PauliKind::I,
                "X" | "x" => PauliKind::X,
                "Y" | "y" => PauliKind::Y,
                "Z" | "z" => PauliKind::Z,
                other => {
                    return Err(QasmError::invalid_input(format!(
                        "unsupported Pauli operator `{other}`; expected \"I\", \"X\", \"Y\", or \"Z\""
                    )));
                }
            };
            ops.push((factor.qubit, op));
        }
        Ok(PauliTermInput {
            coeff: self.coeff,
            ops,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClassicalRegisterLayoutDto {
    pub name: String,
    pub offset: u64,
    pub width: u64,
}

impl From<ClassicalRegisterLayoutData> for ClassicalRegisterLayoutDto {
    fn from(v: ClassicalRegisterLayoutData) -> Self {
        Self {
            name: v.name,
            offset: v.offset,
            width: v.width,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SampleMetadataDto {
    pub precision: &'static str,
    pub threads: u32,
    pub shots: u64,
    pub seed: String,
    pub rng: String,
    pub algorithm: String,
    pub num_qubits: u32,
    pub execution_width: u32,
    pub evolutions: u64,
}

impl From<SampleMetadataData> for SampleMetadataDto {
    fn from(v: SampleMetadataData) -> Self {
        Self {
            precision: v.precision.as_str(),
            threads: v.threads,
            shots: v.shots,
            seed: v.seed.to_string(),
            rng: v.rng,
            algorithm: v.algorithm,
            num_qubits: v.num_qubits,
            execution_width: v.execution_width,
            evolutions: v.evolutions,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SampleResultDto {
    pub layout: Vec<ClassicalRegisterLayoutDto>,
    pub counts: Vec<(String, u64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<Vec<String>>,
    pub metadata: SampleMetadataDto,
}

impl From<SampleResultData> for SampleResultDto {
    fn from(v: SampleResultData) -> Self {
        Self {
            layout: v.layout.into_iter().map(Into::into).collect(),
            counts: v.counts,
            memory: v.memory,
            metadata: v.metadata.into(),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EmitOptionsDto {
    pub inline_includes: Option<bool>,
    pub preserve_stdlib_include: Option<bool>,
    pub max_bytes: Option<JsU64>,
}

impl EmitOptionsDto {
    pub(crate) fn into_core(self) -> Result<EmitOptionsData, QasmError> {
        Ok(EmitOptionsData {
            inline_includes: self.inline_includes,
            preserve_stdlib_include: self.preserve_stdlib_include,
            max_bytes: self
                .max_bytes
                .map(|v| v.to_u64("emit.maxBytes"))
                .transpose()?,
        })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum InlineBasisDto {
    Preset(String),
    Custom { custom: Vec<String> },
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InlineOptionsDto {
    pub basis: Option<InlineBasisDto>,
    pub allow_opaque: Option<bool>,
    pub max_inlined_ops: Option<JsU64>,
    pub max_call_depth: Option<JsU64>,
    pub max_pow_unroll: Option<u32>,
    pub max_generated_exprs: Option<JsU64>,
    pub max_work: Option<JsU64>,
    pub prune_unused_gates: Option<bool>,
}

impl InlineOptionsDto {
    pub(crate) fn into_core(self) -> Result<InlineOptionsData, QasmError> {
        let basis = match self.basis {
            None => InlineBasisKind::AllStandard,
            Some(InlineBasisDto::Preset(s)) => match s.as_str() {
                "all_standard" | "allStandard" => InlineBasisKind::AllStandard,
                "universal_u_cx" | "universalUCx" => InlineBasisKind::UniversalUCx,
                other => {
                    return Err(QasmError::invalid_input(format!(
                        "unsupported inline basis `{other}`; expected \"all_standard\", \"universal_u_cx\", or {{ custom: [...] }}"
                    )));
                }
            },
            Some(InlineBasisDto::Custom { custom }) => InlineBasisKind::Custom(custom),
        };
        Ok(InlineOptionsData {
            basis,
            allow_opaque: self.allow_opaque,
            max_inlined_ops: self
                .max_inlined_ops
                .map(|v| v.to_u64("inline.maxInlinedOps"))
                .transpose()?,
            max_call_depth: self
                .max_call_depth
                .map(|v| v.to_u64("inline.maxCallDepth"))
                .transpose()?,
            max_pow_unroll: self.max_pow_unroll,
            max_generated_exprs: self
                .max_generated_exprs
                .map(|v| v.to_u64("inline.maxGeneratedExprs"))
                .transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("inline.maxWork"))
                .transpose()?,
            prune_unused_gates: self.prune_unused_gates,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ToQasm2OptionsDto {
    pub u_convention: Option<String>,
    pub drop_uncontrolled_gphase: Option<bool>,
    pub synthesize_standard_gate_defs: Option<bool>,
    pub max_statements: Option<JsU64>,
    pub max_work: Option<JsU64>,
    pub max_barrier_qubits: Option<JsU64>,
    pub max_bytes: Option<JsU64>,
}

impl ToQasm2OptionsDto {
    pub(crate) fn into_core(self) -> Result<ToQasm2Options, QasmError> {
        let u_convention = match self.u_convention.as_deref() {
            None => None,
            Some("qiskit") => Some(UGateConventionKind::Qiskit),
            Some("spec_su2" | "specSu2") => Some(UGateConventionKind::SpecSu2),
            Some(other) => {
                return Err(QasmError::invalid_input(format!(
                    "unsupported uConvention `{other}`; expected \"qiskit\" or \"spec_su2\""
                )));
            }
        };
        Ok(ToQasm2Options {
            u_convention,
            drop_uncontrolled_gphase: self.drop_uncontrolled_gphase,
            synthesize_standard_gate_defs: self.synthesize_standard_gate_defs,
            max_statements: self
                .max_statements
                .map(|v| v.to_u64("toQasm2.maxStatements"))
                .transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("toQasm2.maxWork"))
                .transpose()?,
            max_barrier_qubits: self
                .max_barrier_qubits
                .map(|v| v.to_u64("toQasm2.maxBarrierQubits"))
                .transpose()?,
            max_bytes: self
                .max_bytes
                .map(|v| v.to_u64("toQasm2.maxBytes"))
                .transpose()?,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ToQasm3OptionsDto {
    pub version: Option<String>,
    pub input: Option<String>,
    pub max_bytes: Option<JsU64>,
    pub max_work: Option<JsU64>,
}

impl ToQasm3OptionsDto {
    pub(crate) fn into_core(self) -> Result<ToQasm3Options, QasmError> {
        let version = self
            .version
            .as_deref()
            .map(VersionKind::parse)
            .transpose()?;
        let input = match self.input.as_deref() {
            None => None,
            Some("require_reset" | "requireReset") => Some(LiftInputKind::RequireReset),
            Some("host_prepared" | "hostPrepared") => Some(LiftInputKind::HostPrepared),
            Some("reset_to_zero" | "resetToZero") => Some(LiftInputKind::ResetToZero),
            Some(other) => {
                return Err(QasmError::invalid_input(format!(
                    "unsupported toQasm3 input `{other}`; expected \"require_reset\", \"host_prepared\", or \"reset_to_zero\""
                )));
            }
        };
        Ok(ToQasm3Options {
            version,
            input,
            max_bytes: self
                .max_bytes
                .map(|v| v.to_u64("toQasm3.maxBytes"))
                .transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("toQasm3.maxWork"))
                .transpose()?,
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ConvertOptionsDto {
    pub analyze: Option<AnalyzeOptionsDto>,
    pub lower: Option<LowerOptionsDto>,
    pub to_qasm2: Option<ToQasm2OptionsDto>,
    pub to_qasm3: Option<ToQasm3OptionsDto>,
}

impl ConvertOptionsDto {
    pub(crate) fn into_core(self) -> Result<ConvertOptions, QasmError> {
        Ok(ConvertOptions {
            analyze: self
                .analyze
                .map(AnalyzeOptionsDto::into_core)
                .transpose()?
                .unwrap_or_default(),
            lower: self
                .lower
                .map(LowerOptionsDto::into_core)
                .transpose()?
                .unwrap_or_default(),
            to_qasm2: self
                .to_qasm2
                .map(ToQasm2OptionsDto::into_core)
                .transpose()?
                .unwrap_or_default(),
            to_qasm3: self
                .to_qasm3
                .map(ToQasm3OptionsDto::into_core)
                .transpose()?
                .unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ModifierDto {
    Inv,
    Pow { exponent: f64 },
    Ctrl { qubits: Vec<u32> },
    NegCtrl { qubits: Vec<u32> },
}

impl From<ModifierDto> for ModifierData {
    fn from(v: ModifierDto) -> Self {
        match v {
            ModifierDto::Inv => Self::Inv,
            ModifierDto::Pow { exponent } => Self::Pow(exponent),
            ModifierDto::Ctrl { qubits } => Self::Ctrl(qubits),
            ModifierDto::NegCtrl { qubits } => Self::NegCtrl(qubits),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct VerifyOptionsDto {
    pub max_ops: Option<JsU64>,
    pub max_work: Option<JsU64>,
    pub max_operands: Option<JsU64>,
    pub max_expr_nodes: Option<JsU64>,
    pub max_expr_depth: Option<JsU64>,
}

impl VerifyOptionsDto {
    pub(crate) fn into_core(self) -> Result<VerifyOptionsData, QasmError> {
        Ok(VerifyOptionsData {
            max_ops: self
                .max_ops
                .map(|v| v.to_u64("verify.maxOps"))
                .transpose()?,
            max_work: self
                .max_work
                .map(|v| v.to_u64("verify.maxWork"))
                .transpose()?,
            max_operands: self
                .max_operands
                .map(|v| v.to_u64("verify.maxOperands"))
                .transpose()?,
            max_expr_nodes: self
                .max_expr_nodes
                .map(|v| v.to_u64("verify.maxExprNodes"))
                .transpose()?,
            max_expr_depth: self
                .max_expr_depth
                .map(|v| v.to_u64("verify.maxExprDepth"))
                .transpose()?,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResourceEstimateDto {
    pub precision: &'static str,
    pub threads: u32,
    pub worker_bytes: u64,
    pub prefix_bytes: u64,
    pub plan_bytes: u64,
    pub state_bytes: u64,
    pub shots: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    pub classical_bytes: u64,
    pub measurement_bytes: u64,
    pub index_bytes: u64,
    pub layout_bytes: u64,
    pub counts_bytes: u64,
    pub memory_bytes: u64,
    pub output_bytes: u64,
    pub peak_bytes: u64,
    pub execution_work: u64,
    pub within_limits: bool,
}

impl From<ResourceEstimateData> for ResourceEstimateDto {
    fn from(v: ResourceEstimateData) -> Self {
        Self {
            precision: v.precision.as_str(),
            threads: v.threads,
            worker_bytes: v.worker_bytes,
            prefix_bytes: v.prefix_bytes,
            plan_bytes: v.plan_bytes,
            state_bytes: v.state_bytes,
            shots: v.shots,
            algorithm: v.algorithm,
            classical_bytes: v.classical_bytes,
            measurement_bytes: v.measurement_bytes,
            index_bytes: v.index_bytes,
            layout_bytes: v.layout_bytes,
            counts_bytes: v.counts_bytes,
            memory_bytes: v.memory_bytes,
            output_bytes: v.output_bytes,
            peak_bytes: v.peak_bytes,
            execution_work: v.execution_work,
            within_limits: v.within_limits,
        }
    }
}
