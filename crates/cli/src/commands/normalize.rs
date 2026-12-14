//! Implementation of `qasmkit normalize`.

use qasmkit_common::SourceMap;
use qasmkit_qasm2::{emit_program, parse_in_source};
use qasmkit_qasm3 as qasm3;

use crate::args::NormalizeArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::input::load_input;
use crate::output::{
    diagnostic_render_options, emit_stage_diagnostics, render_plain_error, write_command_output,
    write_stderr,
};
use crate::pipeline::{
    CompatPreset, ResolvedLanguage, classify_emit_error, classify_frontend_diagnostics,
    classify_qasm3_emit_error, emit_error_to_diagnostic, qasm3_emit_error_to_diagnostic,
};

/// Executes `qasmkit normalize` on a single root OpenQASM 2/3 input without touching includes.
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

    let lang = args.lang.resolve(&loaded.source);
    let mut wrote_stderr = false;

    let emitted = match lang {
        ResolvedLanguage::Qasm2 => {
            let parse_opts = args.preset.build_parse_options();
            let parsed = parse_in_source(root, &loaded.source, &parse_opts);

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
            match emit_program(&parsed.program, &emit_opts) {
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
            }
        }
        ResolvedLanguage::Qasm3 => {
            let parse_opts = qasm3::ParseOptions {
                require_header: matches!(args.preset, CompatPreset::Strict),
                max_bytes: ctx.limits.max_root_bytes,
                ..Default::default()
            };
            let parsed = qasm3::parse_in_source(&loaded.source, root, &parse_opts);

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

            if parsed.failed {
                let status = classify_frontend_diagnostics(&parsed.diagnostics);
                return if status == ExitStatus::Ok {
                    ExitStatus::Processing
                } else {
                    status
                };
            }

            let emit_opts = qasm3::EmitOptions {
                max_bytes: ctx.limits.max_output_bytes,
                ..Default::default()
            };
            match qasm3::emit_program_with_options(&parsed.program, &emit_opts) {
                Ok(text) => text,
                Err(err) => {
                    let diags = [qasm3_emit_error_to_diagnostic(&err, &sources)];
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
                    return classify_qasm3_emit_error(&err);
                }
            }
        }
    };

    if args.check {
        if emitted == loaded.source {
            return ExitStatus::Ok;
        }
        if !args.quiet {
            if wrote_stderr && write_stderr(ctx.stderr, "\n").is_err() {
                return ExitStatus::Io;
            }
            let msg = render_plain_error(
                &format!("`{}` is not normalized", loaded.display_name),
                use_color,
            );
            if write_stderr(ctx.stderr, &msg).is_err() {
                return ExitStatus::Io;
            }
        }
        return ExitStatus::Processing;
    }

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
