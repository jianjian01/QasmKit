//! Pure-Rust shared facade for QasmKit C/C++ bindings.
//!
//! All business logic, input/memory budgeting, error classification, and
//! core-crate orchestration live here without any `unsafe` code.

#![forbid(unsafe_code)]

pub mod diagnostic;
pub mod frontend;
pub mod ir;
pub mod sim;

use std::fmt;
use std::sync::Arc;

use qasmkit_common::{Diagnostic, SourceMap};

pub use diagnostic::{
    DiagnosticData, DiagnosticLabelData, DiagnosticSpanData, LabelStyleKind, SeverityKind,
    Utf16PosData, convert_diagnostics, render_raw_diagnostics,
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

/// Immutable shared snapshot of a `SourceMap` and its root virtual source ID.
#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    sources: Arc<SourceMap>,
    root_source_id: Arc<str>,
}

impl SourceSnapshot {
    /// Wraps a `SourceMap` and canonical root source identifier.
    pub fn new(sources: SourceMap, root_source_id: impl Into<Arc<str>>) -> Self {
        Self {
            sources: Arc::new(sources),
            root_source_id: root_source_id.into(),
        }
    }

    /// Borrows the underlying `SourceMap`.
    pub fn sources(&self) -> &SourceMap {
        &self.sources
    }

    /// Returns the canonical root source identifier.
    pub fn root_source_id(&self) -> &str {
        &self.root_source_id
    }
}

/// OpenQASM language version supported by the C/C++ bindings.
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
}

impl fmt::Display for VersionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// High-level status classification for [`QasmError`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ErrorStatus {
    /// Invalid argument (null pointer, invalid UTF-8, bad `struct_size`, out-of-range index).
    InvalidArgument,
    /// Lexing or parsing failed.
    ParseError,
    /// Semantic analysis failed.
    SemanticError,
    /// Frontend-to-IR lowering failed.
    LowerError,
    /// IR verification failed.
    VerifyError,
    /// IR construction or transformation error.
    IrError,
    /// Source emission failed.
    EmitError,
    /// Simulation compilation or execution failed.
    SimError,
    /// Input, memory, output, or work budget exceeded.
    BudgetExceeded,
    /// Caller-provided output buffer is too small.
    BufferTooSmall,
    /// Requested operation or core variant is unsupported by this ABI version.
    Unsupported,
    /// Unexpected internal panic caught at the FFI boundary.
    InternalPanic,
}

impl ErrorStatus {
    /// Maps an [`ErrorPhase`] to its canonical [`ErrorStatus`].
    pub const fn from_phase(phase: ErrorPhase) -> Self {
        match phase {
            ErrorPhase::InvalidInput => Self::InvalidArgument,
            ErrorPhase::Parse => Self::ParseError,
            ErrorPhase::Semantic => Self::SemanticError,
            ErrorPhase::Lower => Self::LowerError,
            ErrorPhase::Verify => Self::VerifyError,
            ErrorPhase::Stats | ErrorPhase::Inline => Self::IrError,
            ErrorPhase::Lift | ErrorPhase::Emit => Self::EmitError,
            ErrorPhase::Compile | ErrorPhase::Simulate => Self::SimError,
            ErrorPhase::Budget => Self::BudgetExceeded,
        }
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

/// Input size and diagnostic limits for frontend operations.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct InputLimits {
    /// Maximum root source size in UTF-8 bytes.
    pub max_bytes: usize,
    /// Maximum combined virtual include size in UTF-8 bytes.
    pub max_total_include_bytes: usize,
    /// Maximum number of virtual include files.
    pub max_includes: usize,
    /// Maximum number of diagnostics returned per call.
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

/// Unified structured error returned across the C ABI boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QasmError {
    /// Status code classification.
    pub status: ErrorStatus,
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
    pub fn simple(status: ErrorStatus, phase: ErrorPhase, message: impl Into<String>) -> Self {
        let message = message.into();
        let rendered = format!("error: {message}");
        Self {
            status,
            phase,
            message,
            diagnostics: Vec::new(),
            diagnostics_truncated: false,
            rendered,
        }
    }

    /// Constructs an [`ErrorStatus::InvalidArgument`] error.
    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::simple(
            ErrorStatus::InvalidArgument,
            ErrorPhase::InvalidInput,
            message,
        )
    }

    /// Constructs an [`ErrorStatus::BudgetExceeded`] error.
    pub fn budget(message: impl Into<String>) -> Self {
        Self::simple(ErrorStatus::BudgetExceeded, ErrorPhase::Budget, message)
    }

    /// Constructs an [`ErrorStatus::BufferTooSmall`] error.
    pub fn buffer_too_small(message: impl Into<String>) -> Self {
        Self::simple(
            ErrorStatus::BufferTooSmall,
            ErrorPhase::InvalidInput,
            message,
        )
    }

    /// Constructs an [`ErrorStatus::Unsupported`] error.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::simple(ErrorStatus::Unsupported, ErrorPhase::InvalidInput, message)
    }

    /// Constructs an [`ErrorStatus::InternalPanic`] error.
    pub fn internal_panic(message: impl Into<String>) -> Self {
        Self::simple(
            ErrorStatus::InternalPanic,
            ErrorPhase::InvalidInput,
            message,
        )
    }

    /// Builds a structured error from core compiler diagnostics.
    pub fn from_diagnostics(
        phase: ErrorPhase,
        raw: &[Diagnostic],
        snapshot: Option<&SourceSnapshot>,
        max_diagnostics: usize,
        already_truncated: bool,
    ) -> Self {
        let (diagnostics, diagnostics_truncated) =
            convert_diagnostics(raw, snapshot, max_diagnostics, already_truncated);
        let kept = raw.len().min(max_diagnostics);
        let rendered = render_raw_diagnostics(&raw[..kept], snapshot, false);
        let message = diagnostics
            .first()
            .map(|d| d.message.clone())
            .unwrap_or_else(|| format!("{} failed", phase.as_str()));
        Self {
            status: ErrorStatus::from_phase(phase),
            phase,
            message,
            diagnostics,
            diagnostics_truncated,
            rendered,
        }
    }
}

impl fmt::Display for QasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for QasmError {}

/// Converts a `u64` configuration value to `usize`, returning `InvalidArgument` on overflow.
pub fn checked_u64_to_usize(value: u64, name: &str) -> Result<usize, QasmError> {
    usize::try_from(value)
        .map_err(|_| QasmError::invalid_argument(format!("{name} exceeds platform usize range")))
}

/// Converts a `usize` index to `u32`, returning `BudgetExceeded` on overflow.
pub fn checked_usize_to_u32(value: usize, name: &str) -> Result<u32, QasmError> {
    u32::try_from(value).map_err(|_| QasmError::budget(format!("{name} exceeds u32 range")))
}
