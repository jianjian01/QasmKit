//! Pure-Rust shared facade for QasmKit WASM bindings.
//!
//! All JS/TS and WASI Preview 2 Component exports delegate to this module so
//! error models, diagnostic rendering, resource limits, and simulation semantics
//! stay identical across targets.

#![forbid(unsafe_code)]

pub mod diagnostic;
pub mod frontend;
pub mod ir;
pub mod sim;

use std::fmt;
use std::sync::Arc;

use qasmkit_common::SourceMap;

pub use diagnostic::{
    DiagnosticData, DiagnosticLabelData, DiagnosticSpanData, LabelStyleKind, SeverityKind,
    Utf16PosData,
};

/// Default maximum root source size in UTF-8 bytes (`8 MiB`).
pub const DEFAULT_MAX_BYTES: usize = 8 << 20;
/// Default maximum combined include size in UTF-8 bytes (`16 MiB`).
pub const DEFAULT_MAX_TOTAL_INCLUDE_BYTES: usize = 16 << 20;
/// Default maximum number of virtual include files (`256`).
pub const DEFAULT_MAX_INCLUDES: usize = 256;
/// Default maximum number of diagnostics returned per call (`1024`).
pub const DEFAULT_MAX_DIAGNOSTICS: usize = 1024;
/// Maximum virtual path length in bytes (`4096`).
pub const MAX_PATH_BYTES: usize = 4096;

/// Default WASM simulator maximum managed memory (`256 MiB`).
pub const DEFAULT_SIM_MAX_BYTES: u64 = 256 << 20;
/// Default WASM simulator maximum single output size (`64 MiB`).
pub const DEFAULT_SIM_MAX_OUTPUT_BYTES: u64 = 64 << 20;
/// Default WASM simulator maximum sampling shots (`1_000_000`).
pub const DEFAULT_SIM_MAX_SHOTS: u64 = 1_000_000;
/// Default WASM simulator maximum estimated execution work (`1 << 30`).
pub const DEFAULT_SIM_MAX_EXECUTION_WORK: u64 = 1 << 30;
/// Default WASM simulator thread count (forced to `1` on wasm).
pub const DEFAULT_SIM_MAX_THREADS: usize = 1;

/// OpenQASM language version supported by the WASM bindings.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum VersionKind {
    /// OpenQASM 2.0.
    Qasm20,
    /// OpenQASM 3.0.
    Qasm30,
    /// OpenQASM 3.1.
    Qasm31,
}

impl VersionKind {
    /// Returns the canonical version string (`"2.0"`, `"3.0"`, or `"3.1"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Qasm20 => "2.0",
            Self::Qasm30 => "3.0",
            Self::Qasm31 => "3.1",
        }
    }

    /// Parses a version string (`"2.0"`, `"3.0"`, `"3.1"`).
    pub fn parse(s: &str) -> Result<Self, QasmError> {
        match s {
            "2.0" => Ok(Self::Qasm20),
            "3.0" => Ok(Self::Qasm30),
            "3.1" => Ok(Self::Qasm31),
            _ => Err(QasmError::invalid_input(format!(
                "unsupported OpenQASM version `{s}`; expected \"2.0\", \"3.0\", or \"3.1\""
            ))),
        }
    }
}

impl fmt::Display for VersionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Processing phase in which a [`QasmError`] occurred.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ErrorPhase {
    /// Caller-provided argument or option validation failed.
    InvalidInput,
    /// Lexing or parsing failed.
    Parse,
    /// Semantic analysis failed.
    Semantic,
    /// Frontend-to-IR lowering failed.
    Lower,
    /// IR verification failed.
    Verify,
    /// Circuit statistics analysis failed.
    Stats,
    /// Gate inlining or basis decomposition failed.
    Inline,
    /// IR-to-frontend lifting failed.
    Lift,
    /// Source emission failed.
    Emit,
    /// Simulator compilation failed.
    Compile,
    /// Simulator execution failed.
    Simulate,
    /// Input, memory, output, or work budget was exceeded.
    Budget,
}

impl ErrorPhase {
    /// Returns the canonical snake_case name of this phase.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "invalid_input",
            Self::Parse => "parse",
            Self::Semantic => "semantic",
            Self::Lower => "lower",
            Self::Verify => "verify",
            Self::Stats => "stats",
            Self::Inline => "inline",
            Self::Lift => "lift",
            Self::Emit => "emit",
            Self::Compile => "compile",
            Self::Simulate => "simulate",
            Self::Budget => "budget",
        }
    }
}

impl fmt::Display for ErrorPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Shared source snapshot kept alive by handles (`Program`, `Circuit`, `AnalysisResult`)
/// so downstream diagnostics resolve spans and render source excerpts.
#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    sources: Arc<SourceMap>,
    root_source_id: String,
}

impl SourceSnapshot {
    /// Creates a new snapshot wrapping a `SourceMap` and canonical root source identifier.
    pub fn new(sources: SourceMap, root_source_id: String) -> Self {
        Self {
            sources: Arc::new(sources),
            root_source_id,
        }
    }

    /// Returns the underlying `SourceMap`.
    pub fn sources(&self) -> &SourceMap {
        &self.sources
    }

    /// Returns the canonical root source identifier.
    pub fn root_source_id(&self) -> &str {
        &self.root_source_id
    }
}

/// Unified structured error returned across JS/TS and WASI boundaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QasmError {
    /// Processing phase where the failure occurred.
    pub phase: ErrorPhase,
    /// Primary human-readable error message.
    pub message: String,
    /// Structured diagnostics (bounded by `max_diagnostics`).
    pub diagnostics: Vec<DiagnosticData>,
    /// Whether additional diagnostics were omitted due to the diagnostic limit.
    pub diagnostics_truncated: bool,
    /// Pre-rendered plain-text diagnostic summary for immediate display.
    pub rendered: String,
}

impl QasmError {
    /// Constructs a simple error with no underlying compiler diagnostics.
    pub fn simple(phase: ErrorPhase, message: impl Into<String>) -> Self {
        let message = message.into();
        let rendered = format!("error: {message}");
        Self {
            phase,
            message,
            diagnostics: Vec::new(),
            diagnostics_truncated: false,
            rendered,
        }
    }

    /// Constructs an [`ErrorPhase::InvalidInput`] error.
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::simple(ErrorPhase::InvalidInput, message)
    }

    /// Constructs an [`ErrorPhase::Budget`] error.
    pub fn budget(message: impl Into<String>) -> Self {
        Self::simple(ErrorPhase::Budget, message)
    }

    /// Constructs a `QasmError` from core compiler/IR/simulator diagnostics.
    pub fn from_diagnostics(
        phase: ErrorPhase,
        raw: &[qasmkit_common::Diagnostic],
        snapshot: Option<&SourceSnapshot>,
        max_diagnostics: usize,
        already_truncated: bool,
    ) -> Self {
        let (diagnostics, truncated) =
            diagnostic::convert_diagnostics(raw, snapshot, max_diagnostics, already_truncated);
        let message = diagnostics
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| format!("{phase} failed"));
        let slice_len = raw.len().min(max_diagnostics);
        let rendered = diagnostic::render_raw_diagnostics(&raw[..slice_len], snapshot, false);
        Self {
            phase,
            message,
            diagnostics,
            diagnostics_truncated: truncated,
            rendered,
        }
    }
}

impl fmt::Display for QasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.phase, self.message)
    }
}

impl std::error::Error for QasmError {}

/// Checked conversion from `u64` to `usize` for 32-bit WASM safety.
pub fn checked_u64_to_usize(value: u64, field: &str) -> Result<usize, QasmError> {
    usize::try_from(value).map_err(|_| {
        QasmError::invalid_input(format!(
            "`{field}` value {value} exceeds platform address range"
        ))
    })
}

/// Checked conversion from `u64` to `u32`.
pub fn checked_u64_to_u32(value: u64, field: &str) -> Result<u32, QasmError> {
    u32::try_from(value)
        .map_err(|_| QasmError::invalid_input(format!("`{field}` value {value} exceeds u32 range")))
}

/// Input size and diagnostic limits for frontend entrypoints.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct InputLimits {
    /// Maximum root source length in UTF-8 bytes.
    pub max_bytes: usize,
    /// Maximum combined length of all virtual includes in UTF-8 bytes.
    pub max_total_include_bytes: usize,
    /// Maximum number of virtual include files.
    pub max_includes: usize,
    /// Maximum number of diagnostics retained per call.
    pub max_diagnostics: usize,
}

impl Default for InputLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_total_include_bytes: DEFAULT_MAX_TOTAL_INCLUDE_BYTES,
            max_includes: DEFAULT_MAX_INCLUDES,
            max_diagnostics: DEFAULT_MAX_DIAGNOSTICS,
        }
    }
}
