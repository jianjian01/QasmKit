//! Implementation of `qasmkit decompose`.

use qasmkit_common::{Diagnostic, Version};
use qasmkit_qasm2::{EmitError, emit_program, from_ir};
use qasmkit_qasm3 as qasm3;

use crate::args::DecomposeArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::output::{
    diagnostic_render_options, emit_stage_diagnostics, render_diagnostics_bounded,
    render_plain_error, write_command_output, write_stderr,
};
use crate::pipeline::{
    ResolvedLanguage, analyze_input, classify_analysis, classify_emit_error,
    classify_from_ir_error, classify_inline_error, classify_qasm3_diagnostic,
    emit_error_to_diagnostic, from_ir_error_to_diagnostics, lower_analyzed_to_ir, run_inline_gates,
};

/// Executes `qasmkit decompose` on one OpenQASM 2/3 input.
pub fn execute(args: &DecomposeArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let inlined = match run_inline_gates(&ir, args.mode, &ctx.limits) {
        Ok(inlined) => inlined,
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
            return classify_inline_error(&err);
        }
    };

    let input_lang = analyzed.output.language();
    let target_lang = args.target.resolve(input_lang);

    match target_lang {
        ResolvedLanguage::Qasm2 => {
            let from_ir_opts = ctx.limits.build_from_ir_options(args.allow_phase_loss);
            let lifted = match from_ir(&inlined, &from_ir_opts) {
                Ok(lifted) => lifted,
                Err(err) => {
                    let diags = from_ir_error_to_diagnostics(&err);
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
                    return classify_from_ir_error(&err);
                }
            };

            let phase_diags = lifted.phase_loss_diagnostics();
            let rendered_phase_warnings = if phase_diags.is_empty() {
                None
            } else {
                match render_diagnostics_bounded(
                    &phase_diags,
                    analyzed.output.sources(),
                    &render_opts,
                    ctx.limits.max_output_bytes,
                ) {
                    Ok(text) => Some(text),
                    Err(budget_err) => {
                        if wrote_stderr {
                            let _ = write_stderr(ctx.stderr, "\n");
                        }
                        let msg = render_plain_error(&budget_err.to_string(), use_color);
                        let _ = write_stderr(ctx.stderr, &msg);
                        return ExitStatus::ResourceLimit;
                    }
                }
            };

            let emit_opts = ctx.limits.build_emit_options();
            let emitted = match emit_program(&lifted.into_program(), &emit_opts) {
                Ok(text) => text,
                Err(err @ EmitError::OutputTooLarge { .. }) => {
                    if wrote_stderr {
                        let _ = write_stderr(ctx.stderr, "\n");
                    }
                    let msg = render_plain_error(&err.to_string(), use_color);
                    let _ = write_stderr(ctx.stderr, &msg);
                    return ExitStatus::ResourceLimit;
                }
                Err(err) => {
                    let diags = [emit_error_to_diagnostic(
                        &err,
                        analyzed.output.sources(),
                        false,
                    )];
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
                    return classify_emit_error(&err);
                }
            };

            let status = write_command_output(
                &args.output,
                loaded.canonical_path.as_deref(),
                &emitted,
                wrote_stderr,
                use_color,
                ctx.stdout,
                ctx.stderr,
            );
            if status != ExitStatus::Ok {
                return status;
            }

            if let Some(warnings) = rendered_phase_warnings {
                if wrote_stderr && write_stderr(ctx.stderr, "\n").is_err() {
                    return ExitStatus::Io;
                }
                if write_stderr(ctx.stderr, &warnings).is_err() {
                    return ExitStatus::Io;
                }
            }

            ExitStatus::Ok
        }
        ResolvedLanguage::Qasm3 => {
            let version = match analyzed.output.qasm3_version() {
                Some(v) if v.major == 3 && v.minor == Some(1) => Version::new(3, 1),
                _ => Version::new(3, 0),
            };
            let input_contract = match input_lang {
                ResolvedLanguage::Qasm2 => qasm3::LiftInput::ResetToZero,
                ResolvedLanguage::Qasm3 => qasm3::LiftInput::RequireReset,
            };
            let lift_opts = qasm3::LiftOptions {
                version,
                input: input_contract,
                max_bytes: ctx.limits.max_output_bytes,
                ..Default::default()
            };
            let emitted = match qasm3::from_ir_with_options(&inlined, &lift_opts) {
                Ok(text) => text,
                Err(diag) => {
                    let status = classify_qasm3_diagnostic(&diag);
                    let diags = [diag];
                    if let Err(io_status) = emit_stage_diagnostics(
                        &diags,
                        analyzed.output.sources(),
                        &render_opts,
                        ctx.limits.max_output_bytes,
                        wrote_stderr,
                        use_color,
                        ctx.stderr,
                    ) {
                        return io_status;
                    }
                    return status;
                }
            };

            write_command_output(
                &args.output,
                loaded.canonical_path.as_deref(),
                &emitted,
                wrote_stderr,
                use_color,
                ctx.stdout,
                ctx.stderr,
            )
        }
    }
}
