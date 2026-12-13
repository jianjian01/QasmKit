//! Implementation of `qasmkit sample`.

use std::fmt::Write as _;
use std::path::Path;

use qasmkit_common::{Diagnostic, SourceMap};
use qasmkit_ir::{IrCapabilities, VerifiedIr};
use qasmkit_sim::{
    BitString, ClassicalRegister, CompileOptions, OutputKind, Precision, ResourceLimits,
    RunOptions, SampleResult, SamplingAlgorithm, SimError, Simulator,
};

use crate::args::{SampleArgs, SampleMethod};
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::json::{JsonWriter, encode_single_result};
use crate::output::{
    BoundedString, OutputBudgetError, OutputFormat, diagnostic_render_options,
    emit_stage_diagnostics, render_plain_error, render_plain_note, write_command_output,
    write_stderr, write_stdout,
};
use crate::pipeline::{
    analyze_input, classify_analysis, classify_sim_error, classify_to_ir_error, lower_to_ir,
};

/// Structured sampling report shared by text and JSON output.
#[derive(Debug, PartialEq, Eq)]
pub struct SampleReport {
    /// User-facing input display name.
    pub input: String,
    /// Number of shots drawn.
    pub shots: u64,
    /// Root Philox random seed.
    pub seed: u64,
    /// Requested simulation backend (`statevector` or `stabilizer`).
    pub method: SampleMethod,
    /// Actual sampling algorithm chosen by the simulator.
    pub algorithm: SamplingAlgorithm,
    /// Random stream identifier (`philox4x32-10-v1`).
    pub rng: &'static str,
    /// Amplitude storage precision.
    pub precision: Precision,
    /// Effective thread count used by the run.
    pub threads: usize,
    /// Logical qubit count of the compiled circuit.
    pub num_qubits: usize,
    /// Largest local execution width used by the run.
    pub execution_width: usize,
    /// Number of circuit evolutions performed.
    pub evolutions: usize,
    /// Classical registers in declaration order (LSB upward).
    pub layout: Vec<ClassicalRegister>,
    /// Unique outcomes and multiplicities in order of first occurrence.
    pub counts: Vec<(BitString, u64)>,
}

impl SampleReport {
    /// Builds a [`SampleReport`] from a completed [`SampleResult`].
    pub fn from_result(input: String, method: SampleMethod, result: SampleResult) -> Self {
        let meta = result.metadata;
        Self {
            input,
            shots: meta.shots,
            seed: meta.seed,
            method,
            algorithm: meta.algorithm,
            rng: meta.rng,
            precision: meta.precision,
            threads: meta.threads,
            num_qubits: meta.num_qubits,
            execution_width: meta.execution_width,
            evolutions: meta.evolutions,
            layout: result.layout,
            counts: result.counts,
        }
    }

    /// Formats this report as plain UTF-8 text (no ANSI escapes) within `max_bytes`.
    pub fn format_text_bounded(&self, max_bytes: usize) -> Result<String, OutputBudgetError> {
        let mut out = BoundedString::new(max_bytes);
        let _ = writeln!(out, "input: {}", self.input);
        let _ = writeln!(out, "method: {}", self.method.as_str());
        let _ = writeln!(out, "algorithm: {}", algorithm_name(self.algorithm));
        let _ = writeln!(out, "shots: {}", self.shots);
        let _ = writeln!(out, "seed: {}", self.seed);
        let _ = writeln!(out, "rng: {}", self.rng);
        let _ = writeln!(out, "precision: {}", precision_name(self.precision));
        let _ = writeln!(out, "threads: {}", self.threads);
        let _ = writeln!(out, "num_qubits: {}", self.num_qubits);
        let _ = writeln!(out, "execution_width: {}", self.execution_width);
        let _ = writeln!(out, "evolutions: {}", self.evolutions);

        if self.layout.is_empty() {
            let _ = writeln!(out, "layout: none");
        } else {
            let _ = writeln!(out, "layout:");
            for reg in &self.layout {
                let end = reg.offset.saturating_add(reg.width);
                let _ = writeln!(
                    out,
                    "  {}: bits {}..{} (width {})",
                    reg.name, reg.offset, end, reg.width
                );
            }
        }

        let _ = writeln!(out, "counts:");
        for (bits, count) in &self.counts {
            if bits.width() == 0 {
                let _ = writeln!(out, "  \"\": {count}");
            } else {
                let _ = writeln!(out, "  {bits}: {count}");
            }
        }

        out.into_string()
    }

    /// Serializes the `sample.data` JSON v1 object into `w`.
    pub fn write_json_data(&self, w: &mut JsonWriter) -> Result<(), OutputBudgetError> {
        w.write_object(|w| {
            let mut first = true;
            w.write_key(&mut first, "shots")?;
            w.write_u64(self.shots)?;

            w.write_key(&mut first, "seed")?;
            w.write_u64_string(self.seed)?;

            w.write_key(&mut first, "method")?;
            w.write_str(self.method.as_str())?;

            w.write_key(&mut first, "algorithm")?;
            w.write_str(algorithm_name(self.algorithm))?;

            w.write_key(&mut first, "rng")?;
            w.write_str(self.rng)?;

            w.write_key(&mut first, "precision")?;
            w.write_str(precision_name(self.precision))?;

            w.write_key(&mut first, "threads")?;
            w.write_usize(self.threads)?;

            w.write_key(&mut first, "num_qubits")?;
            w.write_usize(self.num_qubits)?;

            w.write_key(&mut first, "execution_width")?;
            w.write_usize(self.execution_width)?;

            w.write_key(&mut first, "evolutions")?;
            w.write_usize(self.evolutions)?;

            w.write_key(&mut first, "layout")?;
            w.write_array(|w| {
                for (i, reg) in self.layout.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_object(|w| {
                        let mut rf = true;
                        w.write_key(&mut rf, "name")?;
                        w.write_str(&reg.name)?;

                        w.write_key(&mut rf, "offset")?;
                        w.write_usize(reg.offset)?;

                        w.write_key(&mut rf, "width")?;
                        w.write_usize(reg.width)
                    })?;
                }
                Ok(())
            })?;

            w.write_key(&mut first, "counts")?;
            w.write_object(|w| {
                for (i, (bits, count)) in self.counts.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_quoted_ascii_display(bits)?;
                    w.write_raw(":")?;
                    w.write_u64(*count)?;
                }
                Ok(())
            })
        })
    }
}

/// Maps [`SamplingAlgorithm`] to its explicit lowercase snake_case name.
///
/// [`SamplingAlgorithm::Sorted`] maps uniformly to `"sorted"` without exposing its
/// internal batch-size payload.
pub const fn algorithm_name(algorithm: SamplingAlgorithm) -> &'static str {
    match algorithm {
        SamplingAlgorithm::Trajectory => "trajectory",
        SamplingAlgorithm::Stabilizer => "stabilizer",
        SamplingAlgorithm::StabilizerJoint => "stabilizer_joint",
        SamplingAlgorithm::Components => "components",
        SamplingAlgorithm::ComponentMarginals => "component_marginals",
        SamplingAlgorithm::Constant => "constant",
        SamplingAlgorithm::FullCdf => "full_cdf",
        SamplingAlgorithm::MarginalCdf => "marginal_cdf",
        SamplingAlgorithm::Sorted { .. } => "sorted",
    }
}

/// Maps [`Precision`] to its explicit lowercase name.
pub const fn precision_name(precision: Precision) -> &'static str {
    match precision {
        Precision::Double => "double",
        Precision::Single => "single",
    }
}

/// Executes `qasmkit sample` for one input.
pub fn execute(args: &SampleArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    match args.format {
        OutputFormat::Text => execute_text(args, ctx),
        OutputFormat::Json => execute_json(args, ctx),
    }
}

fn run_sample(
    args: &SampleArgs,
    ir: &VerifiedIr,
    limits: ResourceLimits,
) -> Result<SampleResult, SimError> {
    let output_kind = match args.method {
        SampleMethod::Statevector => OutputKind::Samples,
        SampleMethod::Stabilizer => OutputKind::StabilizerSamples,
    };
    let mut options = CompileOptions::default();
    options.compress_qubits = true;
    // Static statevector plans can sample disconnected components with independent RNG streams.
    options.split_components = true;
    let sim = Simulator::new(options, limits);
    let plan = sim.compile(ir, output_kind)?;

    let mut run_opts = RunOptions::default();
    run_opts.shots = args.shots;
    run_opts.seed = args.seed;
    run_opts.memory = false;
    sim.estimate_run_resources(&plan, &run_opts)?.check()?;
    sim.run(&plan, &run_opts)
}

fn execute_text(args: &SampleArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    let use_color = args
        .common
        .color
        .resolve(ctx.stderr_is_terminal, ctx.no_color);
    let render_opts = diagnostic_render_options(use_color, args.common.quiet);

    let search_dirs = match resolve_include_dirs(&args.common.frontend.include_dirs) {
        Ok(dirs) => dirs,
        Err(err) => {
            let msg = render_plain_error(&err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::Io;
        }
    };

    let loaded = match load_input(&args.input, ctx.stdin, ctx.limits.max_root_bytes) {
        Ok(input) => input,
        Err(err) => {
            let msg = render_plain_error(&err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return err.exit_status();
        }
    };

    let analyze_opts = args
        .common
        .frontend
        .build_analyze_options(ctx.limits.max_resolved_bytes);
    let analyzed = analyze_input(&loaded, &search_dirs, &analyze_opts);

    let mut wrote_stderr = false;
    if !analyzed.output.diagnostics().is_empty() {
        if let Err(status) = emit_stage_diagnostics(
            analyzed.output.diagnostics(),
            analyzed.output.sources(),
            &render_opts,
            ctx.limits.max_output_bytes,
            wrote_stderr,
            use_color,
            ctx.stderr,
        ) {
            return status;
        }
        wrote_stderr = true;
    }

    let Some(verified) = analyzed.output.verified() else {
        return classify_analysis(&analyzed, false);
    };

    let ir = match lower_to_ir(verified) {
        Ok(ir) => ir,
        Err(err) => {
            let mut diags = err.to_diagnostics();
            if diags.is_empty() {
                diags.push(Diagnostic::error(err.to_string()));
            }
            if let Err(status) = emit_stage_diagnostics(
                &diags,
                analyzed.output.sources(),
                &render_opts,
                ctx.limits.max_output_bytes,
                wrote_stderr,
                use_color,
                ctx.stderr,
            ) {
                return status;
            }
            return classify_to_ir_error(&err);
        }
    };

    let has_measurements = ir.capabilities().contains(IrCapabilities::MEASURE);
    let result = match run_sample(args, &ir, ctx.limits.sim) {
        Ok(result) => result,
        Err(err) => {
            let diags = err.to_diagnostics();
            if let Err(status) = emit_stage_diagnostics(
                &diags,
                analyzed.output.sources(),
                &render_opts,
                ctx.limits.max_output_bytes,
                wrote_stderr,
                use_color,
                ctx.stderr,
            ) {
                return status;
            }
            return classify_sim_error(&err);
        }
    };

    let report = SampleReport::from_result(analyzed.display_name, args.method, result);
    let rendered = match report.format_text_bounded(ctx.limits.max_output_bytes) {
        Ok(text) => text,
        Err(budget_err) => {
            if wrote_stderr {
                let _ = write_stderr(ctx.stderr, "\n");
            }
            let msg = render_plain_error(&budget_err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::ResourceLimit;
        }
    };

    let status = write_command_output(
        &args.output,
        loaded.canonical_path.as_deref(),
        &rendered,
        wrote_stderr,
        use_color,
        ctx.stdout,
        ctx.stderr,
    );
    if status != ExitStatus::Ok {
        return status;
    }

    if !has_measurements && !args.common.quiet {
        if wrote_stderr && write_stderr(ctx.stderr, "\n").is_err() {
            return ExitStatus::Io;
        }
        let note = render_plain_note(
            "circuit contains no measurements; classical bits remain zero",
            use_color,
        );
        if write_stderr(ctx.stderr, &note).is_err() {
            return ExitStatus::Io;
        }
    }

    ExitStatus::Ok
}

fn execute_json(args: &SampleArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    let use_color = args
        .common
        .color
        .resolve(ctx.stderr_is_terminal, ctx.no_color);
    let empty_sources = SourceMap::new();

    let search_dirs = match resolve_include_dirs(&args.common.frontend.include_dirs) {
        Ok(dirs) => dirs,
        Err(err) => {
            let diags = [Diagnostic::error(err.to_string())];
            return emit_sample_json(
                args,
                ctx,
                &args.input.display_name(),
                None,
                &diags,
                &empty_sources,
                None,
                ExitStatus::Io,
                use_color,
            );
        }
    };

    let loaded = match load_input(&args.input, ctx.stdin, ctx.limits.max_root_bytes) {
        Ok(input) => input,
        Err(err) => {
            let diags = [Diagnostic::error(err.to_string())];
            return emit_sample_json(
                args,
                ctx,
                &args.input.display_name(),
                None,
                &diags,
                &empty_sources,
                None,
                err.exit_status(),
                use_color,
            );
        }
    };

    let analyze_opts = args
        .common
        .frontend
        .build_analyze_options(ctx.limits.max_resolved_bytes);
    let analyzed = analyze_input(&loaded, &search_dirs, &analyze_opts);
    let Some(verified) = analyzed.output.verified() else {
        let status = classify_analysis(&analyzed, false);
        return emit_sample_json(
            args,
            ctx,
            &analyzed.display_name,
            loaded.canonical_path.as_deref(),
            analyzed.output.diagnostics(),
            analyzed.output.sources(),
            None,
            status,
            use_color,
        );
    };

    let ir = match lower_to_ir(verified) {
        Ok(ir) => ir,
        Err(err) => {
            let mut diags = analyzed.output.diagnostics().to_vec();
            let stage_diags = err.to_diagnostics();
            if stage_diags.is_empty() {
                diags.push(Diagnostic::error(err.to_string()));
            } else {
                diags.extend(stage_diags);
            }
            return emit_sample_json(
                args,
                ctx,
                &analyzed.display_name,
                loaded.canonical_path.as_deref(),
                &diags,
                analyzed.output.sources(),
                None,
                classify_to_ir_error(&err),
                use_color,
            );
        }
    };

    let result = match run_sample(args, &ir, ctx.limits.sim) {
        Ok(result) => result,
        Err(err) => {
            let mut diags = analyzed.output.diagnostics().to_vec();
            diags.extend(err.to_diagnostics());
            return emit_sample_json(
                args,
                ctx,
                &analyzed.display_name,
                loaded.canonical_path.as_deref(),
                &diags,
                analyzed.output.sources(),
                None,
                classify_sim_error(&err),
                use_color,
            );
        }
    };

    let report = SampleReport::from_result(analyzed.display_name.clone(), args.method, result);
    // In JSON mode, never mix the no-measurement auxiliary hint into `diagnostics` or stderr.
    emit_sample_json(
        args,
        ctx,
        &analyzed.display_name,
        loaded.canonical_path.as_deref(),
        analyzed.output.diagnostics(),
        analyzed.output.sources(),
        Some(&report),
        ExitStatus::Ok,
        use_color,
    )
}

#[allow(clippy::too_many_arguments)]
fn emit_sample_json(
    args: &SampleArgs,
    ctx: &mut RunContext<'_>,
    input: &str,
    input_canonical: Option<&Path>,
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    report: Option<&SampleReport>,
    status: ExitStatus,
    use_color: bool,
) -> ExitStatus {
    let ok = report.is_some();
    let encoded = match encode_single_result(
        "sample",
        input,
        ok,
        diagnostics,
        sources,
        ctx.limits.max_output_bytes,
        |w| match report {
            Some(r) => r.write_json_data(w),
            None => w.write_null(),
        },
    ) {
        Ok(text) => text,
        Err(budget_err) => {
            let msg = render_plain_error(&budget_err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::ResourceLimit;
        }
    };

    if status != ExitStatus::Ok {
        // Failure reports must never replace a requested output file.
        return match write_stdout(ctx.stdout, ctx.stderr, &encoded) {
            ExitStatus::Ok => status,
            error => error,
        };
    }

    write_command_output(
        &args.output,
        input_canonical,
        &encoded,
        false,
        use_color,
        ctx.stdout,
        ctx.stderr,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_measurement_note_propagates_stderr_write_failure_unless_quiet() {
        for (args, expected) in [
            (vec!["sample", "-"], ExitStatus::Io),
            (vec!["sample", "--quiet", "-"], ExitStatus::Ok),
        ] {
            let mut stderr: &mut [u8] = &mut [];
            let mut stdout = Vec::new();
            let mut ctx = RunContext {
                stdin: &mut "OPENQASM 2.0; qreg q[1];".as_bytes(),
                stdout: &mut stdout,
                stderr: &mut stderr,
                stderr_is_terminal: false,
                no_color: true,
                limits: Default::default(),
            };
            assert_eq!(
                crate::run(args.into_iter().map(Into::into), &mut ctx),
                expected
            );
            assert!(!stdout.is_empty());
        }
    }

    #[test]
    fn algorithm_and_precision_names_follow_explicit_snake_case_contract() {
        assert_eq!(algorithm_name(SamplingAlgorithm::Trajectory), "trajectory");
        assert_eq!(algorithm_name(SamplingAlgorithm::Stabilizer), "stabilizer");
        assert_eq!(
            algorithm_name(SamplingAlgorithm::StabilizerJoint),
            "stabilizer_joint"
        );
        assert_eq!(algorithm_name(SamplingAlgorithm::Components), "components");
        assert_eq!(
            algorithm_name(SamplingAlgorithm::ComponentMarginals),
            "component_marginals"
        );
        assert_eq!(algorithm_name(SamplingAlgorithm::Constant), "constant");
        assert_eq!(algorithm_name(SamplingAlgorithm::FullCdf), "full_cdf");
        assert_eq!(
            algorithm_name(SamplingAlgorithm::MarginalCdf),
            "marginal_cdf"
        );
        assert_eq!(
            algorithm_name(SamplingAlgorithm::Sorted { batch_size: 128 }),
            "sorted"
        );
        assert_eq!(precision_name(Precision::Double), "double");
        assert_eq!(precision_name(Precision::Single), "single");
    }
}
