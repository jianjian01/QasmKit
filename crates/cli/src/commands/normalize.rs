//! Implementation of `qasmkit normalize`.

use qasmkit_common::SourceMap;
use qasmkit_qasm2::{emit_program, parse_in_source};

use crate::args::NormalizeArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::input::load_input;
use crate::output::{
    diagnostic_render_options, emit_stage_diagnostics, render_plain_error, write_command_output,
    write_stderr,
};
use crate::pipeline::{
    classify_emit_error, classify_frontend_diagnostics, emit_error_to_diagnostic,
};

/// Executes `qasmkit normalize` on a single root OpenQASM 2.0 input without touching includes.
pub fn execute(args: &NormalizeArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    let use_color = args.color.resolve(ctx.stderr_is_terminal, ctx.no_color);
    let render_opts = diagnostic_render_options(use_color, args.quiet);

    let loaded = match load_input(&args.input, ctx.stdin, ctx.limits.max_root_bytes) {
        Ok(input) => input,
        Err(err) => {
            let msg = render_plain_error(&err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return err.exit_status();
        }
    };

    let mut sources = SourceMap::new();
    let root = match sources.add_file(&loaded.display_name, &loaded.source) {
        Ok(id) => id,
        Err(err) => {
            let msg = render_plain_error(&err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::ResourceLimit;
        }
    };

    let parse_opts = args.preset.build_parse_options();
    let parsed = parse_in_source(root, &loaded.source, &parse_opts);

    let mut wrote_stderr = false;
    if !parsed.diagnostics.is_empty() {
        if let Err(status) = emit_stage_diagnostics(
            &parsed.diagnostics,
            &sources,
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

    if parsed.has_errors() {
        return classify_frontend_diagnostics(&parsed.diagnostics);
    }

    let emit_opts = ctx.limits.build_emit_options();
    let emitted = match emit_program(&parsed.program, &emit_opts) {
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
            let diags = [emit_error_to_diagnostic(&err, &sources, true)];
            if let Err(status) = emit_stage_diagnostics(
                &diags,
                &sources,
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
