//! Implementation of `qasmkit statevector`.

use std::fmt::Write as _;

use qasmkit_sim::{CompileOptions, Precision, ResourceLimits, Simulator};

use crate::args::StatevectorArgs;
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

/// Executes `qasmkit statevector` for one pure-unitary input circuit.
pub fn execute(args: &StatevectorArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let (num_qubits, amplitudes, probabilities): (usize, Vec<(f64, f64)>, Option<Vec<f64>>) =
        match args.precision {
            Precision::Double => match sim.statevector(&ir) {
                Ok(sv) => {
                    let probs = if args.probabilities {
                        match sv.probabilities() {
                            Ok(p) => Some(p),
                            Err(err) => {
                                let diags = err.to_diagnostics();
                                let _ = emit_stage_diagnostics(
                                    &diags,
                                    analyzed.output.sources(),
                                    &render_opts,
                                    ctx.limits.max_output_bytes,
                                    wrote_stderr,
                                    use_color,
                                    ctx.stderr,
                                );
                                return classify_sim_error(&err);
                            }
                        }
                    } else {
                        None
                    };
                    let amps = sv.amplitudes().iter().map(|c| (c.re, c.im)).collect();
                    (sv.num_qubits(), amps, probs)
                }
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
            },
            Precision::Single => match sim.statevector_single(&ir) {
                Ok(sv) => {
                    let probs = if args.probabilities {
                        match sv.probabilities() {
                            Ok(p) => Some(p),
                            Err(err) => {
                                let diags = err.to_diagnostics();
                                let _ = emit_stage_diagnostics(
                                    &diags,
                                    analyzed.output.sources(),
                                    &render_opts,
                                    ctx.limits.max_output_bytes,
                                    wrote_stderr,
                                    use_color,
                                    ctx.stderr,
                                );
                                return classify_sim_error(&err);
                            }
                        }
                    } else {
                        None
                    };
                    let amps = sv
                        .amplitudes()
                        .iter()
                        .map(|c| (f64::from(c.re), f64::from(c.im)))
                        .collect();
                    (sv.num_qubits(), amps, probs)
                }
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
            },
        };

    let rendered = match args.format {
        OutputFormat::Text => format_text(
            &analyzed.display_name,
            args.precision,
            num_qubits,
            &amplitudes,
            probabilities.as_deref(),
            ctx.limits.max_output_bytes,
        ),
        OutputFormat::Json => format_json(
            &analyzed.display_name,
            args.precision,
            num_qubits,
            &amplitudes,
            probabilities.as_deref(),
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

fn format_basis(index: usize, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    format!("{index:0width$b}")
}

fn format_text(
    input: &str,
    precision: Precision,
    num_qubits: usize,
    amplitudes: &[(f64, f64)],
    probabilities: Option<&[f64]>,
    max_bytes: usize,
) -> Result<String, OutputBudgetError> {
    let mut out = BoundedString::new(max_bytes);
    let _ = writeln!(out, "input: {input}");
    let _ = writeln!(out, "precision: {}", precision_name(precision));
    let _ = writeln!(out, "num_qubits: {num_qubits}");
    if let Some(probs) = probabilities {
        let _ = writeln!(out, "probabilities:");
        for (i, p) in probs.iter().enumerate() {
            let basis = format_basis(i, num_qubits);
            let _ = writeln!(out, "  |{basis}>: {p:.12}");
        }
    } else {
        let _ = writeln!(out, "amplitudes:");
        for (i, (re, im)) in amplitudes.iter().enumerate() {
            let basis = format_basis(i, num_qubits);
            let sign = if *im < 0.0 { '-' } else { '+' };
            let _ = writeln!(out, "  |{basis}>: {re:.12} {sign} {:.12}i", im.abs());
        }
    }
    out.into_string()
}

fn format_json(
    input: &str,
    precision: Precision,
    num_qubits: usize,
    amplitudes: &[(f64, f64)],
    probabilities: Option<&[f64]>,
    max_bytes: usize,
) -> Result<String, OutputBudgetError> {
    let mut w = JsonWriter::new(max_bytes);
    w.write_object(|w| {
        let mut first = true;
        w.write_key(&mut first, "input")?;
        w.write_str(input)?;
        w.write_key(&mut first, "precision")?;
        w.write_str(precision_name(precision))?;
        w.write_key(&mut first, "num_qubits")?;
        w.write_usize(num_qubits)?;
        if let Some(probs) = probabilities {
            w.write_key(&mut first, "probabilities")?;
            w.write_array(|w| {
                for (i, p) in probs.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_raw(&format!("{p}"))?;
                }
                Ok(())
            })?;
        } else {
            w.write_key(&mut first, "amplitudes")?;
            w.write_array(|w| {
                for (i, (re, im)) in amplitudes.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_array(|w| {
                        w.write_raw(&format!("{re}"))?;
                        w.write_raw(",")?;
                        w.write_raw(&format!("{im}"))
                    })?;
                }
                Ok(())
            })?;
        }
        Ok(())
    })?;
    w.write_raw("\n")?;
    w.into_string()
}
