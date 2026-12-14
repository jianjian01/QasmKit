//! Top-level cross-language workflow helpers spanning OpenQASM 2, OpenQASM 3, and IR.

use crate::{common, ir, qasm2, qasm3};

/// Error returned by top-level cross-language workflow helpers such as [`to_ir`],
/// [`qasm2_to_qasm3`], [`qasm3_to_qasm2`], and [`normalize`].
#[derive(Debug)]
#[non_exhaustive]
pub enum WorkflowError {
    /// OpenQASM 2 front-end analysis or IR lowering failed.
    Qasm2Compile(qasm2::CompileError),
    /// OpenQASM 2 source emission failed.
    Qasm2Emit(qasm2::EmitError),
    /// Lifting IR to OpenQASM 2 source failed.
    Qasm2EmitIr(qasm2::EmitIrError),
    /// OpenQASM 3 front-end analysis or IR lowering failed.
    Qasm3Compile(qasm3::CompileError),
    /// OpenQASM 3 source emission failed.
    Qasm3Emit(qasm3::EmitError),
    /// OpenQASM 3 lowering or lifting returned a diagnostic.
    Qasm3Diagnostic(common::Diagnostic),
    /// Syntax errors prevented normalizing source text.
    SyntaxErrors(Vec<common::Diagnostic>),
}

impl WorkflowError {
    /// Returns diagnostics associated with this error, if any.
    pub fn diagnostics(&self) -> Vec<common::Diagnostic> {
        match self {
            Self::Qasm2Compile(err) => err.diagnostics(),
            Self::Qasm3Compile(err) => err.diagnostics(),
            Self::Qasm3Diagnostic(diag) => vec![diag.clone()],
            Self::SyntaxErrors(diags) => diags.clone(),
            Self::Qasm2Emit(_) | Self::Qasm2EmitIr(_) | Self::Qasm3Emit(_) => Vec::new(),
        }
    }
}

impl std::fmt::Display for WorkflowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Qasm2Compile(err) => err.fmt(f),
            Self::Qasm2Emit(err) => err.fmt(f),
            Self::Qasm2EmitIr(err) => err.fmt(f),
            Self::Qasm3Compile(err) => err.fmt(f),
            Self::Qasm3Emit(err) => err.fmt(f),
            Self::Qasm3Diagnostic(diag) => f.write_str(&diag.message),
            Self::SyntaxErrors(diags) => {
                write!(
                    f,
                    "OpenQASM syntax check failed ({} diagnostics)",
                    diags.len()
                )
            }
        }
    }
}

impl std::error::Error for WorkflowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Qasm2Compile(err) => Some(err),
            Self::Qasm2Emit(err) => Some(err),
            Self::Qasm2EmitIr(err) => Some(err),
            Self::Qasm3Compile(err) => Some(err),
            Self::Qasm3Emit(err) => Some(err),
            Self::Qasm3Diagnostic(_) | Self::SyntaxErrors(_) => None,
        }
    }
}

/// Inspects the leading `OPENQASM` version header of `source`, skipping any
/// UTF-8 BOM, whitespace, and `//` or `/* ... */` comments.
///
/// Returns `None` if no valid `OPENQASM <major>[.<minor>]` header is present.
pub fn detect_version(source: &str) -> Option<common::Version> {
    let bytes = source.as_bytes();
    let mut i = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    i = skip_ws_and_comments(bytes, i)?;
    let kw = b"OPENQASM";
    if !bytes.get(i..)?.starts_with(kw) {
        return None;
    }
    i += kw.len();
    if bytes
        .get(i)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return None;
    }
    i = skip_ws_and_comments(bytes, i)?;
    let major_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == major_start {
        return None;
    }
    let major: u32 = std::str::from_utf8(&bytes[major_start..i])
        .ok()?
        .parse()
        .ok()?;
    let minor = if bytes.get(i) == Some(&b'.') {
        i += 1;
        let minor_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == minor_start {
            return None;
        }
        std::str::from_utf8(&bytes[minor_start..i])
            .ok()?
            .parse()
            .ok()?
    } else {
        0
    };
    Some(common::Version::new(major, minor))
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> Option<usize> {
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        return Some(i);
    }
}

/// Automatically detects the OpenQASM version of `source` and lowers it to [`ir::VerifiedIr`].
///
/// Inputs starting with an `OPENQASM 3` header are routed to [`qasm3`] with
/// [`qasm3::LowerOptions::assume_zeroed`] so standard zero-initialized circuits
/// lower without boilerplate; all other inputs are routed to [`qasm2`].
/// For strict explicit-reset checking in OpenQASM 3, call [`qasm3::compile_to_ir`].
///
/// # Errors
///
/// Returns [`WorkflowError::Qasm2Compile`] or [`WorkflowError::Qasm3Compile`] if
/// front-end analysis or IR lowering fails.
pub fn to_ir(source: &str) -> Result<ir::VerifiedIr, WorkflowError> {
    if detect_version(source).is_some_and(|v| v.major == 3) {
        qasm3::compile_to_ir_with(
            "<input>",
            source,
            &common::NoopIncludeResolver,
            &qasm3::AnalyzeOptions::default(),
            &qasm3::LowerOptions::assume_zeroed(),
        )
        .map_err(WorkflowError::Qasm3Compile)
    } else {
        let mut to_ir_opts = qasm2::ToIrOptions::default();
        to_ir_opts.recognize_stdlib = qasm2::StdlibRecognition::VerifiedQelib1;
        qasm2::compile_to_ir_with(
            "<input>",
            source,
            &common::NoopIncludeResolver,
            &qasm2::AnalyzeOptions::default(),
            &to_ir_opts,
        )
        .map_err(WorkflowError::Qasm2Compile)
    }
}

/// Converts OpenQASM 2.0 source text to canonical OpenQASM 3.0 via [`ir::VerifiedIr`].
///
/// # Errors
///
/// Returns [`WorkflowError::Qasm2Compile`] if OpenQASM 2 analysis/lowering fails,
/// or [`WorkflowError::Qasm3Diagnostic`] if lifting to OpenQASM 3 fails.
pub fn qasm2_to_qasm3(source: &str) -> Result<String, WorkflowError> {
    let mut to_ir_opts = qasm2::ToIrOptions::default();
    to_ir_opts.recognize_stdlib = qasm2::StdlibRecognition::VerifiedQelib1;
    let circuit = qasm2::compile_to_ir_with(
        "<input>",
        source,
        &common::NoopIncludeResolver,
        &qasm2::AnalyzeOptions::default(),
        &to_ir_opts,
    )
    .map_err(WorkflowError::Qasm2Compile)?;
    qasm3::from_ir_with_options(&circuit, &qasm3::LiftOptions::reset_to_zero())
        .map_err(WorkflowError::Qasm3Diagnostic)
}

/// Converts OpenQASM 3.x circuit-subset source text to canonical OpenQASM 2.0 via [`ir::VerifiedIr`].
///
/// # Errors
///
/// Returns [`WorkflowError::Qasm3Compile`] if OpenQASM 3 analysis/lowering fails,
/// or [`WorkflowError::Qasm2EmitIr`] if lifting or emitting OpenQASM 2 fails.
pub fn qasm3_to_qasm2(source: &str) -> Result<String, WorkflowError> {
    let circuit = qasm3::compile_to_ir_with(
        "<input>",
        source,
        &common::NoopIncludeResolver,
        &qasm3::AnalyzeOptions::default(),
        &qasm3::LowerOptions::assume_zeroed(),
    )
    .map_err(WorkflowError::Qasm3Compile)?;
    qasm2::emit_ir(&circuit).map_err(WorkflowError::Qasm2EmitIr)
}

/// Parses and normalizes OpenQASM 2 or 3 source text while preserving `include` directives.
///
/// # Errors
///
/// Returns [`WorkflowError::SyntaxErrors`] if parsing reports errors, or
/// [`WorkflowError::Qasm2Emit`] / [`WorkflowError::Qasm3Emit`] if emission fails.
pub fn normalize(source: &str) -> Result<String, WorkflowError> {
    if detect_version(source).is_some_and(|v| v.major == 3) {
        let parsed = qasm3::parse(source);
        if parsed.has_errors() {
            return Err(WorkflowError::SyntaxErrors(parsed.diagnostics));
        }
        qasm3::emit(&parsed.program).map_err(WorkflowError::Qasm3Emit)
    } else {
        let parsed = qasm2::parse(source);
        if parsed.has_errors() {
            return Err(WorkflowError::SyntaxErrors(parsed.diagnostics));
        }
        qasm2::emit(&parsed.program).map_err(WorkflowError::Qasm2Emit)
    }
}
