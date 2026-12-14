//! Command-line executable entry point for `qasmkit`.

#![forbid(unsafe_code)]

mod args;
mod commands;
mod error;
mod fs;
mod include;
mod input;
mod json;
mod output;
mod pipeline;

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use crate::args::{Command, USAGE, parse_args, subcommand_help, top_level_help, version_line};
use crate::commands::RunContext;
use crate::error::{ExitStatus, UsageError, write_all_flushed};
use crate::output::write_stdout;
use crate::pipeline::RuntimeLimits;

fn main() -> ExitCode {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    let stderr_is_terminal = io::stderr().is_terminal();
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());

    let mut ctx = RunContext {
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
        stderr_is_terminal,
        no_color,
        limits: RuntimeLimits::default(),
    };
    run(std::env::args_os().skip(1), &mut ctx).as_exit_code()
}

/// Testable CLI entry point with injectable arguments, streams, and resource budgets.
fn run<I>(args: I, ctx: &mut RunContext<'_>) -> ExitStatus
where
    I: IntoIterator<Item = OsString>,
{
    let command = match parse_args(args) {
        Ok(cmd) => cmd,
        Err(err) => {
            report_usage_error(&err, ctx.stderr);
            return ExitStatus::Usage;
        }
    };

    match command {
        Command::Help(None) => {
            let text = top_level_help();
            write_stdout(ctx.stdout, ctx.stderr, &text)
        }
        Command::Help(Some(topic)) => {
            let text = subcommand_help(topic);
            write_stdout(ctx.stdout, ctx.stderr, &text)
        }
        Command::Version => {
            let text = version_line();
            write_stdout(ctx.stdout, ctx.stderr, &text)
        }
        Command::Check(check_args) => commands::check::execute(&check_args, ctx),
        Command::Stats(stats_args) => commands::stats::execute(&stats_args, ctx),
        Command::Sample(sample_args) => commands::sample::execute(&sample_args, ctx),
        Command::Statevector(sv_args) => commands::statevector::execute(&sv_args, ctx),
        Command::Expect(expect_args) => commands::expect::execute(&expect_args, ctx),
        Command::Normalize(normalize_args) => commands::normalize::execute(&normalize_args, ctx),
        Command::Expand(expand_args) => commands::expand::execute(&expand_args, ctx),
        Command::Decompose(decompose_args) => commands::decompose::execute(&decompose_args, ctx),
        Command::Convert(convert_args) => commands::convert::execute(&convert_args, ctx),
    }
}

fn report_usage_error(err: &UsageError, stderr: &mut dyn Write) {
    let msg = match err {
        UsageError::MissingCommand => {
            format!("error: {err}\n\n{USAGE}\n\nRun `qasmkit --help` for more information.\n")
        }
        UsageError::Message(_) => {
            format!("error: {err}\n\nRun `qasmkit --help` for usage.\n")
        }
    };
    let _ = write_all_flushed(stderr, &msg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let seq = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "qasmkit-cli-unit-{tag}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create unit temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct FailingWriter {
        kind: io::ErrorKind,
    }

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(self.kind, "simulated write failure"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(self.kind, "simulated flush failure"))
        }
    }

    fn run_mem(
        args: &[&str],
        stdin_bytes: &[u8],
        stderr_is_terminal: bool,
        no_color: bool,
        limits: RuntimeLimits,
    ) -> (ExitStatus, String, String) {
        let mut stdin = Cursor::new(stdin_bytes);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal,
            no_color,
            limits,
        };
        let status = run(args.iter().map(OsString::from), &mut ctx);
        (
            status,
            String::from_utf8(stdout).expect("utf-8 stdout"),
            String::from_utf8(stderr).expect("utf-8 stderr"),
        )
    }

    #[test]
    fn ergonomic_subcommands_convert_statevector_expect_and_normalize_check() {
        let bell_q2 =
            "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh q[0];\ncx q[0], q[1];\n";

        // convert qasm2 -> qasm3
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut bell_q2.as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal: false,
            no_color: true,
            limits: Default::default(),
        };
        assert_eq!(
            run(
                ["convert", "--to", "qasm3", "-"]
                    .into_iter()
                    .map(Into::into),
                &mut ctx
            ),
            ExitStatus::Ok
        );
        let q3_text = String::from_utf8(stdout).unwrap();
        assert!(q3_text.starts_with("OPENQASM 3.0;"));

        // statevector --probabilities --format json
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut bell_q2.as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal: false,
            no_color: true,
            limits: Default::default(),
        };
        assert_eq!(
            run(
                ["statevector", "--probabilities", "--format", "json", "-"]
                    .into_iter()
                    .map(Into::into),
                &mut ctx,
            ),
            ExitStatus::Ok
        );
        let sv_json = String::from_utf8(stdout).unwrap();
        assert!(sv_json.contains("\"probabilities\""));

        // expect --pauli "Z0 Z1" with --assume-zeroed on QASM 3 without reset
        let bell_q3 =
            "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n";
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut bell_q3.as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal: false,
            no_color: true,
            limits: Default::default(),
        };
        assert_eq!(
            run(
                ["expect", "--assume-zeroed", "--pauli", "Z0 Z1", "-"]
                    .into_iter()
                    .map(Into::into),
                &mut ctx,
            ),
            ExitStatus::Ok
        );
        let exp_text = String::from_utf8(stdout).unwrap();
        assert!(exp_text.contains("expectation: 1.000000000000"));

        // fmt --check fails on non-normalized input and succeeds on normalized input
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut "qreg q[1];".as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal: false,
            no_color: true,
            limits: Default::default(),
        };
        assert_eq!(
            run(
                ["fmt", "--check", "-"].into_iter().map(Into::into),
                &mut ctx
            ),
            ExitStatus::Processing
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut "OPENQASM 2.0;\nqreg q[1];\n".as_bytes(),
            stdout: &mut stdout,
            stderr: &mut stderr,
            stderr_is_terminal: false,
            no_color: true,
            limits: Default::default(),
        };
        assert_eq!(
            run(
                ["fmt", "--check", "-"].into_iter().map(Into::into),
                &mut ctx
            ),
            ExitStatus::Ok
        );
    }

    #[test]
    fn writes_help_and_version_to_stdout() {
        let (status, out, err) = run_mem(&["--help"], b"", false, false, RuntimeLimits::default());
        assert_eq!(status, ExitStatus::Ok);
        assert!(err.is_empty());
        assert!(out.contains("Usage:"));
        assert!(out.contains("check"));
        assert!(out.contains("stats"));
        assert!(out.contains("sample"));
        assert!(out.contains("normalize"));
        assert!(out.contains("expand"));
        assert!(out.contains("decompose"));
        assert!(out.contains("-h, --help"));
        assert!(out.contains("-V, --version"));

        let (status, out, err) =
            run_mem(&["--version"], b"", false, false, RuntimeLimits::default());
        assert_eq!(status, ExitStatus::Ok);
        assert!(err.is_empty());
        assert_eq!(out, format!("qasmkit {}\n", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn broken_pipe_and_write_error_do_not_panic() {
        let mut stdin = Cursor::new(b"");
        let mut out = FailingWriter {
            kind: io::ErrorKind::BrokenPipe,
        };
        let mut err = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut stdin,
            stdout: &mut out,
            stderr: &mut err,
            stderr_is_terminal: false,
            no_color: false,
            limits: RuntimeLimits::default(),
        };
        let status = run([OsString::from("--help")], &mut ctx);
        assert_eq!(status, ExitStatus::Io);
        assert!(!err.is_empty());

        let mut stdin = Cursor::new(b"");
        let mut out = FailingWriter {
            kind: io::ErrorKind::WriteZero,
        };
        let mut err = Vec::new();
        let mut ctx = RunContext {
            stdin: &mut stdin,
            stdout: &mut out,
            stderr: &mut err,
            stderr_is_terminal: false,
            no_color: false,
            limits: RuntimeLimits::default(),
        };
        let status = run([OsString::from("--version")], &mut ctx);
        assert_eq!(status, ExitStatus::Io);
        let stderr_text = String::from_utf8(err).expect("utf-8 stderr");
        assert!(stderr_text.contains("failed to write stdout"));
    }

    #[test]
    fn usage_error_survives_broken_stderr() {
        let mut stdin = Cursor::new(b"");
        let mut out = Vec::new();
        let mut err = FailingWriter {
            kind: io::ErrorKind::BrokenPipe,
        };
        let mut ctx = RunContext {
            stdin: &mut stdin,
            stdout: &mut out,
            stderr: &mut err,
            stderr_is_terminal: false,
            no_color: false,
            limits: RuntimeLimits::default(),
        };
        let status = run(std::iter::empty::<OsString>(), &mut ctx);
        assert_eq!(status, ExitStatus::Usage);
        assert!(out.is_empty());
    }

    #[test]
    fn root_and_include_and_output_budgets_return_exit_4_at_exact_boundary() {
        let valid_src = "OPENQASM 2.0;\nqreg q[1];\n";
        let exact_limits = RuntimeLimits {
            max_root_bytes: valid_src.len(),
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["check", "-"],
            valid_src.as_bytes(),
            false,
            false,
            exact_limits,
        );
        assert_eq!(status, ExitStatus::Ok, "{err}");
        assert!(out.is_empty());
        assert!(err.is_empty());

        let over_limits = RuntimeLimits {
            max_root_bytes: valid_src.len() - 1,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["check", "-"],
            valid_src.as_bytes(),
            false,
            false,
            over_limits,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("exceeds root input limit"), "{err}");

        // Disk resolver byte budget returns exit 4 via independent budget flag.
        let dir = TempDir::new("inc-budget");
        let inc_body = "gate my_x a { U(pi, 0, pi) a; }\n";
        fs::write(dir.path.join("inc.inc"), inc_body).unwrap();
        let main_path = dir.path.join("main.qasm");
        fs::write(
            &main_path,
            "OPENQASM 2.0;\ninclude \"inc.inc\";\nqreg q[1];\nmy_x q[0];\n",
        )
        .unwrap();

        let exact_inc = RuntimeLimits {
            max_resolved_bytes: inc_body.len(),
            ..RuntimeLimits::default()
        };
        let (status, _, err) = run_mem(
            &["check", main_path.to_str().unwrap()],
            b"",
            false,
            false,
            exact_inc,
        );
        assert_eq!(status, ExitStatus::Ok, "{err}");

        let over_inc = RuntimeLimits {
            max_resolved_bytes: inc_body.len() - 1,
            ..RuntimeLimits::default()
        };
        let (status, _, err) = run_mem(
            &["check", main_path.to_str().unwrap()],
            b"",
            false,
            false,
            over_inc,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(err.contains("exceeds include byte budget"), "{err}");

        fs::write(dir.path.join("bad.inc"), [0x61, 0xff]).unwrap();
        fs::write(
            &main_path,
            r#"OPENQASM 2.0; include "bad.inc"; include "bad.inc";"#,
        )
        .unwrap();
        let (status, _, err) = run_mem(
            &["check", main_path.to_str().unwrap()],
            b"",
            false,
            false,
            RuntimeLimits {
                max_resolved_bytes: 2,
                ..RuntimeLimits::default()
            },
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert_eq!(err.matches("not valid UTF-8").count(), 1, "{err}");
        assert!(err.contains("exceeds include byte budget"), "{err}");

        // Output byte budget on `stats` returns exit 4 without writing truncated stdout.
        let tiny_out = RuntimeLimits {
            max_output_bytes: 16,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["stats", "-"],
            valid_src.as_bytes(),
            false,
            false,
            tiny_out,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty(), "must not emit truncated output: {out}");
        assert!(err.contains("exceeds limit of 16 bytes"), "{err}");
    }

    #[test]
    fn color_auto_uses_tty_and_no_color_and_quiet_hides_summary() {
        let bad_src = "OPENQASM 2.0;\nqreg q[1];\nh q[0];\n";

        let (status, _, err_tty) = run_mem(
            &["check", "-"],
            bad_src.as_bytes(),
            true,
            false,
            RuntimeLimits::default(),
        );
        assert_eq!(status, ExitStatus::Processing);
        assert!(err_tty.contains('\x1b'), "expected ANSI on TTY: {err_tty}");
        assert!(err_tty.contains("1 error emitted"), "{err_tty}");

        let (status, _, err_no_color) = run_mem(
            &["check", "-"],
            bad_src.as_bytes(),
            true,
            true,
            RuntimeLimits::default(),
        );
        assert_eq!(status, ExitStatus::Processing);
        assert!(
            !err_no_color.contains('\x1b'),
            "NO_COLOR must disable ANSI: {err_no_color}"
        );

        let (status, _, err_quiet) = run_mem(
            &["check", "--quiet", "-"],
            bad_src.as_bytes(),
            false,
            false,
            RuntimeLimits::default(),
        );
        assert_eq!(status, ExitStatus::Processing);
        assert!(err_quiet.contains("Q2S003"), "{err_quiet}");
        assert!(
            !err_quiet.contains("error emitted"),
            "quiet must hide summary line: {err_quiet}"
        );
    }

    #[test]
    fn emit_and_sample_resource_budgets_return_exit_4_without_creating_output_files() {
        let dir = TempDir::new("m3-m4-budgets");
        let bell = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
";
        let expected_norm = "OPENQASM 2.0;\nqreg q[1];\n";
        let norm_out_path = dir.path.join("norm.qasm");

        // Exact emit byte budget succeeds for `normalize`; 1 byte smaller fails with exit 4
        // (EmitError::OutputTooLarge) and must not create `-o`.
        let exact_emit = RuntimeLimits {
            max_output_bytes: expected_norm.len(),
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["normalize", "-"],
            expected_norm.as_bytes(),
            false,
            false,
            exact_emit,
        );
        assert_eq!(status, ExitStatus::Ok, "{err}");
        assert_eq!(out, expected_norm);
        assert!(err.is_empty());

        let over_emit = RuntimeLimits {
            max_output_bytes: expected_norm.len() - 1,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["normalize", "-o", norm_out_path.to_str().unwrap(), "-"],
            expected_norm.as_bytes(),
            false,
            false,
            over_emit,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("maximum size"), "{err}");
        assert!(
            !norm_out_path.exists(),
            "failed emit must not create target file"
        );

        // `expand` also maps `EmitError::OutputTooLarge` to exit 4 without creating `-o`.
        let expand_out_path = dir.path.join("expand.qasm");
        let (status, out, err) = run_mem(
            &["expand", "-o", expand_out_path.to_str().unwrap(), "-"],
            expected_norm.as_bytes(),
            false,
            false,
            over_emit,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("maximum size"), "{err}");
        assert!(!expand_out_path.exists());

        // `sample` respects simulator shot limits (exit 4) and output byte limits (exit 4).
        let mut small_sim = qasmkit_sim::ResourceLimits::default();
        small_sim.max_shots = 8;
        let sim_budget_limits = RuntimeLimits {
            sim: small_sim,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["sample", "--shots", "8", "--seed", "7", "-"],
            bell.as_bytes(),
            false,
            false,
            sim_budget_limits,
        );
        assert_eq!(status, ExitStatus::Ok, "{err}");
        assert!(out.contains("shots: 8\n"), "{out}");

        let sample_out_path = dir.path.join("sample.txt");
        let (status, out, err) = run_mem(
            &[
                "sample",
                "--shots",
                "9",
                "-o",
                sample_out_path.to_str().unwrap(),
                "-",
            ],
            bell.as_bytes(),
            false,
            false,
            sim_budget_limits,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("SIM002"), "{err}");
        assert!(!sample_out_path.exists());

        // Tiny output budget on `sample` exits 4 without emitting truncated text or auxiliary notes.
        let no_meas = "OPENQASM 2.0;\nqreg q[1];\n";
        let tiny_out = RuntimeLimits {
            max_output_bytes: 24,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["sample", "--shots", "4", "-"],
            no_meas.as_bytes(),
            false,
            false,
            tiny_out,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("exceeds limit of 24 bytes"), "{err}");
        assert!(!err.contains("contains no measurements"), "{err}");
    }

    fn evolve_qasm2(src: &str) -> Vec<qasmkit_sim::Complex> {
        let out = qasmkit_qasm2::analyze_with_options(
            "unitary.qasm",
            src,
            &qasmkit_common::NoopIncludeResolver,
            &qasmkit_qasm2::AnalyzeOptions::strict(),
        );
        let verified = out
            .verified()
            .unwrap_or_else(|| panic!("strict re-analysis failed:\n{src}"));
        let ir = crate::pipeline::lower_to_ir(verified).expect("lower_to_ir");
        let sim = qasmkit_sim::Simulator::default();
        let plan = sim
            .compile(&ir, qasmkit_sim::OutputKind::Statevector)
            .expect("compile statevector");
        sim.evolve(&plan)
            .expect("evolve statevector")
            .amplitudes()
            .to_vec()
    }

    fn assert_amplitudes_exact(
        actual: &[qasmkit_sim::Complex],
        expected: &[qasmkit_sim::Complex],
        tol: f64,
    ) {
        assert_eq!(actual.len(), expected.len());
        for (idx, (a, e)) in actual.iter().zip(expected).enumerate() {
            let dr = (a.re - e.re).abs();
            let di = (a.im - e.im).abs();
            assert!(
                dr <= tol && di <= tol,
                "amplitude[{idx}] mismatch: actual=({}, {}), expected=({}, {})",
                a.re,
                a.im,
                e.re,
                e.im
            );
        }
    }

    #[test]
    fn decompose_preserves_exact_unitary_amplitudes_and_phase_and_handles_phase_loss() {
        let pure_unitary = "\
OPENQASM 2.0;
include \"qelib1.inc\";
gate prep(a) x, y { h x; rx(a) y; cx x, y; t y; }
qreg q[3];
prep(0.7) q[0], q[1];
ry(1.1) q[2];
s q[0];
ccx q[0], q[1], q[2];
";
        let baseline = evolve_qasm2(pure_unitary);

        for args in [
            &["decompose", "-"][..],
            &["decompose", "--inline-only", "-"][..],
            &["decompose", "--basis", "u,cx", "-"][..],
        ] {
            let (status, out, err) = run_mem(
                args,
                pure_unitary.as_bytes(),
                false,
                false,
                RuntimeLimits::default(),
            );
            assert_eq!(status, ExitStatus::Ok, "args {args:?}: {err}");
            assert!(err.is_empty(), "lossless decompose emitted stderr: {err}");
            let actual = evolve_qasm2(&out);
            assert_amplitudes_exact(&actual, &baseline, 1e-11);
        }

        // Unrepresentable uncontrolled global phase (`rz` in Spec qelib1 emits `Rz` + `GPhase(+phi/2)`,
        // and `Rz` decomposes to exact zero-phase `2 U`, so `GPhase(+pi/4)` remains in both modes):
        // rejected unless `--allow-phase-loss`, and same-scope opposite phases cancel losslessly.
        let rz_circuit = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
h q[0];
rz(pi/2) q[0];
";
        let rz_baseline = evolve_qasm2(rz_circuit);
        let cos_p = std::f64::consts::FRAC_PI_4.cos();
        let sin_p = std::f64::consts::FRAC_PI_4.sin();

        for mode_args in [
            &["decompose", "--inline-only", "-"][..],
            &["decompose", "--basis", "u,cx", "-"][..],
        ] {
            let (status, out, err) = run_mem(
                mode_args,
                rz_circuit.as_bytes(),
                false,
                false,
                RuntimeLimits::default(),
            );
            assert_eq!(status, ExitStatus::Processing, "{mode_args:?}: {err}");
            assert!(out.is_empty());
            assert!(err.contains("LQ2102"), "{err}");
            assert!(err.contains("--allow-phase-loss"), "{err}");

            let mut allow_args = mode_args[..mode_args.len() - 1].to_vec();
            allow_args.push("--allow-phase-loss");
            allow_args.push("-");
            let (status, out, err) = run_mem(
                &allow_args,
                rz_circuit.as_bytes(),
                false,
                false,
                RuntimeLimits::default(),
            );
            assert_eq!(status, ExitStatus::Ok, "{allow_args:?}: {err}");
            assert!(err.contains("LQ2W001"), "{err}");
            // Dropping `GPhase(+pi/4)` shifts every amplitude by `exp(-i * pi/4)`.
            let actual_dropped = evolve_qasm2(&out);
            let restored: Vec<qasmkit_sim::Complex> = actual_dropped
                .iter()
                .map(|z| {
                    qasmkit_sim::Complex::new(
                        z.re * cos_p - z.im * sin_p,
                        z.re * sin_p + z.im * cos_p,
                    )
                })
                .collect();
            assert_amplitudes_exact(&restored, &rz_baseline, 1e-11);
        }

        // Same-scope phase cancellation (`+pi/4` + `-pi/4` == 0) exports losslessly without `--allow-phase-loss`.
        let canceling_rz = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
h q[0];
rz(pi/2) q[0];
cx q[0], q[1];
rz(-pi/2) q[1];
";
        let cancel_baseline = evolve_qasm2(canceling_rz);
        for mode_args in [
            &["decompose", "--inline-only", "-"][..],
            &["decompose", "--basis", "u,cx", "-"][..],
        ] {
            let (status, out, err) = run_mem(
                mode_args,
                canceling_rz.as_bytes(),
                false,
                false,
                RuntimeLimits::default(),
            );
            assert_eq!(status, ExitStatus::Ok, "{mode_args:?}: {err}");
            assert!(err.is_empty(), "{err}");
            let amps = evolve_qasm2(&out);
            assert_amplitudes_exact(&amps, &cancel_baseline, 1e-11);
        }
    }

    #[test]
    fn inline_and_json_output_budgets_return_exit_4_without_partial_output_or_files() {
        let dir = TempDir::new("m5-m6-budgets");
        let composite = "\
OPENQASM 2.0;
include \"qelib1.inc\";
gate pair a, b { h a; cx a, b; }
qreg q[2];
creg c[2];
pair q[0], q[1];
measure q -> c;
";

        // Inline op budget exceeded returns exit 4 (`IRI001`) even with `--allow-phase-loss`
        // and creates no `-o` file.
        let tight_inline = RuntimeLimits {
            max_inlined_ops: 3, // pair(2) + measure(2) = 4 ops > 3
            ..RuntimeLimits::default()
        };
        let dec_path = dir.path.join("dec.qasm");
        let (status, out, err) = run_mem(
            &[
                "decompose",
                "--inline-only",
                "--allow-phase-loss",
                "-o",
                dec_path.to_str().unwrap(),
                "-",
            ],
            composite.as_bytes(),
            false,
            false,
            tight_inline,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("IRI001"), "{err}");
        assert!(!dec_path.exists());

        // Same budget exceeded on `stats --inline --format json` encodes `IRI001` in JSON and exits 4.
        let (status, out, err) = run_mem(
            &["stats", "--inline", "--format", "json", "-"],
            composite.as_bytes(),
            false,
            false,
            tight_inline,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(
            err.is_empty(),
            "JSON failure should not duplicate to stderr: {err}"
        );
        assert!(out.contains("\"ok\":false"), "{out}");
        assert!(out.contains("\"IRI001\""), "{out}");

        // `decompose` emit byte budget (`EmitError::OutputTooLarge`) returns exit 4 without `-o`.
        let tiny_emit = RuntimeLimits {
            max_output_bytes: 20,
            ..RuntimeLimits::default()
        };
        let (status, out, err) = run_mem(
            &["decompose", "-o", dec_path.to_str().unwrap(), "-"],
            composite.as_bytes(),
            false,
            false,
            tiny_emit,
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("maximum size"), "{err}");
        assert!(!dec_path.exists());

        // Exact vs exact-1 JSON byte budget for `check`, `stats`, and `sample`:
        // exact succeeds; 1 byte smaller exits 4 with empty stdout and no `-o` file (never half-JSON).
        let simple = "OPENQASM 2.0;\nqreg q[1];\ncreg c[1];\nmeasure q -> c;\n";
        for cmd_args in [
            &["check", "--format", "json", "-"][..],
            &["stats", "--format", "json", "-"][..],
            &[
                "sample", "--shots", "4", "--seed", "1", "--format", "json", "-",
            ][..],
        ] {
            let (status, baseline_json, err) = run_mem(
                cmd_args,
                simple.as_bytes(),
                false,
                false,
                RuntimeLimits::default(),
            );
            assert_eq!(status, ExitStatus::Ok, "args {cmd_args:?}: {err}");
            assert!(err.is_empty());
            let exact_len = baseline_json.len();

            let (status, exact_out, err) = run_mem(
                cmd_args,
                simple.as_bytes(),
                false,
                false,
                RuntimeLimits {
                    max_output_bytes: exact_len,
                    ..RuntimeLimits::default()
                },
            );
            assert_eq!(status, ExitStatus::Ok, "exact limit {cmd_args:?}: {err}");
            assert_eq!(exact_out, baseline_json);
            assert!(err.is_empty());

            let (status, over_out, err) = run_mem(
                cmd_args,
                simple.as_bytes(),
                false,
                false,
                RuntimeLimits {
                    max_output_bytes: exact_len - 1,
                    ..RuntimeLimits::default()
                },
            );
            assert_eq!(
                status,
                ExitStatus::ResourceLimit,
                "over limit {cmd_args:?}: {err}"
            );
            assert!(over_out.is_empty(), "must never emit half-JSON: {over_out}");
            assert!(err.contains("exceeds limit"), "{err}");
        }

        // JSON output budget failure on `stats --format json -o out.json` must not create `out.json`.
        let stats_json_path = dir.path.join("stats.json");
        let (status, out, err) = run_mem(
            &[
                "stats",
                "--format",
                "json",
                "-o",
                stats_json_path.to_str().unwrap(),
                "-",
            ],
            simple.as_bytes(),
            false,
            false,
            RuntimeLimits {
                max_output_bytes: 32,
                ..RuntimeLimits::default()
            },
        );
        assert_eq!(status, ExitStatus::ResourceLimit, "{err}");
        assert!(out.is_empty());
        assert!(err.contains("exceeds limit"), "{err}");
        assert!(!stats_json_path.exists());
    }
}
