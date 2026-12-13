//! Implementation of `qasmkit decompose`.

use qasmkit_common::Diagnostic;
use qasmkit_qasm2::{EmitError, emit_program, from_ir};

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
    analyze_input, classify_analysis, classify_emit_error, classify_from_ir_error,
    classify_inline_error, classify_to_ir_error, emit_error_to_diagnostic,
    from_ir_error_to_diagnostics, lower_to_ir, run_inline_gates,
};

/// Executes `qasmkit decompose` on one OpenQASM 2.0 input.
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
