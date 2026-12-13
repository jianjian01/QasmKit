//! Shared QASM 2 analysis and IR lowering pipeline used by CLI commands.

use std::path::PathBuf;

use qasmkit_common::{Diagnostic, SourceMap};
use qasmkit_ir::{InlineBasis, InlineError, InlineOptions, StatsError, VerifiedIr, inline_gates};
use qasmkit_qasm2::{
    AnalyzeOptions, EmitError, EmitOptions, ExpandOptions, FromIrError, FromIrOptions,
    FullAnalyzeOutput, ParseOptions, Qelib1, Qelib1Precedence, StdlibRecognition, ToIrError,
    ToIrOptions, UGateConvention, VerifiedProgram, analyze_with_root_id,
};
use qasmkit_sim::{ResourceLimits as SimResourceLimits, SimError};

use crate::error::{ExitStatus, is_frontend_budget_code};
use crate::include::{DiskIncludeResolver, IncludeSearchDir};
use crate::input::{DEFAULT_MAX_ROOT_BYTES, LoadedInput};
use crate::output::DEFAULT_MAX_OUTPUT_BYTES;

/// OpenQASM 2 compatibility preset selected via `--strict` or `--relaxed`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum CompatPreset {
    /// Lenient QasmKit preset (CLI default).
    #[default]
    Relaxed,
    /// Strict arXiv:1707.03429 Appendix A + body `include` preset.
    Strict,
}

impl CompatPreset {
    /// Builds [`ParseOptions`] matching this compatibility preset.
    pub const fn build_parse_options(self) -> ParseOptions {
        match self {
            Self::Relaxed => ParseOptions::relaxed(),
            Self::Strict => ParseOptions::strict(),
        }
    }
}

/// Embedded `qelib1.inc` selection mapped from `--qelib1`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Qelib1Choice {
    /// Embedded 23-gate paper `qelib1.inc` (`Qelib1::Spec`).
    #[default]
    Spec,
    /// Embedded 42-gate Qiskit legacy `qelib1.inc` (`Qelib1::QiskitLegacy`).
    Qiskit,
    /// Disable embedded `qelib1.inc` (`Qelib1::None`); disk files may still resolve.
    None,
}

impl Qelib1Choice {
    /// Converts this CLI selection to [`Qelib1`].
    pub const fn to_qasm2(self) -> Qelib1 {
        match self {
            Self::Spec => Qelib1::Spec,
            Self::Qiskit => Qelib1::QiskitLegacy,
            Self::None => Qelib1::None,
        }
    }
}

/// Target gate basis accepted by `--basis`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BasisChoice {
    /// Universal `{U, CX, GPhase}` basis (`--basis u,cx`).
    UCx,
}

/// Shared gate-inlining configuration used by `stats` (`--inline` / `--basis`)
/// and `decompose` (`--inline-only` / `--basis`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum InlineMode {
    /// Inline composite gates while keeping standard and opaque calls (`InlineBasis::AllStandard`, `allow_opaque = true`).
    #[default]
    InlineOnly,
    /// Inline composite gates and decompose to the requested basis (`InlineBasis::UniversalUCx`, `allow_opaque = false`).
    Basis(BasisChoice),
}

/// Counting mode reported by `qasmkit stats`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum StatsMode {
    /// Count lowered IR operations as written (register broadcasts expanded, composite gates kept as calls).
    #[default]
    Calls,
    /// Inline composite gates while keeping standard and opaque calls (`--inline`).
    Inline,
    /// Decompose to `{U, CX, GPhase}`, rejecting residual opaque calls (`--basis u,cx`).
    UCx,
}

impl StatsMode {
    /// Canonical lowercase name used in text and JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::Inline => "inline",
            Self::UCx => "u_cx",
        }
    }

    /// Returns the shared [`InlineMode`] to run before `analyze_stats`, or `None` for `calls`.
    pub const fn inline_mode(self) -> Option<InlineMode> {
        match self {
            Self::Calls => None,
            Self::Inline => Some(InlineMode::InlineOnly),
            Self::UCx => Some(InlineMode::Basis(BasisChoice::UCx)),
        }
    }
}

/// Shared frontend options accepted by analysis-backed commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrontendOptions {
    /// `--strict` vs `--relaxed` preset.
    pub preset: CompatPreset,
    /// Embedded `qelib1.inc` variant.
    pub qelib1: Qelib1Choice,
    /// Explicit `-I` / `--include-dir` search paths in CLI order.
    pub include_dirs: Vec<PathBuf>,
}

impl FrontendOptions {
    /// Builds [`AnalyzeOptions`] honoring the CLI preset, `qelib1` choice,
    /// `BuiltinFirst` precedence, and configured include byte budget.
    pub fn build_analyze_options(&self, max_resolved_bytes: usize) -> AnalyzeOptions {
        let mut opts = match self.preset {
            CompatPreset::Relaxed => AnalyzeOptions::relaxed(),
            CompatPreset::Strict => AnalyzeOptions::strict(),
        };
        opts.qelib1 = self.qelib1.to_qasm2();
        opts.qelib1_precedence = Qelib1Precedence::BuiltinFirst;
        opts.expand.max_resolved_bytes = max_resolved_bytes;
        opts
    }
}

/// Runtime resource limits enforced across CLI stages (overridable in unit tests).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct RuntimeLimits {
    /// Maximum byte length of each root file or stdin buffer (default 64 MiB).
    pub max_root_bytes: usize,
    /// Maximum cumulative bytes resolved across includes for one root input (default 64 MiB).
    pub max_resolved_bytes: usize,
    /// Maximum byte length of rendered text, JSON, or emitted QASM output (default 64 MiB).
    pub max_output_bytes: usize,
    /// Maximum total emitted IR operations produced by `inline_gates` (default 1,000,000).
    pub max_inlined_ops: usize,
    /// Maximum cumulative work budget for `inline_gates` (default 10,000,000).
    pub max_inline_work: usize,
    /// Simulator compilation and execution resource ceilings (serial, 1M shots, 512 MiB, 2^34 work).
    pub sim: SimResourceLimits,
}

impl Default for RuntimeLimits {
    fn default() -> Self {
        let inline_defaults = InlineOptions::default();
        Self {
            max_root_bytes: DEFAULT_MAX_ROOT_BYTES,
            max_resolved_bytes: ExpandOptions::DEFAULT_MAX_RESOLVED_BYTES,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            max_inlined_ops: inline_defaults.max_inlined_ops,
            max_inline_work: inline_defaults.max_work,
            sim: SimResourceLimits::default(),
        }
    }
}

impl RuntimeLimits {
    /// Builds canonical CLI [`EmitOptions`] bounded by [`Self::max_output_bytes`].
    pub fn build_emit_options(&self) -> EmitOptions {
        EmitOptions::default().with_max_output_bytes(Some(self.max_output_bytes))
    }

    /// Builds shared [`InlineOptions`] for `stats --inline`/`--basis` and `decompose`.
    ///
    /// Basis decomposition (`--basis u,cx`) explicitly sets `allow_opaque = false` so
    /// residual opaque calls are rejected.
    pub fn build_inline_options(&self, mode: InlineMode) -> InlineOptions {
        let mut opts = InlineOptions::default();
        opts.max_inlined_ops = self.max_inlined_ops;
        opts.max_work = self.max_inline_work;
        match mode {
            InlineMode::InlineOnly => {
                opts.basis = InlineBasis::AllStandard;
                opts.allow_opaque = true;
            }
            InlineMode::Basis(BasisChoice::UCx) => {
                opts.basis = InlineBasis::UniversalUCx;
                opts.allow_opaque = false;
            }
        }
        opts
    }

    /// Builds canonical CLI [`FromIrOptions`] using [`UGateConvention::Qiskit`].
    pub fn build_from_ir_options(&self, allow_phase_loss: bool) -> FromIrOptions {
        let mut opts = FromIrOptions::default();
        opts.u_convention = UGateConvention::Qiskit;
        opts.drop_uncontrolled_gphase = allow_phase_loss;
        opts
    }
}

/// Result of analyzing one root input with an isolated [`DiskIncludeResolver`].
pub struct AnalyzedInput {
    /// Human-facing input name (user path or `<stdin>`).
    pub display_name: String,
    /// Full frontend output retaining `SourceMap`, diagnostics, and verification proof.
    pub output: FullAnalyzeOutput,
    /// Whether the CLI disk resolver itself aborted due to remaining-byte budget exhaustion.
    pub resolver_budget_exceeded: bool,
}

/// Runs the OpenQASM 2 analysis pipeline on `input` with an isolated disk resolver.
pub fn analyze_input(
    input: &LoadedInput,
    search_dirs: &[IncludeSearchDir],
    options: &AnalyzeOptions,
) -> AnalyzedInput {
    let resolver = DiskIncludeResolver::new(
        &input.root_id,
        input.root_canonical_dir.as_ref(),
        input.root_display_dir.as_deref(),
        search_dirs,
        options.expand.max_resolved_bytes,
    );

    let output = analyze_with_root_id(
        &input.root_id,
        &input.display_name,
        &input.source,
        &resolver,
        options,
    );

    AnalyzedInput {
        display_name: input.display_name.clone(),
        output,
        resolver_budget_exceeded: resolver.budget_exceeded(),
    }
}

/// Classifies an analyzed input's exit status according to the CLI exit-code contract.
///
/// Resource limits (`4`) take precedence over general processing failures (`1`).
/// When `deny_warnings` is `true`, any warning causes exit `1` without altering
/// the diagnostic's original [`qasmkit_common::Severity`].
pub fn classify_analysis(analyzed: &AnalyzedInput, deny_warnings: bool) -> ExitStatus {
    if analyzed.resolver_budget_exceeded {
        return ExitStatus::ResourceLimit;
    }
    if analyzed
        .output
        .diagnostics()
        .iter()
        .any(|d| d.is_error() && d.code.as_deref().is_some_and(is_frontend_budget_code))
    {
        return ExitStatus::ResourceLimit;
    }
    if analyzed.output.verified().is_none() {
        return ExitStatus::Processing;
    }
    if deny_warnings && analyzed.output.diagnostics().iter().any(|d| d.is_warning()) {
        return ExitStatus::Processing;
    }
    ExitStatus::Ok
}

/// Lowers a verified OpenQASM 2 program to verified IR using the unified CLI policy:
/// [`UGateConvention::Qiskit`] and [`StdlibRecognition::VerifiedQelib1`].
pub fn lower_to_ir(program: &VerifiedProgram) -> Result<VerifiedIr, ToIrError> {
    let mut options = ToIrOptions::default();
    options.u_convention = UGateConvention::Qiskit;
    options.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    program.to_ir(&options)
}

/// Runs [`inline_gates`] using the shared CLI inlining configuration and budgets.
pub fn run_inline_gates(
    ir: &VerifiedIr,
    mode: InlineMode,
    limits: &RuntimeLimits,
) -> Result<VerifiedIr, InlineError> {
    let options = limits.build_inline_options(mode);
    inline_gates(ir, &options)
}

/// Maps [`FromIrError`] to CLI exit code `4` (resource/allocation limit) or `1` (processing error).
pub const fn classify_from_ir_error(err: &FromIrError) -> ExitStatus {
    match err {
        FromIrError::ResourceLimit { .. } | FromIrError::AllocationFailed { .. } => {
            ExitStatus::ResourceLimit
        }
        _ => ExitStatus::Processing,
    }
}

/// Converts a [`FromIrError`] into renderable diagnostics, attaching a hint when an
/// uncontrolled global phase can be opted out via `--allow-phase-loss`.
pub fn from_ir_error_to_diagnostics(err: &FromIrError) -> Vec<Diagnostic> {
    let mut diags = err.to_diagnostics();
    if diags.is_empty() {
        diags.push(Diagnostic::error(err.to_string()));
    }
    if matches!(err, FromIrError::UnrepresentableGlobalPhase { .. })
        && let Some(first) = diags.first_mut()
    {
        first.notes.push(
            "pass `--allow-phase-loss` to drop unrepresentable uncontrolled global phase (warning LQ2W001)"
                .to_owned(),
        );
    }
    diags
}

/// Maps [`ToIrError`] to CLI exit code `4` (resource/allocation limit) or `1` (processing error).
pub fn classify_to_ir_error(err: &ToIrError) -> ExitStatus {
    match err {
        ToIrError::ResourceLimit { .. } | ToIrError::AllocationFailed { .. } => {
            ExitStatus::ResourceLimit
        }
        ToIrError::Verification(errors) if errors.iter().any(|e| e.code == "IR001") => {
            ExitStatus::ResourceLimit
        }
        _ => ExitStatus::Processing,
    }
}

/// Classifies a slice of frontend parse/lex diagnostics into CLI exit status.
pub fn classify_frontend_diagnostics(diagnostics: &[Diagnostic]) -> ExitStatus {
    if diagnostics
        .iter()
        .any(|d| d.is_error() && d.code.as_deref().is_some_and(is_frontend_budget_code))
    {
        return ExitStatus::ResourceLimit;
    }
    if diagnostics.iter().any(Diagnostic::is_error) {
        return ExitStatus::Processing;
    }
    ExitStatus::Ok
}

/// Maps [`StatsError`] to CLI exit code `4` (resource/allocation limit) or `1` (processing error).
pub fn classify_stats_error(err: &StatsError) -> ExitStatus {
    match err {
        StatsError::ResourceLimit { .. } | StatsError::AllocationFailed { .. } => {
            ExitStatus::ResourceLimit
        }
        _ => ExitStatus::Processing,
    }
}

/// Maps [`InlineError`] to CLI exit code `4` (resource/allocation limit) or `1` (processing error).
pub fn classify_inline_error(err: &InlineError) -> ExitStatus {
    match err {
        InlineError::ResourceLimit { .. } | InlineError::AllocationFailed { .. } => {
            ExitStatus::ResourceLimit
        }
        InlineError::Verification(errors) if errors.iter().any(|e| e.code == "IR001") => {
            ExitStatus::ResourceLimit
        }
        _ => ExitStatus::Processing,
    }
}

/// Maps [`SimError`] to CLI exit code `4` (resource/allocation limit) or `1` (processing error).
pub fn classify_sim_error(err: &SimError) -> ExitStatus {
    match err {
        SimError::Limit { .. } | SimError::Allocation | SimError::Overflow => {
            ExitStatus::ResourceLimit
        }
        SimError::Inline(inline_err) => classify_inline_error(inline_err),
        SimError::Expression(ir_err) if ir_err.code == "IR001" => ExitStatus::ResourceLimit,
        _ => ExitStatus::Processing,
    }
}

/// Maps [`EmitError`] to CLI exit code `4` (`OutputTooLarge`) or `1` (processing error).
pub const fn classify_emit_error(err: &EmitError) -> ExitStatus {
    match err {
        EmitError::OutputTooLarge { .. } => ExitStatus::ResourceLimit,
        _ => ExitStatus::Processing,
    }
}

/// Adapts an [`EmitError`] into a renderable [`Diagnostic`], attaching a primary
/// source label only when the error carries a valid registered span.
pub fn emit_error_to_diagnostic(
    err: &EmitError,
    sources: &SourceMap,
    suggest_expand: bool,
) -> Diagnostic {
    let msg = err.to_string();
    let mut diag = Diagnostic::error(msg.clone());
    if let Some(span) = err.span()
        && !span.source.is_synthetic()
        && sources.get(span.source).is_some()
    {
        diag = diag.with_primary_label(span, msg);
    }
    if suggest_expand && matches!(err, EmitError::EmptyBarrier { .. }) {
        diag = diag.with_note(
            "empty `barrier;` requires semantic register resolution; use `qasmkit expand` instead",
        );
    }
    diag
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_common::Span;
    use qasmkit_ir::IrError;
    use qasmkit_qasm2::ConversionLimitKind;

    #[test]
    fn to_ir_and_stats_error_classification_separates_limits_from_processing() {
        assert_eq!(
            classify_to_ir_error(&ToIrError::ResourceLimit {
                kind: ConversionLimitKind::ExpandedOps,
                limit: 10,
                span: Span::DUMMY,
            }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_to_ir_error(&ToIrError::AllocationFailed { span: Span::DUMMY }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_to_ir_error(&ToIrError::Verification(vec![IrError::new(
                "IR001",
                Span::DUMMY,
                "limit exceeded"
            )])),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_to_ir_error(&ToIrError::Verification(vec![IrError::new(
                "IR005",
                Span::DUMMY,
                "unknown qubit"
            )])),
            ExitStatus::Processing
        );
        assert_eq!(
            classify_to_ir_error(&ToIrError::NonFiniteConstant { span: Span::DUMMY }),
            ExitStatus::Processing
        );
        assert_eq!(
            classify_stats_error(&StatsError::ResourceLimit {
                limit: 10,
                span: Span::DUMMY,
            }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_stats_error(&StatsError::AllocationFailed { span: Span::DUMMY }),
            ExitStatus::ResourceLimit
        );
    }

    #[test]
    fn emit_inline_and_sim_error_classification_and_diagnostic_adaptation() {
        use qasmkit_ir::InlineLimitKind;

        assert_eq!(
            classify_emit_error(&EmitError::OutputTooLarge { limit: 16 }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_emit_error(&EmitError::EmptyBarrier { span: Span::DUMMY }),
            ExitStatus::Processing
        );

        let mut sources = SourceMap::new();
        let file = sources
            .add_file("demo.qasm", "OPENQASM 2.0;\nbarrier;\n")
            .unwrap();
        let span = Span::new(file, 14, 22);
        let barrier_diag =
            emit_error_to_diagnostic(&EmitError::EmptyBarrier { span }, &sources, true);
        assert_eq!(barrier_diag.labels.len(), 1);
        assert!(
            barrier_diag
                .notes
                .iter()
                .any(|n| n.contains("qasmkit expand"))
        );

        // Location-less `EmitError::OutputTooLarge` and synthetic spans emit no fake labels.
        let size_diag =
            emit_error_to_diagnostic(&EmitError::OutputTooLarge { limit: 16 }, &sources, true);
        assert!(size_diag.labels.is_empty());
        let dummy_diag = emit_error_to_diagnostic(
            &EmitError::EmptyProgram { span: Span::DUMMY },
            &sources,
            false,
        );
        assert!(dummy_diag.labels.is_empty());

        assert_eq!(
            classify_sim_error(&SimError::Limit {
                resource: "shots",
                required: 1_000_001,
                limit: 1_000_000,
            }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_sim_error(&SimError::Allocation),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_sim_error(&SimError::Overflow),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_sim_error(&SimError::Inline(InlineError::ResourceLimit {
                kind: InlineLimitKind::InlinedOps,
                limit: 100,
                span: Span::DUMMY,
                definition_span: None,
            })),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_sim_error(&SimError::Inline(InlineError::UnsupportedBasis {
                detail: "opaque not allowed",
                span: Span::DUMMY,
                definition_span: None,
            })),
            ExitStatus::Processing
        );
        assert_eq!(
            classify_sim_error(&SimError::Unsupported {
                reason: "non-Clifford gate",
                span: Span::DUMMY,
            }),
            ExitStatus::Processing
        );
    }

    #[test]
    fn inline_options_and_from_ir_error_classification_match_contract() {
        let limits = RuntimeLimits::default();
        let inline_only = limits.build_inline_options(InlineMode::InlineOnly);
        assert_eq!(inline_only.basis, InlineBasis::AllStandard);
        assert!(inline_only.allow_opaque);

        let u_cx = limits.build_inline_options(InlineMode::Basis(BasisChoice::UCx));
        assert_eq!(u_cx.basis, InlineBasis::UniversalUCx);
        assert!(!u_cx.allow_opaque);

        assert_eq!(StatsMode::Calls.as_str(), "calls");
        assert_eq!(StatsMode::Inline.as_str(), "inline");
        assert_eq!(StatsMode::UCx.as_str(), "u_cx");
        assert_eq!(StatsMode::Calls.inline_mode(), None);
        assert_eq!(
            StatsMode::Inline.inline_mode(),
            Some(InlineMode::InlineOnly)
        );
        assert_eq!(
            StatsMode::UCx.inline_mode(),
            Some(InlineMode::Basis(BasisChoice::UCx))
        );

        assert_eq!(
            classify_from_ir_error(&FromIrError::ResourceLimit {
                kind: ConversionLimitKind::Statements,
                limit: 10,
                span: Span::DUMMY,
            }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_from_ir_error(&FromIrError::AllocationFailed { span: Span::DUMMY }),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            classify_from_ir_error(&FromIrError::UnrepresentableGlobalPhase { span: Span::DUMMY }),
            ExitStatus::Processing
        );
        assert_eq!(
            classify_from_ir_error(&FromIrError::UnsupportedFeature {
                feature: "hardware_qubits",
                span: Span::DUMMY,
            }),
            ExitStatus::Processing
        );

        let phase_diags = from_ir_error_to_diagnostics(&FromIrError::UnrepresentableGlobalPhase {
            span: Span::DUMMY,
        });
        assert_eq!(phase_diags.len(), 1);
        assert_eq!(phase_diags[0].code.as_deref(), Some("LQ2102"));
        assert!(
            phase_diags[0]
                .notes
                .iter()
                .any(|n| n.contains("--allow-phase-loss"))
        );
    }
}
