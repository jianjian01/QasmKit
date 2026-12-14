//! Implementation of `qasmkit expect`.

use std::fmt::Write as _;

use qasmkit_sim::{CompileOptions, ResourceLimits, Simulator};

use crate::args::ExpectArgs;
use crate::commands::RunContext;
use crate::commands::sample::precision_name;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::json::JsonWriter;
use crate::output::{
    BoundedString, OutputBudgetError, OutputFormat, diagnostic_render_options,
    emit_stage_diagnostics, render_plain_error, write_command_output, write_stderr,
};
use crate::pipeline::{analyze_input, classify_analysis, classify_sim_error, lower_analyzed_to_ir};

/// Executes `qasmkit expect` to evaluate a weighted sum of Pauli observables.
pub fn execute(args: &ExpectArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let analyzed = analyze_input(&loaded, &search_dirs, &args.common.frontend, &ctx.limits);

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

    if !analyzed.output.is_verified() {
        return classify_analysis(&analyzed, false);
    }

    let ir = match lower_analyzed_to_ir(&analyzed) {
        Ok(ir) => ir,
        Err((diags, status)) => {
            if !diags.is_empty()
                && let Err(io_status) = emit_stage_diagnostics(
                    &diags,
                    analyzed.output.sources(),
                    &render_opts,
                    ctx.limits.max_output_bytes,
                    wrote_stderr,
                    use_color,
                    ctx.stderr,
                )
            {
                return io_status;
            }
            return status;
        }
    };

    let mut options = if args.optimize {
        CompileOptions::fast()
    } else {
        CompileOptions::default()
    };
    options.precision = args.precision;
    let mut limits: ResourceLimits = ctx.limits.sim;
    if let Some(threads) = args.threads {
        limits.max_threads = threads;
    }
    let sim = Simulator::new(options, limits);

    let value = match sim.expectation_ir(&ir, &args.pauli_terms) {
        Ok(val) => val,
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

    let rendered = match args.format {
        OutputFormat::Text => format_text(
            &analyzed.display_name,
            args.precision,
            value,
            ctx.limits.max_output_bytes,
        ),
        OutputFormat::Json => format_json(
            &analyzed.display_name,
            args.precision,
            value,
            ctx.limits.max_output_bytes,
        ),
    };

    let rendered = match rendered {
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

    write_command_output(
        &args.output,
        loaded.canonical_path.as_deref(),
        &rendered,
        wrote_stderr,
        use_color,
        ctx.stdout,
        ctx.stderr,
    )
}

fn format_text(
    input: &str,
    precision: qasmkit_sim::Precision,
    value: f64,
    max_bytes: usize,
) -> Result<String, OutputBudgetError> {
    let mut out = BoundedString::new(max_bytes);
    let _ = writeln!(out, "input: {input}");
    let _ = writeln!(out, "precision: {}", precision_name(precision));
    let _ = writeln!(out, "expectation: {value:.12}");
    out.into_string()
}

fn format_json(
    input: &str,
    precision: qasmkit_sim::Precision,
    value: f64,
    max_bytes: usize,
) -> Result<String, OutputBudgetError> {
    let mut w = JsonWriter::new(max_bytes);
    w.write_object(|w| {
        let mut first = true;
        w.write_key(&mut first, "input")?;
        w.write_str(input)?;
        w.write_key(&mut first, "precision")?;
        w.write_str(precision_name(precision))?;
        w.write_key(&mut first, "expectation")?;
        w.write_raw(&format!("{value}"))
    })?;
    w.write_raw("\n")?;
    w.into_string()
}
