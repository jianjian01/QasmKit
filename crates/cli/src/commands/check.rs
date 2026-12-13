//! Implementation of `qasmkit check`.

use qasmkit_common::{Diagnostic, SourceMap};

use crate::args::CheckArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::json::JsonResultsBuffer;
use crate::output::{
    OutputFormat, diagnostic_render_options, render_diagnostics_bounded, render_plain_error,
    write_stderr,
};
use crate::pipeline::{analyze_input, classify_analysis};

/// Executes `qasmkit check` sequentially over all requested inputs.
pub fn execute(args: &CheckArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    match args.format {
        OutputFormat::Text => execute_text(args, ctx),
        OutputFormat::Json => execute_json(args, ctx),
    }
}

fn execute_text(args: &CheckArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let analyze_opts = args
        .common
        .frontend
        .build_analyze_options(ctx.limits.max_resolved_bytes);

    let mut overall_status = ExitStatus::Ok;
    let mut wrote_any_stderr = false;
    let mut remaining_stderr_bytes = ctx.limits.max_output_bytes;

    for spec in &args.inputs {
        let loaded = match load_input(spec, ctx.stdin, ctx.limits.max_root_bytes) {
            Ok(input) => input,
            Err(err) => {
                let msg = render_plain_error(&err.to_string(), use_color);
                if let Err(status) = write_stderr_chunk(
                    ctx.stderr,
                    &msg,
                    &mut wrote_any_stderr,
                    &mut remaining_stderr_bytes,
                    use_color,
                ) {
                    return status;
                }
                overall_status = overall_status.combine(err.exit_status());
                continue;
            }
        };

        let analyzed = analyze_input(&loaded, &search_dirs, &analyze_opts);
        let file_status = classify_analysis(&analyzed, args.deny_warnings);

        if !analyzed.output.diagnostics().is_empty() {
            let sep_len = usize::from(wrote_any_stderr);
            let Some(available) = remaining_stderr_bytes.checked_sub(sep_len) else {
                let err_msg = render_plain_error(
                    &format!(
                        "diagnostic output exceeds limit of {} bytes",
                        ctx.limits.max_output_bytes
                    ),
                    use_color,
                );
                let _ = write_stderr(ctx.stderr, &err_msg);
                return ExitStatus::ResourceLimit;
            };
            let rendered = match render_diagnostics_bounded(
                analyzed.output.diagnostics(),
                analyzed.output.sources(),
                &render_opts,
                available,
            ) {
                Ok(text) => text,
                Err(budget_err) => {
                    let err_msg = render_plain_error(&budget_err.to_string(), use_color);
                    let _ = write_stderr(ctx.stderr, &err_msg);
                    return ExitStatus::ResourceLimit;
                }
            };
            if let Err(status) = write_stderr_chunk(
                ctx.stderr,
                &rendered,
                &mut wrote_any_stderr,
                &mut remaining_stderr_bytes,
                use_color,
            ) {
                return status;
            }
        }

        overall_status = overall_status.combine(file_status);
        // `analyzed` and `loaded` drop here before loading the next file.
    }

    overall_status
}

fn execute_json(args: &CheckArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    let use_color = args
        .common
        .color
        .resolve(ctx.stderr_is_terminal, ctx.no_color);

    let mut json_buf = match JsonResultsBuffer::new("check", ctx.limits.max_output_bytes) {
        Ok(buf) => buf,
        Err(budget_err) => {
            let msg = render_plain_error(&budget_err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::ResourceLimit;
        }
    };

    let empty_sources = SourceMap::new();
    let search_dirs = match resolve_include_dirs(&args.common.frontend.include_dirs) {
        Ok(dirs) => dirs,
        Err(err) => {
            let diags = [Diagnostic::error(err.to_string())];
            for spec in &args.inputs {
                if let Err(budget_err) =
                    json_buf.push_item(&spec.display_name(), false, &diags, &empty_sources, |w| {
                        w.write_null()
                    })
                {
                    let msg = render_plain_error(&budget_err.to_string(), use_color);
                    let _ = write_stderr(ctx.stderr, &msg);
                    return ExitStatus::ResourceLimit;
                }
            }
            return match json_buf.write_to_stdout(ctx.stdout, ctx.stderr) {
                Ok(ExitStatus::Ok) => ExitStatus::Io,
                Ok(write_err) => write_err,
                Err(budget_err) => {
                    let msg = render_plain_error(&budget_err.to_string(), use_color);
                    let _ = write_stderr(ctx.stderr, &msg);
                    ExitStatus::ResourceLimit
                }
            };
        }
    };

    let analyze_opts = args
        .common
        .frontend
        .build_analyze_options(ctx.limits.max_resolved_bytes);

    let mut overall_status = ExitStatus::Ok;
    for spec in &args.inputs {
        let loaded = match load_input(spec, ctx.stdin, ctx.limits.max_root_bytes) {
            Ok(input) => input,
            Err(err) => {
                let diags = [Diagnostic::error(err.to_string())];
                if let Err(budget_err) =
                    json_buf.push_item(&spec.display_name(), false, &diags, &empty_sources, |w| {
                        w.write_null()
                    })
                {
                    let msg = render_plain_error(&budget_err.to_string(), use_color);
                    let _ = write_stderr(ctx.stderr, &msg);
                    return ExitStatus::ResourceLimit;
                }
                overall_status = overall_status.combine(err.exit_status());
                continue;
            }
        };

        let analyzed = analyze_input(&loaded, &search_dirs, &analyze_opts);
        let file_status = classify_analysis(&analyzed, args.deny_warnings);
        let item_ok = file_status == ExitStatus::Ok;

        if let Err(budget_err) = json_buf.push_item(
            &analyzed.display_name,
            item_ok,
            analyzed.output.diagnostics(),
            analyzed.output.sources(),
            |w| w.write_null(),
        ) {
            let msg = render_plain_error(&budget_err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            return ExitStatus::ResourceLimit;
        }

        overall_status = overall_status.combine(file_status);
        // `analyzed` and `loaded` drop here before loading the next file.
    }

    match json_buf.write_to_stdout(ctx.stdout, ctx.stderr) {
        Ok(ExitStatus::Ok) => overall_status,
        Ok(write_err) => write_err,
        Err(budget_err) => {
            let msg = render_plain_error(&budget_err.to_string(), use_color);
            let _ = write_stderr(ctx.stderr, &msg);
            ExitStatus::ResourceLimit
        }
    }
}

fn write_stderr_chunk(
    stderr: &mut dyn std::io::Write,
    chunk: &str,
    wrote_any: &mut bool,
    remaining_bytes: &mut usize,
    use_color: bool,
) -> Result<(), ExitStatus> {
    let sep = if *wrote_any { "\n" } else { "" };
    let Some(needed) = sep.len().checked_add(chunk.len()) else {
        let msg = render_plain_error("diagnostic output exceeds byte limit", use_color);
        let _ = write_stderr(stderr, &msg);
        return Err(ExitStatus::ResourceLimit);
    };
    let Some(next_remaining) = remaining_bytes.checked_sub(needed) else {
        let msg = render_plain_error("diagnostic output exceeds byte limit", use_color);
        let _ = write_stderr(stderr, &msg);
        return Err(ExitStatus::ResourceLimit);
    };
    if !sep.is_empty() && write_stderr(stderr, sep).is_err() {
        return Err(ExitStatus::Io);
    }
    if write_stderr(stderr, chunk).is_err() {
        return Err(ExitStatus::Io);
    }
    *wrote_any = true;
    *remaining_bytes = next_remaining;
    Ok(())
}
