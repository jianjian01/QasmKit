//! Implementation of `qasmkit expand`.

use qasmkit_qasm2::emit_resolved;
use qasmkit_qasm3 as qasm3;

use crate::args::ExpandArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::output::{
    diagnostic_render_options, emit_stage_diagnostics, render_plain_error, write_command_output,
    write_stderr,
};
use crate::pipeline::{
    AnalyzedProgram, analyze_input, classify_analysis, classify_emit_error,
    classify_qasm3_emit_error, emit_error_to_diagnostic, qasm3_emit_error_to_diagnostic,
};

/// Executes `qasmkit expand` on one OpenQASM 2/3 input, emitting self-contained source.
pub fn execute(args: &ExpandArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let emitted = match &analyzed.output {
        AnalyzedProgram::Qasm2(out) => {
            let Some(verified) = out.verified() else {
                return classify_analysis(&analyzed, false);
            };
            let emit_opts = ctx.limits.build_emit_options();
            match emit_resolved(verified, &emit_opts) {
                Ok(text) => text,
                Err(err @ qasmkit_qasm2::EmitError::OutputTooLarge { .. }) => {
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
            }
        }
        AnalyzedProgram::Qasm3(out) => {
            let Some(verified) = out.verified() else {
                return classify_analysis(&analyzed, false);
            };
            let emit_opts = qasm3::EmitOptions {
                inline_includes: true,
                preserve_stdlib_include: true,
                max_bytes: ctx.limits.max_output_bytes,
            };
            match qasm3::emit_resolved(verified, &emit_opts) {
                Ok(text) => text,
                Err(err) => {
                    let diags = [qasm3_emit_error_to_diagnostic(
                        &err,
                        analyzed.output.sources(),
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
                    return classify_qasm3_emit_error(&err);
                }
            }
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
