//! Implementation of `qasmkit stats`.

use std::fmt::Write as _;
use std::path::Path;

use qasmkit_common::{Diagnostic, SourceMap};
use qasmkit_ir::{
    CircuitStats, DepthEstimate, GateDefKind, IrProfile, StatsOptions, VerifiedIr, analyze_stats,
};

use crate::args::StatsArgs;
use crate::commands::RunContext;
use crate::error::ExitStatus;
use crate::include::resolve_include_dirs;
use crate::input::load_input;
use crate::json::{JsonWriter, encode_single_result};
use crate::output::{
    BoundedString, OutputBudgetError, OutputFormat, diagnostic_render_options,
    emit_stage_diagnostics, render_plain_error, write_command_output, write_stderr, write_stdout,
};
use crate::pipeline::{
    StatsMode, analyze_input, classify_analysis, classify_inline_error, classify_stats_error,
    classify_to_ir_error, lower_to_ir, run_inline_gates,
};

/// Gate category reported in `stats` gate count entries.
///
/// Variant order matches lexicographical `(kind, name)` ordering (`composite < opaque < standard`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GateCountKind {
    /// User-defined composite gate declaration.
    Composite,
    /// Opaque (black-box) gate declaration.
    Opaque,
    /// Built-in IR [`qasmkit_ir::StandardGate`] (including `gphase` when present).
    Standard,
}

impl GateCountKind {
    /// Canonical lowercase name used in text and JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Composite => "composite",
            Self::Opaque => "opaque",
            Self::Standard => "standard",
        }
    }
}

/// One aggregated gate count entry in a [`StatsReport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateCountEntry {
    /// Gate classification (`standard`, `composite`, or `opaque`).
    pub kind: GateCountKind,
    /// Canonical standard gate name or declared user/opaque gate identifier.
    pub name: String,
    /// Reachable syntactic call count.
    pub count: usize,
}

/// Structured statistics summary shared across text rendering and JSON output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsReport {
    /// User-facing input display name.
    pub input: String,
    /// Active counting mode (`calls`, `inline`, or `u_cx`).
    pub mode: StatsMode,
    /// Coarse IR execution profile.
    pub profile: IrProfile,
    /// Total declared logical qubits.
    pub num_qubits: u32,
    /// Total declared classical bits.
    pub num_clbits: u64,
    /// Number of declared quantum registers.
    pub num_qregs: usize,
    /// Number of declared classical variables/registers.
    pub num_vars: usize,
    /// Total reachable operations (including `gphase`, `barrier`, and `if`).
    pub total_ops: usize,
    /// Reachable gate calls acting on 1 qubit (`controls + targets == 1`).
    pub single_qubit_gates: usize,
    /// Reachable gate calls acting on 2 qubits (`controls + targets == 2`).
    pub two_qubit_gates: usize,
    /// Reachable gate calls acting on 3 or more qubits (`controls + targets >= 3`).
    pub multi_qubit_gates: usize,
    /// Reachable `measure` operations.
    pub measure_count: usize,
    /// Reachable `reset` operations.
    pub reset_count: usize,
    /// Reachable `barrier` operations.
    pub barrier_count: usize,
    /// Reachable control-flow (`if`) operations.
    pub control_flow_ops: usize,
    /// Reachable gate counts sorted by `(kind, name)`.
    pub gate_counts: Vec<GateCountEntry>,
    /// Logical quantum depth estimate (`Exact(n)` or `Dynamic`).
    pub depth: DepthEstimate,
}

impl StatsReport {
    /// Builds a deterministic [`StatsReport`] from verified IR and its [`CircuitStats`].
    pub fn from_circuit(
        input: String,
        mode: StatsMode,
        ir: &VerifiedIr,
        stats: &CircuitStats,
    ) -> Self {
        let mut gate_counts =
            Vec::with_capacity(stats.standard_gate_counts.len() + stats.user_gate_counts.len());

        for &(gate, count) in &stats.standard_gate_counts {
            gate_counts.push(GateCountEntry {
                kind: GateCountKind::Standard,
                name: gate.canonical_name().to_owned(),
                count,
            });
        }

        for &(gate_id, count) in &stats.user_gate_counts {
            if let Some(def) = ir.gate(gate_id) {
                let kind = match def.kind {
                    GateDefKind::Composite { .. } => GateCountKind::Composite,
                    GateDefKind::Opaque => GateCountKind::Opaque,
                    _ => GateCountKind::Opaque,
                };
                gate_counts.push(GateCountEntry {
                    kind,
                    name: def.name.clone(),
                    count,
                });
            }
        }

        gate_counts.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));

        Self {
            input,
            mode,
            profile: stats.profile,
            num_qubits: stats.num_qubits,
            num_clbits: stats.num_clbits,
            num_qregs: stats.num_qregs,
            num_vars: stats.num_vars,
            total_ops: stats.total_ops,
            single_qubit_gates: stats.single_qubit_gates,
            two_qubit_gates: stats.two_qubit_gates,
            multi_qubit_gates: stats.multi_qubit_gates,
            measure_count: stats.measure_count,
            reset_count: stats.reset_count,
            barrier_count: stats.barrier_count,
            control_flow_ops: stats.control_flow_ops,
            gate_counts,
            depth: stats.depth,
        }
    }

    /// Formats this report as plain UTF-8 text (no ANSI escapes) within `max_bytes`.
    pub fn format_text_bounded(&self, max_bytes: usize) -> Result<String, OutputBudgetError> {
        let mut out = BoundedString::new(max_bytes);
        let depth_str = match self.depth {
            DepthEstimate::Exact(layers) => layers.to_string(),
            DepthEstimate::Dynamic => "dynamic".to_owned(),
        };

        let _ = writeln!(out, "input: {}", self.input);
        let _ = writeln!(out, "mode: {}", self.mode.as_str());
        let _ = writeln!(out, "profile: {}", profile_name(self.profile));
        let _ = writeln!(
            out,
            "qubits: {} (qregs: {})",
            self.num_qubits, self.num_qregs
        );
        let _ = writeln!(out, "clbits: {} (vars: {})", self.num_clbits, self.num_vars);
        let _ = writeln!(out, "depth: {depth_str}");
        let _ = writeln!(out, "total_ops: {}", self.total_ops);
        let _ = writeln!(out, "gates:");
        let _ = writeln!(out, "  single_qubit: {}", self.single_qubit_gates);
        let _ = writeln!(out, "  two_qubit: {}", self.two_qubit_gates);
        let _ = writeln!(out, "  multi_qubit: {}", self.multi_qubit_gates);
        let _ = writeln!(out, "operations:");
        let _ = writeln!(out, "  measure: {}", self.measure_count);
        let _ = writeln!(out, "  reset: {}", self.reset_count);
        let _ = writeln!(out, "  barrier: {}", self.barrier_count);
        let _ = writeln!(out, "  control_flow: {}", self.control_flow_ops);

        if self.gate_counts.is_empty() {
            let _ = writeln!(out, "gate_counts: none");
        } else {
            let _ = writeln!(out, "gate_counts:");
            for entry in &self.gate_counts {
                let _ = writeln!(
                    out,
                    "  {} {}: {}",
                    entry.kind.as_str(),
                    entry.name,
                    entry.count
                );
            }
        }

        out.into_string()
    }

    /// Serializes the `stats.data` JSON v1 object into `w`.
    pub fn write_json_data(&self, w: &mut JsonWriter) -> Result<(), OutputBudgetError> {
        w.write_object(|w| {
            let mut first = true;
            w.write_key(&mut first, "mode")?;
            w.write_str(self.mode.as_str())?;

            w.write_key(&mut first, "profile")?;
            w.write_str(profile_name(self.profile))?;

            w.write_key(&mut first, "num_qubits")?;
            w.write_u32(self.num_qubits)?;

            w.write_key(&mut first, "num_clbits")?;
            w.write_u64(self.num_clbits)?;

            w.write_key(&mut first, "num_qregs")?;
            w.write_usize(self.num_qregs)?;

            w.write_key(&mut first, "num_vars")?;
            w.write_usize(self.num_vars)?;

            w.write_key(&mut first, "total_ops")?;
            w.write_usize(self.total_ops)?;

            w.write_key(&mut first, "single_qubit_gates")?;
            w.write_usize(self.single_qubit_gates)?;

            w.write_key(&mut first, "two_qubit_gates")?;
            w.write_usize(self.two_qubit_gates)?;

            w.write_key(&mut first, "multi_qubit_gates")?;
            w.write_usize(self.multi_qubit_gates)?;

            w.write_key(&mut first, "measure_count")?;
            w.write_usize(self.measure_count)?;

            w.write_key(&mut first, "reset_count")?;
            w.write_usize(self.reset_count)?;

            w.write_key(&mut first, "barrier_count")?;
            w.write_usize(self.barrier_count)?;

            w.write_key(&mut first, "control_flow_ops")?;
            w.write_usize(self.control_flow_ops)?;

            w.write_key(&mut first, "gate_counts")?;
            w.write_array(|w| {
                for (i, entry) in self.gate_counts.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_object(|w| {
                        let mut gf = true;
                        w.write_key(&mut gf, "kind")?;
                        w.write_str(entry.kind.as_str())?;

                        w.write_key(&mut gf, "name")?;
                        w.write_str(&entry.name)?;

                        w.write_key(&mut gf, "count")?;
                        w.write_usize(entry.count)
                    })?;
                }
                Ok(())
            })?;

            w.write_key(&mut first, "depth")?;
            w.write_object(|w| {
                let mut df = true;
                match self.depth {
                    DepthEstimate::Exact(layers) => {
                        w.write_key(&mut df, "kind")?;
                        w.write_str("exact")?;
                        w.write_key(&mut df, "value")?;
                        w.write_u64(layers)
                    }
                    DepthEstimate::Dynamic => {
                        w.write_key(&mut df, "kind")?;
                        w.write_str("dynamic")?;
                        w.write_key(&mut df, "value")?;
                        w.write_null()
                    }
                }
            })
        })
    }
}

/// Maps [`IrProfile`] to its explicit lowercase snake_case name.
pub const fn profile_name(profile: IrProfile) -> &'static str {
    match profile {
        IrProfile::PureUnitary => "pure_unitary",
        IrProfile::Static => "static",
        IrProfile::DynamicFeedback => "dynamic_feedback",
        IrProfile::FullHybrid => "full_hybrid",
    }
}

/// Executes `qasmkit stats` for one input.
pub fn execute(args: &StatsArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    match args.format {
        OutputFormat::Text => execute_text(args, ctx),
        OutputFormat::Json => execute_json(args, ctx),
    }
}

fn execute_text(args: &StatsArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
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

    let target_ir = match args.mode.inline_mode() {
        None => ir,
        Some(inline_mode) => match run_inline_gates(&ir, inline_mode, &ctx.limits) {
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
        },
    };

    let stats = match analyze_stats(&target_ir, &StatsOptions::default()) {
        Ok(stats) => stats,
        Err(err) => {
            let diags = [err.to_diagnostic()];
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
            return classify_stats_error(&err);
        }
    };

    let report = StatsReport::from_circuit(analyzed.display_name, args.mode, &target_ir, &stats);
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

fn execute_json(args: &StatsArgs, ctx: &mut RunContext<'_>) -> ExitStatus {
    let use_color = args
        .common
        .color
        .resolve(ctx.stderr_is_terminal, ctx.no_color);
    let empty_sources = SourceMap::new();

    let search_dirs = match resolve_include_dirs(&args.common.frontend.include_dirs) {
        Ok(dirs) => dirs,
        Err(err) => {
            let diags = [Diagnostic::error(err.to_string())];
            return emit_stats_json(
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
            return emit_stats_json(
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
        return emit_stats_json(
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
            return emit_stats_json(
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

    let target_ir = match args.mode.inline_mode() {
        None => ir,
        Some(inline_mode) => match run_inline_gates(&ir, inline_mode, &ctx.limits) {
            Ok(inlined) => inlined,
            Err(err) => {
                let mut diags = analyzed.output.diagnostics().to_vec();
                let stage_diags = err.to_diagnostics();
                if stage_diags.is_empty() {
                    diags.push(Diagnostic::error(err.to_string()));
                } else {
                    diags.extend(stage_diags);
                }
                return emit_stats_json(
                    args,
                    ctx,
                    &analyzed.display_name,
                    loaded.canonical_path.as_deref(),
                    &diags,
                    analyzed.output.sources(),
                    None,
                    classify_inline_error(&err),
                    use_color,
                );
            }
        },
    };

    let stats = match analyze_stats(&target_ir, &StatsOptions::default()) {
        Ok(stats) => stats,
        Err(err) => {
            let mut diags = analyzed.output.diagnostics().to_vec();
            diags.push(err.to_diagnostic());
            return emit_stats_json(
                args,
                ctx,
                &analyzed.display_name,
                loaded.canonical_path.as_deref(),
                &diags,
                analyzed.output.sources(),
                None,
                classify_stats_error(&err),
                use_color,
            );
        }
    };

    let report =
        StatsReport::from_circuit(analyzed.display_name.clone(), args.mode, &target_ir, &stats);
    emit_stats_json(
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
fn emit_stats_json(
    args: &StatsArgs,
    ctx: &mut RunContext<'_>,
    input: &str,
    input_canonical: Option<&Path>,
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    report: Option<&StatsReport>,
    status: ExitStatus,
    use_color: bool,
) -> ExitStatus {
    let ok = report.is_some();
    let encoded = match encode_single_result(
        "stats",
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
    use qasmkit_common::NoopIncludeResolver;
    use qasmkit_qasm2::{AnalyzeOptions, analyze_with_root_id};

    #[test]
    fn stats_report_matches_circuit_stats_item_for_item_including_gphase_and_multi_qubit() {
        // `rx(pi/2)` from embedded qelib1 carries no extra gphase, while `cu1` or `rz` / `ccx`
        // exercise standard, composite, opaque, multi-qubit, barrier, reset, and gphase handling.
        let src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
opaque my_opaque(theta) a, b;
gate my_pair a, b { h a; cx a, b; }
qreg q[3];
creg c[3];
h q[0];
ccx q[0], q[1], q[2];
my_pair q[0], q[1];
my_opaque(pi/2) q[1], q[2];
barrier q;
reset q[2];
measure q -> c;
";
        let out = analyze_with_root_id(
            "test.qasm",
            "test.qasm",
            src,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict(),
        );
        let verified = out.verified().expect("valid circuit");
        let ir = lower_to_ir(verified).expect("lower to ir");
        let raw = analyze_stats(&ir, &StatsOptions::default()).expect("analyze_stats");
        let report = StatsReport::from_circuit("test.qasm".to_owned(), StatsMode::Calls, &ir, &raw);

        assert_eq!(report.mode, StatsMode::Calls);
        assert_eq!(report.profile, raw.profile);
        assert_eq!(report.num_qubits, raw.num_qubits);
        assert_eq!(report.num_clbits, raw.num_clbits);
        assert_eq!(report.num_qregs, raw.num_qregs);
        assert_eq!(report.num_vars, raw.num_vars);
        assert_eq!(report.total_ops, raw.total_ops);
        assert_eq!(report.single_qubit_gates, raw.single_qubit_gates);
        assert_eq!(report.two_qubit_gates, raw.two_qubit_gates);
        assert_eq!(report.multi_qubit_gates, raw.multi_qubit_gates);
        assert_eq!(report.measure_count, raw.measure_count);
        assert_eq!(report.reset_count, raw.reset_count);
        assert_eq!(report.barrier_count, raw.barrier_count);
        assert_eq!(report.control_flow_ops, raw.control_flow_ops);
        assert_eq!(report.depth, raw.depth);

        // Verify deterministic `(kind, name)` sorting: composite < opaque < standard.
        assert_eq!(
            report.gate_counts,
            vec![
                GateCountEntry {
                    kind: GateCountKind::Composite,
                    name: "my_pair".to_owned(),
                    count: 1,
                },
                GateCountEntry {
                    kind: GateCountKind::Opaque,
                    name: "my_opaque".to_owned(),
                    count: 1,
                },
                GateCountEntry {
                    kind: GateCountKind::Standard,
                    name: "ccx".to_owned(),
                    count: 1,
                },
                GateCountEntry {
                    kind: GateCountKind::Standard,
                    name: "h".to_owned(),
                    count: 1,
                },
            ]
        );
        assert_eq!(report.multi_qubit_gates, 1);

        // Also test explicit `gphase` recognition (`rz` in Spec qelib1 emits `rz` + `gphase`).
        let rz_src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
rz(pi/2) q[0];
";
        let rz_out = analyze_with_root_id(
            "rz.qasm",
            "rz.qasm",
            rz_src,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict(),
        );
        let rz_ir = lower_to_ir(rz_out.verified().unwrap()).unwrap();
        let rz_raw = analyze_stats(&rz_ir, &StatsOptions::default()).unwrap();
        let rz_report =
            StatsReport::from_circuit("rz.qasm".to_owned(), StatsMode::Calls, &rz_ir, &rz_raw);
        assert_eq!(rz_report.single_qubit_gates, 1);
        assert_eq!(rz_report.two_qubit_gates, 0);
        assert_eq!(rz_report.multi_qubit_gates, 0);
        // `rz` from qelib1 lowers to `StandardGate::Rz` + `StandardGate::GPhase`; gphase is
        // excluded from width buckets and included in `gate_counts` and `total_ops`.
        assert!(rz_report.gate_counts.contains(&GateCountEntry {
            kind: GateCountKind::Standard,
            name: "gphase".to_owned(),
            count: 1,
        }));
        assert!(rz_report.gate_counts.contains(&GateCountEntry {
            kind: GateCountKind::Standard,
            name: "rz".to_owned(),
            count: 1,
        }));
        assert_eq!(rz_report.total_ops, 2);
    }
}
