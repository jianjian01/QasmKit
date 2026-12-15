//! Frontend version detection, analysis, include resolution, and source conversion.

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::sync::Arc;

use qasmkit_common::{
    Diagnostic, IncludeError, IncludeResolver, MemoryIncludeResolver, ResolvedInclude, Version,
};
use qasmkit_qasm2 as q2;
use qasmkit_qasm3 as q3;

use super::diagnostic::{classify_error_phase, convert_diagnostics, render_raw_diagnostics};
use super::ir::{Circuit, LiftInputKind, ToQasm2Options, ToQasm3Options};
use super::{
    DiagnosticData, ErrorPhase, InputLimits, MAX_PATH_BYTES, QasmError, SourceSnapshot,
    VersionKind, checked_u64_to_usize,
};

const MAX_Q2_TOKENS: usize = 500_000;

/// Strictness preset for frontend analysis.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnalyzeMode {
    /// Strict specification checking (default).
    #[default]
    Strict,
    /// Relaxed OpenQASM 2 compatibility preset.
    Relaxed,
}

/// Synchronous host callback for dynamic `include` resolution.
///
/// The third argument is the remaining total include byte budget.
pub type DynamicIncludeFn<'a> =
    &'a dyn Fn(&str, Option<&str>, usize) -> Result<String, IncludeError>;

/// Options for [`analyze`].
#[derive(Clone, Debug, Default)]
pub struct AnalyzeOptions {
    /// Explicit OpenQASM version, or `None` to auto-detect from the header.
    pub version: Option<VersionKind>,
    /// Display filename shown in diagnostics (default `"main.qasm"`).
    pub filename: Option<String>,
    /// Canonical virtual root identifier used for include resolution and cycle detection.
    pub source_id: Option<String>,
    /// Strictness mode (default [`AnalyzeMode::Strict`]).
    pub mode: AnalyzeMode,
    /// Static virtual include table `(relative_path, content)` checked before any callback.
    pub includes: Vec<(String, String)>,
    /// Input size and diagnostic limits.
    pub limits: InputLimits,
}

/// Options for [`Program::to_ir`].
#[derive(Clone, Debug, Default)]
pub struct LowerOptions {
    /// Maximum operations allowed during lowering.
    pub max_ops: Option<u64>,
    /// Maximum work budget during lowering.
    pub max_work: Option<u64>,
    /// Assume qubits start in `|0>` instead of requiring explicit initialization (OpenQASM 3).
    pub allow_uninitialized: Option<bool>,
}

/// Options for [`Program::emit`] and [`normalize`].
#[derive(Clone, Debug, Default)]
pub struct EmitOptionsData {
    /// Inline non-standard included files when emitting verified OpenQASM 3 (default `false`).
    pub inline_includes: Option<bool>,
    /// Preserve `include "stdgates.inc";` when emitting OpenQASM 3 (default `true`).
    pub preserve_stdlib_include: Option<bool>,
    /// Maximum UTF-8 output bytes.
    pub max_bytes: Option<u64>,
}

/// Options for [`qasm2_to_qasm3`] and [`qasm3_to_qasm2`].
#[derive(Clone, Debug, Default)]
pub struct ConvertOptions {
    /// Frontend analysis options for the input source.
    pub analyze: AnalyzeOptions,
    /// Lowering options (`Program::to_ir`).
    pub lower: LowerOptions,
    /// Target OpenQASM 2 lifting/emission options (used by `qasm3_to_qasm2`).
    pub to_qasm2: ToQasm2Options,
    /// Target OpenQASM 3 lifting/emission options (used by `qasm2_to_qasm3`).
    pub to_qasm3: ToQasm3Options,
}

/// Detects the leading `OPENQASM <major>[.<minor>]` version header, skipping
/// UTF-8 BOM, whitespace, and `//` or `/* ... */` comments.
pub fn detect_version(source: &str) -> Option<VersionKind> {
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
    match (major, minor) {
        (2, 0) => Some(VersionKind::Qasm20),
        (3, 0) => Some(VersionKind::Qasm30),
        (3, 1) => Some(VersionKind::Qasm31),
        _ => None,
    }
}

fn resolve_version(source: &str, requested: Option<VersionKind>) -> Result<VersionKind, QasmError> {
    let detected = detect_version(source);
    match (requested, detected) {
        (Some(req), Some(det)) if req != det => Err(QasmError::invalid_argument(format!(
            "OpenQASM header `{}` conflicts with requested version `{}`",
            det.as_str(),
            req.as_str()
        ))),
        (Some(req), _) => Ok(req),
        (None, Some(det)) => Ok(det),
        (None, None) => Err(QasmError::invalid_argument(
            "could not detect OpenQASM version header; specify `options.version` explicitly",
        )),
    }
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> Option<usize> {
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i..i + 2) == Some(b"//") {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if bytes.get(i..i + 2) == Some(b"/*") {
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

fn validate_paths(source_id: &str, includes: &[(String, String)]) -> Result<(), QasmError> {
    let mut keys = MemoryIncludeResolver::new();
    for path in std::iter::once(source_id).chain(includes.iter().map(|(key, _)| key.as_str())) {
        if path.is_empty()
            || path.len() > MAX_PATH_BYTES
            || path.starts_with('/')
            || path.contains(['\0', '\\', ':'])
            || matches!(path.rsplit('/').next(), Some("" | "." | ".."))
        {
            return Err(QasmError::invalid_argument(format!(
                "expected a relative virtual file path of at most {MAX_PATH_BYTES} bytes: `{path}`"
            )));
        }
        if keys.contains(path) {
            return Err(QasmError::invalid_argument(format!(
                "duplicate virtual path after normalization: `{path}`"
            )));
        }
        keys.insert(path, "");
    }
    if keys.iter().any(|(key, _)| key.starts_with("../")) {
        return Err(QasmError::invalid_argument(
            "virtual file path escapes the root",
        ));
    }
    Ok(())
}

struct HybridIncludeResolver<'a> {
    static_files: MemoryIncludeResolver,
    callback: Option<DynamicIncludeFn<'a>>,
    remaining_includes: Cell<usize>,
    remaining_bytes: Cell<usize>,
}

impl IncludeResolver for HybridIncludeResolver<'_> {
    fn resolve(
        &self,
        path: &str,
        requester: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        if path.len() > MAX_PATH_BYTES {
            return Err(IncludeError::InvalidPath {
                path: String::new(),
                detail: format!("include path exceeds {MAX_PATH_BYTES} bytes"),
            });
        }
        // Static table takes strict precedence.
        match self.static_files.resolve(path, requester) {
            Ok(file) => {
                if let Some(left) = self.remaining_bytes.get().checked_sub(file.content.len()) {
                    self.remaining_bytes.set(left);
                    return Ok(file);
                }
                self.remaining_bytes.set(0);
                return Err(IncludeError::Other {
                    path: path.into(),
                    detail: "include read byte budget exceeded".into(),
                });
            }
            Err(IncludeError::NotFound { .. }) => {}
            Err(other) => return Err(other),
        }

        let Some(callback) = self.callback else {
            return Err(IncludeError::NotFound {
                path: path.to_string(),
            });
        };

        let rem_inc = self.remaining_includes.get();
        if rem_inc == 0 {
            return Err(IncludeError::Other {
                path: path.into(),
                detail: "include count budget exceeded".into(),
            });
        }
        self.remaining_includes.set(rem_inc - 1);

        let remaining_bytes = self.remaining_bytes.get();
        let content = callback(path, requester, remaining_bytes)?;
        let Some(left) = remaining_bytes.checked_sub(content.len()) else {
            self.remaining_bytes.set(0);
            return Err(IncludeError::Other {
                path: path.into(),
                detail: "include read byte budget exceeded".into(),
            });
        };
        self.remaining_bytes.set(left);
        Ok(ResolvedInclude::new(path, path, content))
    }
}

enum AnalysisOutput {
    V2(Box<q2::FullAnalyzeOutput>),
    V3(Box<q3::FullAnalyzeOutput>),
}

impl AnalysisOutput {
    fn version(&self, fallback: VersionKind) -> VersionKind {
        match self {
            Self::V2(_) => VersionKind::Qasm20,
            Self::V3(out) => out
                .expansion()
                .files
                .first()
                .and_then(
                    |f| match (f.program.version.major, f.program.version.minor) {
                        (3, None | Some(0)) => Some(VersionKind::Qasm30),
                        (3, Some(1)) => Some(VersionKind::Qasm31),
                        _ => None,
                    },
                )
                .unwrap_or(fallback),
        }
    }

    fn sources(&self) -> qasmkit_common::SourceMap {
        match self {
            Self::V2(out) => out.sources().clone(),
            Self::V3(out) => out.expansion().sources.clone(),
        }
    }

    fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::V2(out) => out.diagnostics(),
            Self::V3(out) => &out.diagnostics,
        }
    }

    fn ok(&self) -> bool {
        match self {
            Self::V2(out) => out.verified().is_some(),
            Self::V3(out) => out.verified().is_some(),
        }
    }

    fn truncated(&self) -> bool {
        match self {
            Self::V2(_) => false,
            Self::V3(out) => out.truncated,
        }
    }
}

struct ProgramInner {
    version: VersionKind,
    output: AnalysisOutput,
    snapshot: SourceSnapshot,
    max_diagnostics: usize,
}

/// Verified OpenQASM program handle retaining its source snapshot.
///
/// Immutable, cheaply cloneable (`Arc`), and `Send + Sync`.
#[derive(Clone)]
pub struct Program {
    inner: Arc<ProgramInner>,
}

impl Program {
    /// Returns the effective OpenQASM version.
    pub fn version(&self) -> VersionKind {
        self.inner.version
    }

    /// Lowers this verified program into a verified [`Circuit`].
    pub fn to_ir(&self, options: &LowerOptions) -> Result<Circuit, QasmError> {
        match &self.inner.output {
            AnalysisOutput::V2(out) => {
                let Some(verified) = out.verified() else {
                    return Err(QasmError::from_diagnostics(
                        ErrorPhase::Lower,
                        out.diagnostics(),
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    ));
                };
                let mut opts = q2::ToIrOptions::default();
                opts.recognize_stdlib = q2::StdlibRecognition::VerifiedQelib1;
                if let Some(max_ops) = options.max_ops {
                    let v = checked_u64_to_usize(max_ops, "lower.max_ops")?;
                    opts.max_expanded_ops = v;
                    opts.verify.max_ops = v;
                }
                if let Some(max_work) = options.max_work {
                    let v = checked_u64_to_usize(max_work, "lower.max_work")?;
                    opts.max_work = v;
                    opts.verify.max_work = v;
                }
                if options.allow_uninitialized == Some(false) {
                    return Err(QasmError::invalid_argument(
                        "lower.allow_uninitialized=false is only supported for OpenQASM 3 (OpenQASM 2 qubits implicitly start in |0>)",
                    ));
                }
                let ir = verified.to_ir(&opts).map_err(|err| {
                    let mut diags = err.to_diagnostics();
                    if diags.is_empty() {
                        diags.push(Diagnostic::error(err.to_string()));
                    }
                    let phase = match &err {
                        q2::ToIrError::ResourceLimit { .. }
                        | q2::ToIrError::AllocationFailed { .. } => ErrorPhase::Budget,
                        _ => classify_error_phase(ErrorPhase::Lower, &diags),
                    };
                    QasmError::from_diagnostics(
                        phase,
                        &diags,
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    )
                })?;
                Ok(Circuit::from_verified(
                    ir,
                    Some(self.inner.snapshot.clone()),
                ))
            }
            AnalysisOutput::V3(out) => {
                let Some(verified) = out.verified() else {
                    return Err(QasmError::from_diagnostics(
                        ErrorPhase::Lower,
                        &out.diagnostics,
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        out.truncated,
                    ));
                };
                let mut opts = q3::LowerOptions::default();
                if let Some(max_ops) = options.max_ops {
                    opts.max_ops = checked_u64_to_usize(max_ops, "lower.max_ops")?;
                }
                if let Some(max_work) = options.max_work {
                    opts.max_work = checked_u64_to_usize(max_work, "lower.max_work")?;
                }
                if let Some(allow_uninit) = options.allow_uninitialized {
                    opts.assume_zeroed_qubits = allow_uninit;
                }
                let ir = q3::to_ir_with_options(verified, &opts).map_err(|diag| {
                    let phase =
                        classify_error_phase(ErrorPhase::Lower, std::slice::from_ref(&diag));
                    QasmError::from_diagnostics(
                        phase,
                        &[diag],
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    )
                })?;
                Ok(Circuit::from_verified(
                    ir,
                    Some(self.inner.snapshot.clone()),
                ))
            }
        }
    }

    /// Emits this verified program as canonical OpenQASM source text.
    pub fn emit(&self, options: &EmitOptionsData) -> Result<String, QasmError> {
        match &self.inner.output {
            AnalysisOutput::V2(out) => {
                let Some(verified) = out.verified() else {
                    return Err(QasmError::from_diagnostics(
                        ErrorPhase::Emit,
                        out.diagnostics(),
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    ));
                };
                let mut opts = q2::EmitOptions::default();
                if let Some(max_bytes) = options.max_bytes {
                    opts.max_output_bytes =
                        Some(checked_u64_to_usize(max_bytes, "emit.max_bytes")?);
                }
                q2::emit_resolved(verified, &opts).map_err(|err| {
                    let phase = match err {
                        q2::EmitError::OutputTooLarge { .. } => ErrorPhase::Budget,
                        _ => ErrorPhase::Emit,
                    };
                    QasmError::from_diagnostics(
                        phase,
                        &[Diagnostic::error(err.to_string())],
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    )
                })
            }
            AnalysisOutput::V3(out) => {
                let Some(verified) = out.verified() else {
                    return Err(QasmError::from_diagnostics(
                        ErrorPhase::Emit,
                        &out.diagnostics,
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        out.truncated,
                    ));
                };
                let mut opts = q3::EmitOptions::default();
                if let Some(v) = options.inline_includes {
                    opts.inline_includes = v;
                }
                if let Some(v) = options.preserve_stdlib_include {
                    opts.preserve_stdlib_include = v;
                }
                if let Some(max_bytes) = options.max_bytes {
                    opts.max_bytes = checked_u64_to_usize(max_bytes, "emit.max_bytes")?;
                }
                q3::emit_resolved(verified, &opts).map_err(|err| {
                    let phase = if err.is_budget_error() {
                        ErrorPhase::Budget
                    } else {
                        ErrorPhase::Emit
                    };
                    QasmError::from_diagnostics(
                        phase,
                        &[Diagnostic::error(err.to_string())],
                        Some(&self.inner.snapshot),
                        self.inner.max_diagnostics,
                        false,
                    )
                })
            }
        }
    }
}

/// Immutable result of [`analyze`], holding structured diagnostics, source
/// snapshot for on-demand rendering, and a shared optional verified [`Program`].
///
/// Safe to share concurrently across threads (`Send + Sync`).
pub struct AnalysisResult {
    ok: bool,
    version: Option<VersionKind>,
    diagnostics: Vec<DiagnosticData>,
    diagnostics_truncated: bool,
    raw_diagnostics: Vec<Diagnostic>,
    snapshot: SourceSnapshot,
    max_diagnostics: usize,
    program: Option<Program>,
}

impl AnalysisResult {
    /// Returns `true` if analysis succeeded with a verified program.
    pub fn ok(&self) -> bool {
        self.ok
    }

    /// Returns the resolved OpenQASM version, if known.
    pub fn version(&self) -> Option<VersionKind> {
        self.version
    }

    /// Returns the structured diagnostics (bounded by `limits.max_diagnostics`).
    pub fn diagnostics(&self) -> &[DiagnosticData] {
        &self.diagnostics
    }

    /// Returns whether additional diagnostics were omitted.
    pub fn diagnostics_truncated(&self) -> bool {
        self.diagnostics_truncated
    }

    /// Renders diagnostics into plain (`rich = false`) or rich contextual text (`rich = true`).
    pub fn render_diagnostics(&self, rich: bool) -> String {
        render_raw_diagnostics(&self.raw_diagnostics, Some(&self.snapshot), rich)
    }

    /// Clones a shared handle to the verified [`Program`], or returns a structured
    /// parse/semantic/budget error if analysis did not produce a verified program.
    pub fn program(&self) -> Result<Program, QasmError> {
        if let Some(program) = &self.program {
            return Ok(program.clone());
        }
        let phase = classify_error_phase(ErrorPhase::Semantic, &self.raw_diagnostics);
        Err(QasmError::from_diagnostics(
            phase,
            &self.raw_diagnostics,
            Some(&self.snapshot),
            self.max_diagnostics,
            self.diagnostics_truncated,
        ))
    }
}

/// Analyzes OpenQASM 2.0 / 3.0 / 3.1 source text with explicit input limits,
/// static virtual includes, and an optional synchronous dynamic include callback.
pub fn analyze(
    source: &str,
    options: &AnalyzeOptions,
    callback: Option<DynamicIncludeFn<'_>>,
) -> Result<AnalysisResult, QasmError> {
    let limits = options.limits;
    if source.len() > limits.max_bytes {
        return Err(QasmError::budget(format!(
            "source size {} bytes exceeds max_bytes limit of {} bytes",
            source.len(),
            limits.max_bytes
        )));
    }
    if options.includes.len() > limits.max_includes {
        return Err(QasmError::budget(format!(
            "include count {} exceeds max_includes limit of {}",
            options.includes.len(),
            limits.max_includes
        )));
    }
    let mut total_include_bytes: usize = 0;
    for (_, content) in &options.includes {
        total_include_bytes = total_include_bytes
            .checked_add(content.len())
            .ok_or_else(|| QasmError::budget("total include size overflow"))?;
        if total_include_bytes > limits.max_total_include_bytes {
            return Err(QasmError::budget(format!(
                "total include size {total_include_bytes} bytes exceeds max_total_include_bytes limit of {} bytes",
                limits.max_total_include_bytes
            )));
        }
    }

    let filename = options
        .filename
        .clone()
        .unwrap_or_else(|| "main.qasm".to_string());
    let source_id = options
        .source_id
        .clone()
        .unwrap_or_else(|| filename.clone());
    validate_paths(&source_id, &options.includes)?;

    let version = resolve_version(source, options.version)?;

    let mut static_files = MemoryIncludeResolver::new();
    static_files.insert(&source_id, source);
    for (path, content) in &options.includes {
        static_files.insert(path, content.as_str());
    }
    let remaining_includes = limits.max_includes.saturating_sub(options.includes.len());
    let resolver = HybridIncludeResolver {
        static_files,
        callback,
        remaining_includes: Cell::new(remaining_includes),
        remaining_bytes: Cell::new(limits.max_total_include_bytes),
    };
    let root = resolver
        .static_files
        .get(&source_id)
        .ok_or_else(|| QasmError::invalid_argument("missing virtual root file"))?;

    let output = match version {
        VersionKind::Qasm20 => {
            let mut opts = match options.mode {
                AnalyzeMode::Strict => q2::AnalyzeOptions::strict(),
                AnalyzeMode::Relaxed => q2::AnalyzeOptions::relaxed(),
            };
            opts.parse.allow_missing_version = true;
            opts.parse.max_tokens = MAX_Q2_TOKENS;
            let limit = NonZeroUsize::MIN.saturating_add(limits.max_diagnostics);
            opts.expand.max_diagnostics = limit.get();
            AnalysisOutput::V2(Box::new(q2::analyze_with_root_id_limited(
                &root.id, &filename, source, &resolver, &opts, limit,
            )))
        }
        VersionKind::Qasm30 | VersionKind::Qasm31 => {
            let mut opts = q3::AnalyzeOptions::default();
            opts.parse.default_version = Version::new(3, u32::from(version == VersionKind::Qasm31));
            opts.parse.max_bytes = limits.max_bytes;
            opts.parse.max_diagnostics = limits.max_diagnostics.saturating_add(1);
            AnalysisOutput::V3(Box::new(q3::analyze_with_id(
                &root.id, &filename, source, &resolver, &opts,
            )))
        }
    };

    let snapshot = SourceSnapshot::new(output.sources(), source_id);
    let raw_all = output.diagnostics();
    let (diagnostics, diagnostics_truncated) = convert_diagnostics(
        raw_all,
        Some(&snapshot),
        limits.max_diagnostics,
        output.truncated(),
    );
    let kept = raw_all.len().min(limits.max_diagnostics);
    let raw_diagnostics = raw_all[..kept].to_vec();
    let ok = output.ok();
    let effective_version = output.version(version);
    let program = if ok {
        Some(Program {
            inner: Arc::new(ProgramInner {
                version: effective_version,
                output,
                snapshot: snapshot.clone(),
                max_diagnostics: limits.max_diagnostics,
            }),
        })
    } else {
        None
    };

    Ok(AnalysisResult {
        ok,
        version: Some(effective_version),
        diagnostics,
        diagnostics_truncated,
        raw_diagnostics,
        snapshot,
        max_diagnostics: limits.max_diagnostics,
        program,
    })
}

/// Syntax-checks and canonically formats OpenQASM 2.0 / 3.0 / 3.1 source text
/// without resolving `include` directives.
pub fn normalize(
    source: &str,
    options: &AnalyzeOptions,
    emit_options: &EmitOptionsData,
) -> Result<String, QasmError> {
    let limits = options.limits;
    if source.len() > limits.max_bytes {
        return Err(QasmError::budget(format!(
            "source size {} bytes exceeds max_bytes limit of {} bytes",
            source.len(),
            limits.max_bytes
        )));
    }
    let filename = options
        .filename
        .clone()
        .unwrap_or_else(|| "main.qasm".to_string());
    let source_id = options
        .source_id
        .clone()
        .unwrap_or_else(|| filename.clone());
    validate_paths(&source_id, &[])?;

    if emit_options.inline_includes == Some(true)
        || emit_options.preserve_stdlib_include == Some(false)
    {
        return Err(QasmError::invalid_argument(
            "normalize() is syntax-only and does not expand includes; use Program::emit() for inline_includes / preserve_stdlib_include",
        ));
    }

    let version = resolve_version(source, options.version)?;

    let mut sources = qasmkit_common::SourceMap::new();
    let root_id = sources
        .add_file(&filename, source)
        .map_err(|err| QasmError::budget(err.to_string()))?;
    let snapshot = SourceSnapshot::new(sources, source_id);

    match version {
        VersionKind::Qasm20 => {
            let mut parse_opts = match options.mode {
                AnalyzeMode::Strict => q2::ParseOptions::strict(),
                AnalyzeMode::Relaxed => q2::ParseOptions::relaxed(),
            };
            parse_opts.allow_missing_version = true;
            parse_opts.max_tokens = MAX_Q2_TOKENS;
            let parsed = q2::parse_in_source(root_id, source, &parse_opts);
            if parsed.has_errors() {
                let phase = classify_error_phase(ErrorPhase::Parse, &parsed.diagnostics);
                return Err(QasmError::from_diagnostics(
                    phase,
                    &parsed.diagnostics,
                    Some(&snapshot),
                    limits.max_diagnostics,
                    false,
                ));
            }
            let mut q2_emit = q2::EmitOptions::default();
            if let Some(max_bytes) = emit_options.max_bytes {
                q2_emit.max_output_bytes = Some(checked_u64_to_usize(max_bytes, "emit.max_bytes")?);
            }
            q2::emit_program(&parsed.program, &q2_emit).map_err(|err| {
                let phase = match err {
                    q2::EmitError::OutputTooLarge { .. } => ErrorPhase::Budget,
                    _ => ErrorPhase::Emit,
                };
                QasmError::from_diagnostics(
                    phase,
                    &[Diagnostic::error(err.to_string())],
                    Some(&snapshot),
                    limits.max_diagnostics,
                    false,
                )
            })
        }
        VersionKind::Qasm30 | VersionKind::Qasm31 => {
            let parse_opts = q3::ParseOptions {
                default_version: Version::new(3, u32::from(version == VersionKind::Qasm31)),
                max_bytes: limits.max_bytes,
                max_diagnostics: limits.max_diagnostics.saturating_add(1),
                ..Default::default()
            };
            let parsed = q3::parse_in_source(source, root_id, &parse_opts);
            if parsed.failed || parsed.diagnostics.iter().any(|d| d.is_error()) {
                let phase = classify_error_phase(ErrorPhase::Parse, &parsed.diagnostics);
                return Err(QasmError::from_diagnostics(
                    phase,
                    &parsed.diagnostics,
                    Some(&snapshot),
                    limits.max_diagnostics,
                    false,
                ));
            }
            let mut q3_emit = q3::EmitOptions::default();
            if let Some(max_bytes) = emit_options.max_bytes {
                q3_emit.max_bytes = checked_u64_to_usize(max_bytes, "emit.max_bytes")?;
            }
            q3::emit_program_with_options(&parsed.program, &q3_emit).map_err(|err| {
                let phase = if err.is_budget_error() {
                    ErrorPhase::Budget
                } else {
                    ErrorPhase::Emit
                };
                QasmError::from_diagnostics(
                    phase,
                    &[Diagnostic::error(err.to_string())],
                    Some(&snapshot),
                    limits.max_diagnostics,
                    false,
                )
            })
        }
    }
}

/// Converts OpenQASM 2.0 source text into OpenQASM 3.0 / 3.1 via verified IR.
pub fn qasm2_to_qasm3(
    source: &str,
    options: &ConvertOptions,
    callback: Option<DynamicIncludeFn<'_>>,
) -> Result<String, QasmError> {
    let mut analyze_opts = options.analyze.clone();
    analyze_opts.version = Some(VersionKind::Qasm20);
    let res = analyze(source, &analyze_opts, callback)?;
    let program = res.program()?;
    let circuit = program.to_ir(&options.lower)?;
    let mut lift_opts = options.to_qasm3.clone();
    if lift_opts.input.is_none() {
        lift_opts.input = Some(LiftInputKind::ResetToZero);
    }
    circuit.to_qasm3(&lift_opts)
}

/// Converts OpenQASM 3.0 / 3.1 source text into OpenQASM 2.0 via verified IR.
pub fn qasm3_to_qasm2(
    source: &str,
    options: &ConvertOptions,
    callback: Option<DynamicIncludeFn<'_>>,
) -> Result<String, QasmError> {
    let mut analyze_opts = options.analyze.clone();
    match analyze_opts.version {
        Some(VersionKind::Qasm20) => {
            return Err(QasmError::invalid_argument(
                "qasm3_to_qasm2 requires OpenQASM 3.0 or 3.1 input",
            ));
        }
        Some(VersionKind::Qasm30 | VersionKind::Qasm31) => {}
        None => {
            let detected = detect_version(source);
            match detected {
                Some(VersionKind::Qasm30 | VersionKind::Qasm31) => {
                    analyze_opts.version = detected;
                }
                Some(VersionKind::Qasm20) => {
                    return Err(QasmError::invalid_argument(
                        "qasm3_to_qasm2 requires OpenQASM 3.0 or 3.1 input, got OpenQASM 2.0",
                    ));
                }
                None => {
                    analyze_opts.version = Some(VersionKind::Qasm30);
                }
            }
        }
    }
    let res = analyze(source, &analyze_opts, callback)?;
    let program = res.program()?;
    let circuit = program.to_ir(&options.lower)?;
    circuit.to_qasm2(&options.to_qasm2)
}
