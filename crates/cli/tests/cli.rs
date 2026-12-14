//! End-to-end process tests for the `qasmkit` CLI binary (M0–M6).

#[path = "support/json_parser.rs"]
mod json_parser;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use json_parser::{JsonValue, parse_json_strict};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(0);

const BELL_QASM: &str = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
creg c[2];
h q[0];
cx q[0],q[1];
measure q -> c;
";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let pid = std::process::id();
        let seq = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("qasmkit-cli-test-{prefix}-{pid}-{seq}"));
        fs::create_dir_all(&path).expect("create isolated temp dir");
        Self { path }
    }

    fn write(&self, rel: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&full, content).expect("write fixture file");
        full
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_cli(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_qasmkit"))
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn qasmkit binary")
}

fn run_cli_with_stdin(cwd: &Path, args: &[&str], stdin_bytes: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qasmkit"))
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn qasmkit binary");

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(stdin_bytes).expect("write stdin bytes");
    }
    child.wait_with_output().expect("wait for qasmkit binary")
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("utf-8 stdout")
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).expect("utf-8 stderr")
}

fn parse_json_stdout(out: &Output) -> JsonValue {
    let raw = stdout_str(out);
    assert!(
        raw.ends_with('\n'),
        "JSON stdout must terminate with LF: {raw:?}"
    );
    assert!(
        !raw.contains('\x1b'),
        "JSON stdout must never contain ANSI escapes: {raw:?}"
    );
    parse_json_strict(&raw).unwrap_or_else(|err| panic!("invalid RFC 8259 JSON: {err}\nraw: {raw}"))
}

// ---------------------------------------------------------------------------
// M0: Help, version, argument validation, unimplemented command omission
// ---------------------------------------------------------------------------

#[test]
fn help_prints_all_v1_commands_and_subcommand_usages() {
    let dir = TempDir::new("help");
    for flag in ["-h", "--help"] {
        let out = run_cli(&dir.path, &[flag]);
        assert_eq!(out.status.code(), Some(0), "flag `{flag}`");
        assert!(out.stderr.is_empty(), "expected empty stderr for `{flag}`");

        let stdout = stdout_str(&out);
        assert!(stdout.contains(&format!("qasmkit {}", env!("CARGO_PKG_VERSION"))));
        assert!(stdout.contains("Usage:"));
        for implemented in [
            "check",
            "stats",
            "sample",
            "normalize",
            "expand",
            "decompose",
        ] {
            assert!(
                stdout.contains(implemented),
                "expected `{implemented}` in top-level help: {stdout}"
            );
        }
        assert!(stdout.contains("-h, --help"));
        assert!(stdout.contains("-V, --version"));
        assert!(!stdout.contains('\x1b'), "help must not contain ANSI codes");
    }

    for (cmd, expected_usage) in [
        ("check", "qasmkit check [OPTIONS] <INPUT>..."),
        ("stats", "qasmkit stats [OPTIONS] <INPUT>"),
        ("sample", "qasmkit sample [OPTIONS] <INPUT>"),
        ("normalize", "qasmkit normalize [OPTIONS] <INPUT>"),
        ("expand", "qasmkit expand [OPTIONS] <INPUT>"),
        ("decompose", "qasmkit decompose [OPTIONS] <INPUT>"),
    ] {
        for flag in ["-h", "--help"] {
            let out = run_cli(&dir.path, &[cmd, flag]);
            assert_eq!(out.status.code(), Some(0), "{cmd} {flag}");
            assert!(out.stderr.is_empty());
            let stdout = stdout_str(&out);
            assert!(stdout.contains(expected_usage), "{stdout}");
            assert!(!stdout.contains('\x1b'));
        }
    }
}

#[test]
fn version_prints_expected_package_version_to_stdout() {
    let dir = TempDir::new("version");
    let expected = format!("qasmkit {}\n", env!("CARGO_PKG_VERSION"));
    for flag in ["-V", "--version"] {
        let out = run_cli(&dir.path, &[flag]);
        assert_eq!(out.status.code(), Some(0), "flag `{flag}`");
        assert!(out.stderr.is_empty(), "expected empty stderr for `{flag}`");
        assert_eq!(stdout_str(&out), expected);
    }
}

#[test]
fn missing_arguments_and_unknown_commands_exit_2() {
    let dir = TempDir::new("missing");
    for args in [&[][..], &["--"][..]] {
        let out = run_cli(&dir.path, args);
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(out.stdout.is_empty());
        let stderr = stderr_str(&out);
        assert!(stderr.contains("error: missing command"), "{stderr}");
        assert!(stderr.contains("Usage:"), "{stderr}");
    }

    for args in [
        &["foobar"][..],
        &["-"][..],
        &["--", "-h"][..],
        &["--", "-V"][..],
        &["--", "check"][..],
    ] {
        let out = run_cli(&dir.path, args);
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(out.stdout.is_empty());
        assert!(stderr_str(&out).contains("error: unknown command"));
    }
}

#[test]
fn option_conflicts_duplicates_missing_inputs_and_duplicate_stdin_exit_2() {
    let dir = TempDir::new("usage-errors");
    for (args, expected_fragment) in [
        (&["--unknown"][..], "unknown option `--unknown`"),
        (&["--unknown=val"][..], "unknown option `--unknown`"),
        (&["-z"][..], "unknown option `-z`"),
        (&["-hz"][..], "unknown option `-z`"),
        (&["-h", "-V"][..], "cannot be used together"),
        (&["--help", "--version"][..], "cannot be used together"),
        (&["-hV"][..], "cannot be used together"),
        (&["-h", "-h"][..], "more than once"),
        (&["--version", "-V"][..], "more than once"),
        (&["--help=1"][..], "does not take a value"),
        (&["--version=1"][..], "does not take a value"),
        (&["-h", "extra"][..], "unexpected argument `extra`"),
        (&["-V", "--", "extra"][..], "unexpected argument `extra`"),
        (&["check"][..], "missing required `<INPUT>...`"),
        (&["stats"][..], "missing required `<INPUT>`"),
        (&["stats", "a.qasm", "b.qasm"][..], "accepts a single input"),
        (&["check", "-", "-"][..], "more than once"),
        (
            &["check", "--strict", "--relaxed", "a.qasm"][..],
            "cannot be used together",
        ),
        (
            &["stats", "--deny-warnings", "a.qasm"][..],
            "not supported by `stats`",
        ),
        (
            &["check", "--qelib1", "unknown", "a.qasm"][..],
            "invalid value `unknown` for `--qelib1`",
        ),
        (
            &["check", "--color", "rainbow", "a.qasm"][..],
            "invalid value `rainbow` for `--color`",
        ),
        (&["check", "-I"][..], "requires a value"),
        (&["check", "--include-dir=", "a.qasm"][..], "non-empty"),
        (
            &["sample", "--shots", "0", "a.qasm"][..],
            "positive integer",
        ),
        (
            &["sample", "--shots", "18446744073709551616", "a.qasm"][..],
            "integer overflow",
        ),
        (
            &["sample", "--seed", "18446744073709551616", "a.qasm"][..],
            "integer overflow",
        ),
        (
            &["sample", "--method", "bogus", "a.qasm"][..],
            "expected `auto`, `statevector`, or `stabilizer`",
        ),
        (
            &["normalize", "-I", "gates", "a.qasm"][..],
            "not supported by `normalize`",
        ),
        (
            &["normalize", "--qelib1", "spec", "a.qasm"][..],
            "not supported by `normalize`",
        ),
        (
            &["check", "-o", "out.txt", "a.qasm"][..],
            "not supported by `check`",
        ),
        (&["check", "-f", "a.qasm"][..], "not supported by `check`"),
        (&["stats", "-f", "a.qasm"][..], "requires a file path"),
        (
            &["expand", "-f", "-o", "-", "a.qasm"][..],
            "requires a file path",
        ),
        (
            &["stats", "--inline", "--basis", "u,cx", "a.qasm"][..],
            "cannot be used together",
        ),
        (
            &["decompose", "--inline-only", "--basis", "u,cx", "a.qasm"][..],
            "cannot be used together",
        ),
        (
            &["stats", "--basis", "h,cx", "a.qasm"][..],
            "expected `u,cx`",
        ),
        (
            &["check", "--format", "xml", "a.qasm"][..],
            "expected `text` or `json`",
        ),
        (
            &["normalize", "--format", "json", "a.qasm"][..],
            "not supported by `normalize`",
        ),
        (
            &["expand", "--format", "json", "a.qasm"][..],
            "not supported by `expand`",
        ),
        (
            &["decompose", "--format", "json", "a.qasm"][..],
            "not supported by `decompose`",
        ),
        (
            &["decompose", "--inline", "a.qasm"][..],
            "not supported by `decompose`",
        ),
        (
            &["stats", "--inline-only", "a.qasm"][..],
            "not supported by `stats`",
        ),
        (
            &["stats", "--allow-phase-loss", "a.qasm"][..],
            "not supported by `stats`",
        ),
    ] {
        let out = run_cli(&dir.path, args);
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(out.stdout.is_empty(), "expected empty stdout for {args:?}");
        let stderr = stderr_str(&out);
        assert!(
            stderr.contains(expected_fragment),
            "args {args:?}: expected `{expected_fragment}` in `{stderr}`"
        );
    }
}

// ---------------------------------------------------------------------------
// M1: `check`, bounded input, disk IncludeResolver, diagnostics, exit codes
// ---------------------------------------------------------------------------

#[test]
fn check_valid_file_and_stdin_are_silent_and_exit_0() {
    let dir = TempDir::new("check-ok");
    dir.write("bell.qasm", BELL_QASM);
    dir.write("-leading-dash.qasm", BELL_QASM);

    let file_out = run_cli(&dir.path, &["check", "--strict", "bell.qasm"]);
    assert_eq!(file_out.status.code(), Some(0), "{}", stderr_str(&file_out));
    assert!(file_out.stdout.is_empty());
    assert!(file_out.stderr.is_empty());

    let stdin_out =
        run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], BELL_QASM.as_bytes());
    assert_eq!(
        stdin_out.status.code(),
        Some(0),
        "{}",
        stderr_str(&stdin_out)
    );
    assert!(stdin_out.stdout.is_empty());
    assert!(stdin_out.stderr.is_empty());

    // `--` lets paths starting with `-` be checked as files.
    let dash_out = run_cli(
        &dir.path,
        &["check", "--strict", "--", "-leading-dash.qasm"],
    );
    assert_eq!(dash_out.status.code(), Some(0), "{}", stderr_str(&dash_out));
    assert!(dash_out.stdout.is_empty());
    assert!(dash_out.stderr.is_empty());
}

#[test]
fn check_missing_version_differs_between_relaxed_and_strict_and_keeps_display_name() {
    let dir = TempDir::new("check-presets");
    dir.write("no_version.qasm", "qreg q[1];\n");

    let relaxed = run_cli(&dir.path, &["check", "no_version.qasm"]);
    assert_eq!(relaxed.status.code(), Some(0), "{}", stderr_str(&relaxed));
    assert!(relaxed.stdout.is_empty());
    assert!(relaxed.stderr.is_empty());

    let strict = run_cli(&dir.path, &["check", "--strict", "no_version.qasm"]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(strict.stdout.is_empty());
    let stderr = stderr_str(&strict);
    assert!(stderr.contains("Q2P001"), "{stderr}");
    assert!(
        stderr.contains("--> no_version.qasm:1:1"),
        "root diagnostic should use user-facing display name, not canonical path: {stderr}"
    );
}

#[test]
fn check_error_recovery_preserves_multiple_independent_labels_and_qasm3_rejection() {
    let dir = TempDir::new("check-recovery");
    dir.write(
        "multi_err.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
h q[5];
no_such_gate q[0];
",
    );

    let out = run_cli(&dir.path, &["check", "--strict", "multi_err.qasm"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let stderr = stderr_str(&out);
    assert!(stderr.contains("Q2S007"), "{stderr}");
    assert!(stderr.contains("Q2S003"), "{stderr}");
    assert!(stderr.contains("multi_err.qasm:4:"), "{stderr}");
    assert!(stderr.contains("multi_err.qasm:5:"), "{stderr}");

    // Explicit `--lang qasm2` rejects OpenQASM 3.0 header with Q2P003 in both presets,
    // while default auto-detection routes OpenQASM 3.0 to the QASM 3 frontend.
    dir.write("qasm3.qasm", "OPENQASM 3.0;\nqubit q;\n");
    for extra in ["--relaxed", "--strict"] {
        let out = run_cli(&dir.path, &["check", "--lang=qasm2", extra, "qasm3.qasm"]);
        assert_eq!(out.status.code(), Some(1), "preset {extra}");
        let stderr = stderr_str(&out);
        assert!(stderr.contains("Q2P003"), "{stderr}");
        assert!(stderr.contains("qasm3.qasm:1:10"), "{stderr}");

        let auto = run_cli(&dir.path, &["check", extra, "qasm3.qasm"]);
        assert_eq!(
            auto.status.code(),
            Some(0),
            "auto {extra}: {}",
            stderr_str(&auto)
        );
    }
}

#[test]
fn check_deny_warnings_color_and_quiet_flags() {
    let dir = TempDir::new("check-warn");
    dir.write(
        "warn.qasm",
        "OPENQASM 2.0;\nqreg q[2];\nbarrier q[0], q[0];\n",
    );

    // Default relaxed emits a warning and succeeds (exit 0).
    let ok = run_cli(&dir.path, &["check", "warn.qasm"]);
    assert_eq!(ok.status.code(), Some(0));
    let stderr = stderr_str(&ok);
    assert!(stderr.contains("warning[Q2S016]"), "{stderr}");
    assert!(stderr.contains("1 warning emitted"), "{stderr}");
    assert!(
        !stderr.contains('\x1b'),
        "piped auto color must not emit ANSI"
    );

    // `--deny-warnings` fails with exit 1 while preserving `warning` severity.
    let denied = run_cli(&dir.path, &["check", "--deny-warnings", "warn.qasm"]);
    assert_eq!(denied.status.code(), Some(1));
    let stderr = stderr_str(&denied);
    assert!(stderr.contains("warning[Q2S016]"), "{stderr}");
    assert!(!stderr.contains("error[Q2S016]"), "{stderr}");

    // `--quiet` hides the summary line while keeping the diagnostic itself.
    let quiet = run_cli(&dir.path, &["check", "--quiet", "warn.qasm"]);
    assert_eq!(quiet.status.code(), Some(0));
    let stderr = stderr_str(&quiet);
    assert!(stderr.contains("warning[Q2S016]"), "{stderr}");
    assert!(!stderr.contains("warning emitted"), "{stderr}");

    // `--color always` emits ANSI even on piped stderr; `--color never` suppresses it.
    let colored = run_cli(&dir.path, &["check", "--color", "always", "warn.qasm"]);
    assert_eq!(colored.status.code(), Some(0));
    assert!(stderr_str(&colored).contains('\x1b'));

    let plain = run_cli(&dir.path, &["check", "--color", "never", "warn.qasm"]);
    assert_eq!(plain.status.code(), Some(0));
    assert!(!stderr_str(&plain).contains('\x1b'));
}

#[test]
fn check_multi_file_continues_in_order_and_aggregates_exit_priority() {
    let dir = TempDir::new("check-multi");
    dir.write("good.qasm", BELL_QASM);
    dir.write("bad.qasm", "OPENQASM 2.0;\nqreg q[1];\nunknown_g q[0];\n");

    // Processing error (1) + Ok (0) + Missing file I/O error (3) => exit 3, both errors reported in order.
    let out = run_cli(
        &dir.path,
        &["check", "bad.qasm", "good.qasm", "missing.qasm"],
    );
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let stderr = stderr_str(&out);
    let bad_pos = stderr.find("bad.qasm").expect("bad.qasm reported");
    let missing_pos = stderr.find("missing.qasm").expect("missing.qasm reported");
    assert!(bad_pos < missing_pos, "expected input order: {stderr}");
    assert!(!stderr.contains("good.qasm"), "{stderr}");

    // Depth-exceeded include chain (Q2I003 => exit 4) takes priority over I/O error (3) and processing error (1).
    for i in 0..=65 {
        let body = if i < 65 {
            format!("include \"d{}.inc\";\n", i + 1)
        } else {
            "qreg leaf[1];\n".to_owned()
        };
        dir.write(&format!("depth/d{i}.inc"), body);
    }
    dir.write("deep.qasm", "OPENQASM 2.0;\ninclude \"depth/d0.inc\";\n");

    let prio = run_cli(
        &dir.path,
        &["check", "missing.qasm", "bad.qasm", "deep.qasm"],
    );
    assert_eq!(prio.status.code(), Some(4), "{}", stderr_str(&prio));
    let stderr = stderr_str(&prio);
    assert!(stderr.contains("missing.qasm"), "{stderr}");
    assert!(stderr.contains("bad.qasm"), "{stderr}");
    assert!(stderr.contains("Q2I003"), "{stderr}");
}

#[test]
fn check_nested_includes_child_spans_precedence_and_qelib1_modes() {
    let dir = TempDir::new("check-includes");
    dir.write("sub/b.inc", "gate my_g a { unknown_inner a; }\n");
    dir.write("sub/a.inc", "include \"b.inc\";\n");
    dir.write(
        "main.qasm",
        "OPENQASM 2.0;\ninclude \"sub/a.inc\";\nqreg q[1];\nmy_g q[0];\n",
    );

    let nested_err = run_cli(&dir.path, &["check", "--strict", "main.qasm"]);
    assert_eq!(nested_err.status.code(), Some(1));
    let stderr = stderr_str(&nested_err).replace('\\', "/");
    assert!(stderr.contains("Q2S003"), "{stderr}");
    assert!(stderr.contains("--> sub/b.inc:1:15"), "{stderr}");

    // Parse errors in a nested included file carry both child file span and `included from` trace notes.
    dir.write("sub/bad_syntax.inc", "gate broken a { U(0, 0, 0) a }\n");
    dir.write("sub/wrap_bad.inc", "include \"bad_syntax.inc\";\n");
    dir.write(
        "main_syntax.qasm",
        "OPENQASM 2.0;\ninclude \"sub/wrap_bad.inc\";\nqreg q[1];\n",
    );
    let nested_syntax = run_cli(&dir.path, &["check", "--strict", "main_syntax.qasm"]);
    assert_eq!(nested_syntax.status.code(), Some(1));
    let stderr = stderr_str(&nested_syntax).replace('\\', "/");
    assert!(stderr.contains("--> sub/bad_syntax.inc:1:"), "{stderr}");
    assert!(
        stderr.contains("included from sub/wrap_bad.inc:1:1"),
        "{stderr}"
    );
    assert!(
        stderr.contains("included from main_syntax.qasm:2:1"),
        "{stderr}"
    );

    // Stdin has no implicit root dir, uses `-I` order, and nested files still resolve relative to themselves.
    dir.write("lib1/sub/entry.inc", "include \"helper.inc\";\n");
    dir.write(
        "lib1/sub/helper.inc",
        "gate from_lib1 a { U(pi,0,pi) a; }\n",
    );
    dir.write("lib2/sub/helper.inc", "gate from_lib2 a { U(0,0,0) a; }\n");
    let stdin_src = "OPENQASM 2.0;\ninclude \"sub/entry.inc\";\nqreg q[1];\nfrom_lib1 q[0];\n";

    let without_i = run_cli_with_stdin(&dir.path, &["check", "-"], stdin_src.as_bytes());
    assert_eq!(without_i.status.code(), Some(1));
    assert!(stderr_str(&without_i).contains("Q2I001"));

    let with_i = run_cli_with_stdin(
        &dir.path,
        &["check", "-I", "lib1", "-I", "lib2", "-"],
        stdin_src.as_bytes(),
    );
    assert_eq!(with_i.status.code(), Some(0), "{}", stderr_str(&with_i));

    // `--qelib1 spec` vs `--qelib1 qiskit` vs `--qelib1 none` with a local disk `qelib1.inc`.
    dir.write("qelib1.inc", "gate disk_only a { U(pi,0,pi) a; }\n");
    dir.write(
        "uses_swap.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nswap q[0], q[1];\n",
    );
    dir.write(
        "uses_disk_qelib.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\ndisk_only q[0];\n",
    );

    assert_eq!(
        run_cli(&dir.path, &["check", "--qelib1", "spec", "uses_swap.qasm"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        run_cli(
            &dir.path,
            &["check", "--qelib1", "qiskit", "uses_swap.qasm"]
        )
        .status
        .code(),
        Some(0)
    );
    // BuiltinFirst prevents local disk `qelib1.inc` from shadowing embedded `qelib1.inc`.
    assert_eq!(
        run_cli(&dir.path, &["check", "uses_disk_qelib.qasm"])
            .status
            .code(),
        Some(1)
    );
    // `--qelib1 none` allows disk `qelib1.inc` to resolve.
    assert_eq!(
        run_cli(
            &dir.path,
            &["check", "--qelib1", "none", "uses_disk_qelib.qasm"]
        )
        .status
        .code(),
        Some(0)
    );
}

#[test]
fn check_duplicate_includes_root_cycles_and_q2i004_budget() {
    let dir = TempDir::new("check-cycles");

    // Default non-deduplicating include semantics report duplicate declarations (Q2S002).
    dir.write("dup_def.inc", "gate g a { U(0,0,0) a; }\n");
    dir.write(
        "dup_main.qasm",
        "OPENQASM 2.0;\ninclude \"dup_def.inc\";\ninclude \"dup_def.inc\";\nqreg q[1];\n",
    );
    let dup = run_cli(&dir.path, &["check", "dup_main.qasm"]);
    assert_eq!(dup.status.code(), Some(1));
    assert!(stderr_str(&dup).contains("Q2S002"));

    // Cycle returning directly to the root file is detected on first hop via `root_id`,
    // while diagnostics keep the relative `display_name`.
    dir.write("cycle_helper.inc", "include \"cycle_root.qasm\";\n");
    dir.write(
        "cycle_root.qasm",
        "OPENQASM 2.0;\ninclude \"cycle_helper.inc\";\n",
    );
    let cycle = run_cli(&dir.path, &["check", "cycle_root.qasm"]);
    assert_eq!(cycle.status.code(), Some(1));
    let stderr = stderr_str(&cycle);
    assert!(stderr.contains("Q2I002"), "{stderr}");
    assert!(stderr.contains("cycle_root.qasm"), "{stderr}");

    // Exceeding `max_included_files` (256) triggers Q2I004 => exit 4.
    dir.write("empty.inc", "// ok\n");
    let mut many = String::from("OPENQASM 2.0;\n");
    for _ in 0..257 {
        many.push_str("include \"empty.inc\";\n");
    }
    many.push_str("qreg q[1];\n");
    dir.write("too_many_includes.qasm", many);
    let budget = run_cli(&dir.path, &["check", "too_many_includes.qasm"]);
    assert_eq!(budget.status.code(), Some(4), "{}", stderr_str(&budget));
    assert!(stderr_str(&budget).contains("Q2I004"));
}

#[test]
fn check_rejects_escape_paths_symlinks_invalid_utf8_and_non_regular_inputs() {
    let dir = TempDir::new("check-security");
    let proj = dir.path.join("proj");
    let outside = dir.path.join("outside");
    fs::create_dir_all(&proj).unwrap();
    fs::create_dir_all(&outside).unwrap();

    fs::write(outside.join("secret.inc"), "gate ext a { U(0,0,0) a; }\n").unwrap();
    fs::write(
        proj.join("escape_parent.qasm"),
        "OPENQASM 2.0;\ninclude \"../outside/secret.inc\";\nqreg q[1];\next q[0];\n",
    )
    .unwrap();

    // Parent escape rejected with `-I <dir>` hint.
    let denied = run_cli(&proj, &["check", "escape_parent.qasm"]);
    assert_eq!(denied.status.code(), Some(1));
    let stderr = stderr_str(&denied);
    assert!(stderr.contains("Q2I001"), "{stderr}");
    assert!(stderr.contains("-I <dir>"), "{stderr}");

    // Explicitly passing `-I ../outside` admits the union root.
    let allowed = run_cli(&proj, &["check", "-I", "../outside", "escape_parent.qasm"]);
    assert_eq!(allowed.status.code(), Some(0), "{}", stderr_str(&allowed));

    // Symlink escape rejected without `-I`, allowed with `-I`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        symlink(outside.join("secret.inc"), proj.join("sym.inc")).unwrap();
        fs::write(
            proj.join("escape_sym.qasm"),
            "OPENQASM 2.0;\ninclude \"sym.inc\";\nqreg q[1];\next q[0];\n",
        )
        .unwrap();
        let sym_denied = run_cli(&proj, &["check", "escape_sym.qasm"]);
        assert_eq!(sym_denied.status.code(), Some(1));
        assert!(stderr_str(&sym_denied).contains("-I <dir>"));

        let sym_allowed = run_cli(&proj, &["check", "-I", "../outside", "escape_sym.qasm"]);
        assert_eq!(
            sym_allowed.status.code(),
            Some(0),
            "{}",
            stderr_str(&sym_allowed)
        );

        // Accessing the project through a symlinked directory path still resolves sibling includes.
        let alias_dir = dir.path.join("proj_alias");
        symlink(&proj, &alias_dir).unwrap();
        fs::write(proj.join("local.inc"), "gate loc a { U(0,0,0) a; }\n").unwrap();
        fs::write(
            proj.join("uses_local.qasm"),
            "OPENQASM 2.0;\ninclude \"local.inc\";\nqreg q[1];\nloc q[0];\n",
        )
        .unwrap();
        let via_alias = run_cli(&dir.path, &["check", "proj_alias/uses_local.qasm"]);
        assert_eq!(
            via_alias.status.code(),
            Some(0),
            "{}",
            stderr_str(&via_alias)
        );
    }

    // Invalid UTF-8 root file, stdin, and included file all exit 1.
    dir.write("bad_utf8.qasm", [0xffu8, 0xfe, 0x00]);
    let bad_file = run_cli(&dir.path, &["check", "bad_utf8.qasm"]);
    assert_eq!(bad_file.status.code(), Some(1));
    assert!(stderr_str(&bad_file).contains("UTF-8"));

    let bad_stdin = run_cli_with_stdin(&dir.path, &["check", "-"], &[0xffu8, 0xfe]);
    assert_eq!(bad_stdin.status.code(), Some(1));
    assert!(stderr_str(&bad_stdin).contains("UTF-8"));

    dir.write("bad_inc.inc", [0xffu8, 0xfe]);
    dir.write(
        "uses_bad_inc.qasm",
        "OPENQASM 2.0;\ninclude \"bad_inc.inc\";\n",
    );
    let bad_inc = run_cli(&dir.path, &["check", "uses_bad_inc.qasm"]);
    assert_eq!(bad_inc.status.code(), Some(1));
    let stderr = stderr_str(&bad_inc);
    assert!(stderr.contains("Q2I001"), "{stderr}");
    assert!(stderr.contains("UTF-8"), "{stderr}");

    // Directory input and missing `-I` directory both fail with host I/O error (exit 3).
    let dir_input = run_cli(&dir.path, &["check", "proj"]);
    assert_eq!(dir_input.status.code(), Some(3));
    assert!(stderr_str(&dir_input).contains("not a regular file"));

    let bad_inc_dir = run_cli(&dir.path, &["check", "-I", "no_such_dir", "proj"]);
    assert_eq!(bad_inc_dir.status.code(), Some(3));
    assert!(stderr_str(&bad_inc_dir).contains("include directory"));

    // Valid opaque declaration passes `check`.
    dir.write(
        "opaque.qasm",
        "OPENQASM 2.0;\nopaque box(theta) a, b;\nqreg q[2];\nbox(pi/2) q[0], q[1];\n",
    );
    assert_eq!(
        run_cli(&dir.path, &["check", "--strict", "opaque.qasm"])
            .status
            .code(),
        Some(0)
    );
}

// ---------------------------------------------------------------------------
// M2: `stats` and shared IR lowering (`VerifiedQelib1`, `UGateConvention::Qiskit`)
// ---------------------------------------------------------------------------

#[test]
fn stats_bell_baseline_matches_specification_for_file_and_stdin() {
    let dir = TempDir::new("stats-bell");
    dir.write("bell.qasm", BELL_QASM);

    let file_out = run_cli(&dir.path, &["stats", "bell.qasm"]);
    assert_eq!(file_out.status.code(), Some(0), "{}", stderr_str(&file_out));
    assert!(file_out.stderr.is_empty());
    let stdout = stdout_str(&file_out);
    assert!(!stdout.contains('\x1b'));
    assert_eq!(
        stdout,
        "\
input: bell.qasm
mode: calls
profile: static
qubits: 2 (qregs: 1)
clbits: 2 (vars: 1)
depth: 3
total_ops: 4
gates:
  single_qubit: 1
  two_qubit: 1
  multi_qubit: 0
operations:
  measure: 2
  reset: 0
  barrier: 0
  control_flow: 0
gate_counts:
  standard cx: 1
  standard h: 1
"
    );

    let stdin_out = run_cli_with_stdin(&dir.path, &["stats", "-"], BELL_QASM.as_bytes());
    assert_eq!(
        stdin_out.status.code(),
        Some(0),
        "{}",
        stderr_str(&stdin_out)
    );
    assert!(stdin_out.stderr.is_empty());
    assert!(stdout_str(&stdin_out).starts_with("input: <stdin>\n"));
}

#[test]
fn stats_handles_custom_gates_broadcast_barriers_opaque_and_dynamic_depth() {
    let dir = TempDir::new("stats-features");

    // Custom composite gate stays as a single composite call in `calls` mode,
    // while register broadcast (`h q;`) expands across all 3 qubits.
    dir.write(
        "composite_broadcast.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
opaque blackbox a, b;
gate pair a, b { h a; cx a, b; }
qreg q[3];
h q;
barrier q;
pair q[0], q[1];
blackbox q[1], q[2];
reset q[2];
",
    );
    let out = run_cli(
        &dir.path,
        &["stats", "--strict", "composite_broadcast.qasm"],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr_str(&out));
    assert!(out.stderr.is_empty());
    let stdout = stdout_str(&out);
    assert!(stdout.contains("profile: dynamic_feedback\n"), "{stdout}");
    assert!(stdout.contains("qubits: 3 (qregs: 1)\n"), "{stdout}");
    assert!(stdout.contains("depth: 4\n"), "{stdout}");
    assert!(stdout.contains("total_ops: 7\n"), "{stdout}");
    assert!(stdout.contains("  single_qubit: 3\n"), "{stdout}");
    assert!(stdout.contains("  two_qubit: 2\n"), "{stdout}");
    assert!(stdout.contains("  barrier: 1\n"), "{stdout}");
    assert!(stdout.contains("  reset: 1\n"), "{stdout}");
    assert!(
        stdout
            .contains("gate_counts:\n  composite pair: 1\n  opaque blackbox: 1\n  standard h: 3\n"),
        "{stdout}"
    );

    // Classical feedback produces `depth: dynamic` (never `0`).
    dir.write(
        "feedback.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
creg c[1];
h q[0];
measure q[0] -> c[0];
if (c == 1) x q[0];
",
    );
    let dyn_out = run_cli(&dir.path, &["stats", "feedback.qasm"]);
    assert_eq!(dyn_out.status.code(), Some(0), "{}", stderr_str(&dyn_out));
    let dyn_stdout = stdout_str(&dyn_out);
    assert!(
        dyn_stdout.contains("profile: dynamic_feedback\n"),
        "{dyn_stdout}"
    );
    assert!(dyn_stdout.contains("depth: dynamic\n"), "{dyn_stdout}");
    assert!(dyn_stdout.contains("  control_flow: 1\n"), "{dyn_stdout}");
}

#[test]
fn stats_distinguishes_trusted_embedded_stdlib_from_user_and_disk_qelib1() {
    let dir = TempDir::new("stats-stdlib-trust");

    // 1. User-defined `h` keeps composite identity even with the exact same name.
    dir.write(
        "user_h.qasm",
        "\
OPENQASM 2.0;
gate h a { U(pi/2, 0, pi) a; }
qreg q[1];
h q[0];
",
    );
    let user_out = run_cli(&dir.path, &["stats", "user_h.qasm"]);
    assert_eq!(user_out.status.code(), Some(0), "{}", stderr_str(&user_out));
    let user_stdout = stdout_str(&user_out);
    assert!(
        user_stdout.contains("  composite h: 1\n"),
        "user gate named `h` must stay composite: {user_stdout}"
    );
    assert!(!user_stdout.contains("standard h"), "{user_stdout}");

    // 2. Disk `qelib1.inc` loaded via `--qelib1 none` NEVER gains trusted stdlib identity.
    dir.write(
        "qelib1.inc",
        "gate u2(phi,lambda) q { U(pi/2,phi,lambda) q; }\ngate h a { u2(0,pi) a; }\n",
    );
    dir.write(
        "disk_qelib.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n",
    );
    let disk_out = run_cli(&dir.path, &["stats", "--qelib1", "none", "disk_qelib.qasm"]);
    assert_eq!(disk_out.status.code(), Some(0), "{}", stderr_str(&disk_out));
    let disk_stdout = stdout_str(&disk_out);
    assert!(
        disk_stdout.contains("  composite h: 1\n"),
        "disk qelib1.inc must not be granted trusted stdlib identity: {disk_stdout}"
    );

    // 3. Embedded `--qelib1 qiskit` recognizes `swap` as a trusted standard gate.
    dir.write(
        "qiskit_swap.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nswap q[0], q[1];\n",
    );
    let qiskit_out = run_cli(
        &dir.path,
        &["stats", "--qelib1", "qiskit", "qiskit_swap.qasm"],
    );
    assert_eq!(
        qiskit_out.status.code(),
        Some(0),
        "{}",
        stderr_str(&qiskit_out)
    );
    assert!(stdout_str(&qiskit_out).contains("  standard swap: 1\n"));
}

#[test]
fn stats_reports_warnings_on_stderr_and_empty_circuit_cleanly() {
    let dir = TempDir::new("stats-edge");

    // Relaxed duplicate barrier warning prints to stderr while stats still succeed on stdout.
    dir.write(
        "warn_stats.qasm",
        "OPENQASM 2.0;\nqreg q[2];\nbarrier q[0], q[0];\n",
    );
    let warn_out = run_cli(&dir.path, &["stats", "warn_stats.qasm"]);
    assert_eq!(warn_out.status.code(), Some(0));
    assert!(stderr_str(&warn_out).contains("warning[Q2S016]"));
    assert!(stdout_str(&warn_out).contains("  barrier: 1\n"));

    // Empty relaxed circuit produces zero counts and `gate_counts: none`.
    dir.write("empty.qasm", "qreg q[0];\n");
    let empty_out = run_cli(&dir.path, &["stats", "empty.qasm"]);
    assert_eq!(
        empty_out.status.code(),
        Some(0),
        "{}",
        stderr_str(&empty_out)
    );
    let stdout = stdout_str(&empty_out);
    assert!(stdout.contains("profile: pure_unitary\n"), "{stdout}");
    assert!(stdout.contains("qubits: 0 (qregs: 1)\n"), "{stdout}");
    assert!(stdout.contains("depth: 0\n"), "{stdout}");
    assert!(stdout.contains("total_ops: 0\n"), "{stdout}");
    assert!(stdout.contains("gate_counts: none\n"), "{stdout}");

    // Invalid input produces empty stdout and non-zero exit code.
    dir.write("invalid.qasm", "OPENQASM 2.0;\nqreg q[1];\nh q[0];\n");
    let fail = run_cli(&dir.path, &["stats", "invalid.qasm"]);
    assert_eq!(fail.status.code(), Some(1));
    assert!(fail.stdout.is_empty());
    assert!(stderr_str(&fail).contains("Q2S003"));
}

// ---------------------------------------------------------------------------
// M3: `sample` (statevector & stabilizer, reproducibility, bit order, budgets)
// ---------------------------------------------------------------------------

fn parse_sample_counts(stdout: &str) -> Vec<(String, u64)> {
    let mut in_counts = false;
    let mut counts = Vec::new();
    for line in stdout.lines() {
        if line == "counts:" {
            in_counts = true;
            continue;
        }
        if !in_counts {
            continue;
        }
        let trimmed = line.strip_prefix("  ").expect("indented count line");
        let (bits, raw_count) = trimmed.split_once(": ").expect("count entry `bits: n`");
        let n = raw_count.parse::<u64>().expect("decimal count");
        counts.push((bits.to_owned(), n));
    }
    assert!(in_counts, "missing `counts:` section in:\n{stdout}");
    counts
}

#[test]
fn sample_bell_fixed_seed_reproducibility_distribution_and_defaults() {
    let dir = TempDir::new("sample-bell");
    dir.write("bell.qasm", BELL_QASM);

    // Design-doc walkthrough baseline: fixed seed reproduces identical counts across runs.
    let run1 = run_cli(
        &dir.path,
        &["sample", "bell.qasm", "--shots", "4096", "--seed", "42"],
    );
    let run2 = run_cli(
        &dir.path,
        &["sample", "bell.qasm", "-s", "4096", "--seed", "42"],
    );
    assert_eq!(run1.status.code(), Some(0), "{}", stderr_str(&run1));
    assert_eq!(run2.status.code(), Some(0), "{}", stderr_str(&run2));
    assert!(run1.stderr.is_empty());
    assert!(run2.stderr.is_empty());

    let out1 = stdout_str(&run1);
    let out2 = stdout_str(&run2);
    assert!(!out1.contains('\x1b'));
    assert_eq!(out1, out2, "fixed seed must be byte-for-byte reproducible");

    assert!(out1.contains("input: bell.qasm\n"), "{out1}");
    assert!(out1.contains("method: statevector\n"), "{out1}");
    assert!(out1.contains("algorithm: full_cdf\n"), "{out1}");
    assert!(out1.contains("shots: 4096\n"), "{out1}");
    assert!(out1.contains("seed: 42\n"), "{out1}");
    assert!(out1.contains("rng: philox4x32-10-v1\n"), "{out1}");
    assert!(out1.contains("precision: double\n"), "{out1}");
    assert!(out1.contains("threads: 1\n"), "{out1}");
    assert!(out1.contains("num_qubits: 2\n"), "{out1}");
    assert!(out1.contains("execution_width: 2\n"), "{out1}");
    assert!(out1.contains("evolutions: 1\n"), "{out1}");
    assert!(
        out1.contains("layout:\n  c: bits 0..2 (width 2)\n"),
        "{out1}"
    );

    let counts = parse_sample_counts(&out1);
    assert_eq!(counts.len(), 2, "expected only 00 and 11: {counts:?}");
    assert!(
        counts.iter().all(|(bits, _)| bits == "00" || bits == "11"),
        "{counts:?}"
    );
    let total: u64 = counts.iter().map(|(_, n)| *n).sum();
    assert_eq!(total, 4096);

    // Default shots is 1024, default seed is 0; stdin reports `<stdin>`.
    let def = run_cli_with_stdin(&dir.path, &["sample", "-"], BELL_QASM.as_bytes());
    assert_eq!(def.status.code(), Some(0), "{}", stderr_str(&def));
    let def_out = stdout_str(&def);
    assert!(def_out.contains("input: <stdin>\n"), "{def_out}");
    assert!(def_out.contains("shots: 1024\n"), "{def_out}");
    assert!(def_out.contains("seed: 0\n"), "{def_out}");
    let def_total: u64 = parse_sample_counts(&def_out).iter().map(|(_, n)| *n).sum();
    assert_eq!(def_total, 1024);

    // Full u64::MAX seed is accepted and recorded verbatim.
    let max_seed = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "16",
            "--seed",
            "18446744073709551615",
        ],
    );
    assert_eq!(max_seed.status.code(), Some(0), "{}", stderr_str(&max_seed));
    assert!(stdout_str(&max_seed).contains("seed: 18446744073709551615\n"));
}

#[test]
fn sample_dynamic_feedback_overwrite_user_h_bit_order_zero_width_and_no_measure_hint() {
    let dir = TempDir::new("sample-semantics");

    // 1. Dynamic trajectory with classical feedback (matches `tests/sim_qasm2.rs`).
    dir.write(
        "feedback.qasm",
        "\
OPENQASM 2.0;
gate flip a { U(pi,0,pi) a; }
gate pair a,b { flip a; CX a,b; }
qreg q[3];
qreg idle[1];
creg c[3];
pair q[2],q[0];
measure q -> c;
if(c==5) flip q[1];
measure q[1] -> c[1];
",
    );
    let fb = run_cli(&dir.path, &["sample", "feedback.qasm", "--shots", "16"]);
    assert_eq!(fb.status.code(), Some(0), "{}", stderr_str(&fb));
    assert!(fb.stderr.is_empty());
    let fb_out = stdout_str(&fb);
    assert!(fb_out.contains("algorithm: trajectory\n"), "{fb_out}");
    assert!(fb_out.contains("evolutions: 16\n"), "{fb_out}");
    assert_eq!(parse_sample_counts(&fb_out), vec![("111".to_owned(), 16)]);

    // 2. Later measurement overwrites earlier write; unwritten classical bits stay 0.
    dir.write(
        "overwrite.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
creg c[3];
x q[0];
measure q[0] -> c[1];
measure q[1] -> c[1];
",
    );
    let ow = run_cli(&dir.path, &["sample", "overwrite.qasm", "--shots", "8"]);
    assert_eq!(ow.status.code(), Some(0), "{}", stderr_str(&ow));
    assert_eq!(
        parse_sample_counts(&stdout_str(&ow)),
        vec![("000".to_owned(), 8)]
    );

    // 3. User-defined `h` keeps its custom X-flip body even with VerifiedQelib1 enabled.
    dir.write(
        "custom_h.qasm",
        "\
OPENQASM 2.0;
gate h a { U(pi, 0, 0) a; }
qreg q[1];
creg c[1];
h q[0];
measure q[0] -> c[0];
",
    );
    let ch = run_cli(&dir.path, &["sample", "custom_h.qasm", "--shots", "16"]);
    assert_eq!(ch.status.code(), Some(0), "{}", stderr_str(&ch));
    assert_eq!(
        parse_sample_counts(&stdout_str(&ch)),
        vec![("1".to_owned(), 16)]
    );

    // 4. Multi-register MSB-first bit order: registers declared LSB-upward (`low` then `high`).
    dir.write(
        "multi_reg.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[4];
creg low[2];
creg high[2];
x q[0];
x q[3];
measure q[0] -> low[0];
measure q[3] -> high[1];
",
    );
    let mr = run_cli(&dir.path, &["sample", "multi_reg.qasm", "--shots", "12"]);
    assert_eq!(mr.status.code(), Some(0), "{}", stderr_str(&mr));
    let mr_out = stdout_str(&mr);
    assert!(
        mr_out.contains("layout:\n  low: bits 0..2 (width 2)\n  high: bits 2..4 (width 2)\n"),
        "{mr_out}"
    );
    assert_eq!(parse_sample_counts(&mr_out), vec![("1001".to_owned(), 12)]);

    // 5. Zero-width classical register condition matches both backends.
    dir.write(
        "zero_cond.qasm",
        "\
OPENQASM 2.0;
qreg q[2];
creg c[0];
creg out[2];
if(c==0) U(pi,0,pi) q[0];
if(c==1) U(pi,0,pi) q[1];
measure q -> out;
",
    );
    for method in ["statevector", "stabilizer"] {
        let zc = run_cli(
            &dir.path,
            &[
                "sample",
                "zero_cond.qasm",
                "--method",
                method,
                "--shots",
                "8",
            ],
        );
        assert_eq!(
            zc.status.code(),
            Some(0),
            "method {method}: {}",
            stderr_str(&zc)
        );
        assert_eq!(
            parse_sample_counts(&stdout_str(&zc)),
            vec![("01".to_owned(), 8)]
        );
    }

    // 6. Zero classical bits displays `""` and prints a no-measurement hint unless `--quiet`.
    dir.write(
        "no_clbits.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n",
    );
    let no_c = run_cli(&dir.path, &["sample", "no_clbits.qasm", "--shots", "8"]);
    assert_eq!(no_c.status.code(), Some(0));
    let no_c_out = stdout_str(&no_c);
    assert!(no_c_out.contains("layout: none\n"), "{no_c_out}");
    assert_eq!(parse_sample_counts(&no_c_out), vec![("\"\"".to_owned(), 8)]);
    assert!(
        stderr_str(&no_c).contains("contains no measurements"),
        "{}",
        stderr_str(&no_c)
    );

    let no_c_quiet = run_cli(
        &dir.path,
        &["sample", "--quiet", "no_clbits.qasm", "--shots", "8"],
    );
    assert_eq!(no_c_quiet.status.code(), Some(0));
    assert!(no_c_quiet.stderr.is_empty(), "{}", stderr_str(&no_c_quiet));
    assert_eq!(
        parse_sample_counts(&stdout_str(&no_c_quiet)),
        vec![("\"\"".to_owned(), 8)]
    );

    // 7. Declared creg with no measurements preserves leading zeros without auto-measuring.
    dir.write(
        "no_meas_with_creg.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nx q[0];\n",
    );
    let nm = run_cli(
        &dir.path,
        &["sample", "no_meas_with_creg.qasm", "--shots", "8"],
    );
    assert_eq!(nm.status.code(), Some(0));
    assert_eq!(
        parse_sample_counts(&stdout_str(&nm)),
        vec![("00".to_owned(), 8)]
    );
    assert!(stderr_str(&nm).contains("contains no measurements"));
}

#[test]
fn sample_stabilizer_clifford_non_clifford_opaque_and_shot_limit_distinction() {
    let dir = TempDir::new("sample-stabilizer");
    dir.write("bell.qasm", BELL_QASM);

    // Stabilizer sampling works on Clifford Bell circuit with fixed-seed reproducibility.
    let s1 = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--method",
            "stabilizer",
            "--shots",
            "4096",
            "--seed",
            "42",
        ],
    );
    let s2 = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--method",
            "stabilizer",
            "--shots",
            "4096",
            "--seed",
            "42",
        ],
    );
    assert_eq!(s1.status.code(), Some(0), "{}", stderr_str(&s1));
    assert_eq!(s1.stdout, s2.stdout);
    let out = stdout_str(&s1);
    assert!(out.contains("method: stabilizer\n"), "{out}");
    assert!(out.contains("algorithm: stabilizer\n"), "{out}");
    let counts = parse_sample_counts(&out);
    assert_eq!(counts.len(), 2);
    assert!(counts.iter().all(|(bits, _)| bits == "00" || bits == "11"));
    assert_eq!(counts.iter().map(|(_, n)| *n).sum::<u64>(), 4096);

    // Non-Clifford `t` gate is rejected under `--method stabilizer` (exit 1, SIM001) without fallback.
    dir.write(
        "non_clifford.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
creg c[1];
h q[0];
t q[0];
measure q -> c;
",
    );
    let rej = run_cli(
        &dir.path,
        &["sample", "non_clifford.qasm", "--method", "stabilizer"],
    );
    assert_eq!(rej.status.code(), Some(1));
    assert!(rej.stdout.is_empty());
    let stderr = stderr_str(&rej);
    assert!(stderr.contains("SIM001"), "{stderr}");
    assert!(stderr.contains("non_clifford.qasm:6:"), "{stderr}");

    // Reachable `opaque` gate fails simulation compilation with exit 1 (IRI004).
    dir.write(
        "opaque.qasm",
        "OPENQASM 2.0;\nopaque box a;\nqreg q[1];\ncreg c[1];\nbox q[0];\nmeasure q -> c;\n",
    );
    let opq = run_cli(&dir.path, &["sample", "opaque.qasm"]);
    assert_eq!(opq.status.code(), Some(1));
    assert!(opq.stdout.is_empty());
    assert!(stderr_str(&opq).contains("IRI004"), "{}", stderr_str(&opq));

    // Distinguish `--shots 0` (usage error exit 2) from `--shots 1000001` (resource limit exit 4).
    let zero = run_cli(&dir.path, &["sample", "bell.qasm", "--shots", "0"]);
    assert_eq!(zero.status.code(), Some(2));
    assert!(zero.stdout.is_empty());

    let over = run_cli(&dir.path, &["sample", "bell.qasm", "--shots", "1000001"]);
    assert_eq!(over.status.code(), Some(4), "{}", stderr_str(&over));
    assert!(over.stdout.is_empty());
    let over_err = stderr_str(&over);
    assert!(over_err.contains("SIM002"), "{over_err}");
    assert!(over_err.contains("1000000"), "{over_err}");
}

// ---------------------------------------------------------------------------
// M4: `normalize`, `expand`, `-o`/`--output`, `-f`/`--force` file protection
// ---------------------------------------------------------------------------

#[test]
fn normalize_preserves_includes_roundtrips_idempotently_and_rejects_empty_barrier() {
    let dir = TempDir::new("normalize");

    // Design-doc Section 4.2 exact example: missing include file is preserved untouched.
    let doc_example = run_cli_with_stdin(
        &dir.path,
        &["normalize", "-"],
        b"include 'helpers.inc'; qreg q[1];\n",
    );
    assert_eq!(
        doc_example.status.code(),
        Some(0),
        "{}",
        stderr_str(&doc_example)
    );
    assert!(doc_example.stderr.is_empty());
    assert_eq!(
        stdout_str(&doc_example),
        "OPENQASM 2.0;\ninclude \"helpers.inc\";\nqreg q[1];\n"
    );

    // Full parse -> emit -> parse roundtrip idempotence on lenient syntax.
    let messy = "\
// leading comment
qreg q[2];;
creg c[2];
gate my_g(a,) x, y, {
  U(+1e-5, 0, pi,) x;
  CX x, y;
}
my_g(+2e-3,) q[0], q[1];
if (c == 0) measure q -> c;
";
    let first = run_cli_with_stdin(&dir.path, &["normalize", "-"], messy.as_bytes());
    assert_eq!(first.status.code(), Some(0), "{}", stderr_str(&first));
    assert!(first.stderr.is_empty());
    let first_qasm = stdout_str(&first);
    assert!(first_qasm.starts_with("OPENQASM 2.0;\n"), "{first_qasm}");
    assert!(first_qasm.ends_with('\n'));
    assert!(!first_qasm.contains('\r'));
    assert!(!first_qasm.contains("//"));
    assert!(
        first_qasm.contains("\n  U(1.0e-5, 0, pi) x;\n"),
        "{first_qasm}"
    );

    // Second strict normalization produces byte-identical output, and strict `check` passes.
    let second = run_cli_with_stdin(
        &dir.path,
        &["normalize", "--strict", "-"],
        first_qasm.as_bytes(),
    );
    assert_eq!(second.status.code(), Some(0), "{}", stderr_str(&second));
    assert_eq!(stdout_str(&second), first_qasm);

    let checked = run_cli_with_stdin(
        &dir.path,
        &["check", "--strict", "-"],
        first_qasm.as_bytes(),
    );
    assert_eq!(checked.status.code(), Some(0), "{}", stderr_str(&checked));

    // Missing version header fails under `--strict`, and explicit 3.0 fails in both presets.
    let strict_no_ver =
        run_cli_with_stdin(&dir.path, &["normalize", "--strict", "-"], b"qreg q[1];\n");
    assert_eq!(strict_no_ver.status.code(), Some(1));
    assert!(strict_no_ver.stdout.is_empty());
    assert!(stderr_str(&strict_no_ver).contains("Q2P001"));

    let qasm3_as_2 = run_cli_with_stdin(
        &dir.path,
        &["normalize", "--lang", "qasm2", "-"],
        b"OPENQASM 3.0;\nqubit q;\n",
    );
    assert_eq!(qasm3_as_2.status.code(), Some(1));
    assert!(qasm3_as_2.stdout.is_empty());
    assert!(stderr_str(&qasm3_as_2).contains("Q2P003"));

    let qasm3_auto =
        run_cli_with_stdin(&dir.path, &["normalize", "-"], b"OPENQASM 3.0;\nqubit q;\n");
    assert_eq!(
        qasm3_auto.status.code(),
        Some(0),
        "{}",
        stderr_str(&qasm3_auto)
    );
    assert_eq!(stdout_str(&qasm3_auto), "OPENQASM 3.0;\nqubit q;\n");

    // Relaxed empty `barrier;` fails with `EmptyBarrier` + hint to use `expand`, without writing `-o`.
    dir.write(
        "empty_barrier.qasm",
        "OPENQASM 2.0;\nqreg q[2];\nbarrier;\n",
    );
    let barrier_out = dir.path.join("should_not_exist.qasm");
    let eb = run_cli(
        &dir.path,
        &[
            "normalize",
            "empty_barrier.qasm",
            "-o",
            barrier_out.to_str().unwrap(),
        ],
    );
    assert_eq!(eb.status.code(), Some(1));
    assert!(eb.stdout.is_empty());
    assert!(!barrier_out.exists());
    let eb_err = stderr_str(&eb);
    assert!(eb_err.contains("empty_barrier.qasm:3:"), "{eb_err}");
    assert!(eb_err.contains("qasmkit expand"), "{eb_err}");

    // Parse syntax error never exports recovered statements.
    let bad = run_cli_with_stdin(
        &dir.path,
        &["normalize", "-"],
        b"OPENQASM 2.0;\nqreg q[1]\n",
    );
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
}

#[test]
fn expand_emits_self_contained_source_surviving_include_deletion_and_resolves_empty_barrier() {
    let dir = TempDir::new("expand");
    dir.write("bell.qasm", BELL_QASM);

    // Walkthrough pipeline: `qasmkit expand bell.qasm | qasmkit check --strict -`.
    let bell_exp = run_cli(&dir.path, &["expand", "bell.qasm"]);
    assert_eq!(bell_exp.status.code(), Some(0), "{}", stderr_str(&bell_exp));
    assert!(bell_exp.stderr.is_empty());
    let bell_flat = stdout_str(&bell_exp);
    assert!(!bell_flat.contains("include "), "{bell_flat}");
    let bell_check =
        run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], bell_flat.as_bytes());
    assert_eq!(
        bell_check.status.code(),
        Some(0),
        "{}",
        stderr_str(&bell_check)
    );

    // Nested external includes via `-I`: expanded output stays valid after deleting all include dirs.
    dir.write("libs/sub/inner.inc", "gate flip a { U(pi, 0, pi) a; }\n");
    dir.write(
        "libs/outer.inc",
        "include \"sub/inner.inc\";\ngate pair a, b { flip a; CX a, b; }\n",
    );
    dir.write(
        "main.qasm",
        "\
OPENQASM 2.0;
include \"qelib1.inc\";
include \"outer.inc\";
qreg q[2];
creg c[2];
pair q[0], q[1];
measure q -> c;
",
    );

    let expanded_path = dir.path.join("standalone.qasm");
    let exp = run_cli(
        &dir.path,
        &[
            "expand",
            "-I",
            "libs",
            "main.qasm",
            "-o",
            expanded_path.to_str().unwrap(),
        ],
    );
    assert_eq!(exp.status.code(), Some(0), "{}", stderr_str(&exp));
    assert!(exp.stdout.is_empty());
    assert!(exp.stderr.is_empty());

    // Delete external dependencies completely, then re-check and sample the standalone file.
    fs::remove_dir_all(dir.path.join("libs")).unwrap();
    let expanded_text = fs::read_to_string(&expanded_path).unwrap();
    assert!(!expanded_text.contains("include "), "{expanded_text}");

    let recheck = run_cli(&dir.path, &["check", "--strict", "standalone.qasm"]);
    assert_eq!(recheck.status.code(), Some(0), "{}", stderr_str(&recheck));

    let resample = run_cli(&dir.path, &["sample", "standalone.qasm", "--shots", "8"]);
    assert_eq!(resample.status.code(), Some(0), "{}", stderr_str(&resample));
    assert_eq!(
        parse_sample_counts(&stdout_str(&resample)),
        vec![("11".to_owned(), 8)]
    );

    // Relaxed empty `barrier;` expands to registers visible at its declaration point.
    dir.write("empty_barrier.qasm", "qreg q[2];\nbarrier;\nqreg r[1];\n");
    let eb_exp = run_cli(&dir.path, &["expand", "empty_barrier.qasm"]);
    assert_eq!(eb_exp.status.code(), Some(0), "{}", stderr_str(&eb_exp));
    let eb_text = stdout_str(&eb_exp);
    assert!(eb_text.contains("barrier q;\n"), "{eb_text}");
    assert!(!eb_text.contains("barrier q, r;"), "{eb_text}");
    let eb_check = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], eb_text.as_bytes());
    assert_eq!(eb_check.status.code(), Some(0), "{}", stderr_str(&eb_check));
}

#[test]
fn output_file_protection_force_overwrite_and_self_overwrite_refusal() {
    let dir = TempDir::new("output-protection");
    dir.write("bell.qasm", BELL_QASM);
    dir.write(
        "bad.qasm",
        "OPENQASM 2.0;\nqreg q[1];\nunknown_gate q[0];\n",
    );

    // 1. `-o -` writes to stdout cleanly across `stats`, `sample`, `normalize`, `expand`.
    let stats_dash = run_cli(&dir.path, &["stats", "bell.qasm", "-o", "-"]);
    assert_eq!(stats_dash.status.code(), Some(0));
    assert!(stdout_str(&stats_dash).contains("depth: 3\n"));

    let sample_dash = run_cli(
        &dir.path,
        &["sample", "bell.qasm", "--shots", "16", "-o", "-"],
    );
    assert_eq!(sample_dash.status.code(), Some(0));
    assert!(stdout_str(&sample_dash).contains("shots: 16\n"));

    // 2. Exclusive creation succeeds once, then refuses overwrite without `--force` (exit 3).
    let out_file = dir.path.join("canonical.qasm");
    let first = run_cli(
        &dir.path,
        &["normalize", "bell.qasm", "-o", "canonical.qasm"],
    );
    assert_eq!(first.status.code(), Some(0), "{}", stderr_str(&first));
    assert!(first.stdout.is_empty());
    let first_bytes = fs::read_to_string(&out_file).unwrap();
    assert!(first_bytes.contains("include \"qelib1.inc\";"));

    let refuse = run_cli(&dir.path, &["expand", "bell.qasm", "-o", "canonical.qasm"]);
    assert_eq!(refuse.status.code(), Some(3));
    assert!(refuse.stdout.is_empty());
    assert!(stderr_str(&refuse).contains("already exists"));
    assert_eq!(
        fs::read_to_string(&out_file).unwrap(),
        first_bytes,
        "existing file must stay intact when overwrite is refused"
    );

    // 3. Explicit `--force` atomically replaces existing regular file with no leftover temps.
    let forced = run_cli(
        &dir.path,
        &["expand", "bell.qasm", "--force", "-o", "canonical.qasm"],
    );
    assert_eq!(forced.status.code(), Some(0), "{}", stderr_str(&forced));
    assert!(forced.stdout.is_empty());
    let forced_bytes = fs::read_to_string(&out_file).unwrap();
    assert!(!forced_bytes.contains("include "));
    assert!(forced_bytes.contains("gate h a"));
    let leftovers: Vec<_> = fs::read_dir(&dir.path)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".qasmkit-tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

    // 4. Overwriting the input file itself is ALWAYS refused, even with `--force` or symlinks.
    for args in [
        &["normalize", "bell.qasm", "-o", "bell.qasm"][..],
        &["normalize", "bell.qasm", "-f", "-o", "bell.qasm"][..],
        &["expand", "bell.qasm", "--force", "-o", "./bell.qasm"][..],
        &["stats", "bell.qasm", "-f", "-o", "bell.qasm"][..],
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "8",
            "-f",
            "-o",
            "bell.qasm",
        ][..],
    ] {
        let out = run_cli(&dir.path, args);
        assert_eq!(
            out.status.code(),
            Some(3),
            "args {args:?}: {}",
            stderr_str(&out)
        );
        assert!(stderr_str(&out).contains("refusing to overwrite input file"));
        assert_eq!(
            fs::read_to_string(dir.path.join("bell.qasm")).unwrap(),
            BELL_QASM
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        symlink(dir.path.join("bell.qasm"), dir.path.join("bell_link.qasm")).unwrap();
        let via_link = run_cli(
            &dir.path,
            &["normalize", "bell.qasm", "-f", "-o", "bell_link.qasm"],
        );
        assert_eq!(via_link.status.code(), Some(3));
        assert!(stderr_str(&via_link).contains("refusing to overwrite input file"));
        assert_eq!(
            fs::read_to_string(dir.path.join("bell.qasm")).unwrap(),
            BELL_QASM
        );

        // Symlink to another regular file is also rejected by `--force` (not a regular file).
        symlink(&out_file, dir.path.join("other_link.qasm")).unwrap();
        let sym_out = run_cli(
            &dir.path,
            &["normalize", "bell.qasm", "-f", "-o", "other_link.qasm"],
        );
        assert_eq!(sym_out.status.code(), Some(3));
        assert!(stderr_str(&sym_out).contains("not a regular file"));
        assert_eq!(fs::read_to_string(&out_file).unwrap(), forced_bytes);
    }

    // 5. Upstream analysis/budget failure never creates a new `-o` file or touches an existing one.
    let never_created = dir.path.join("never.qasm");
    let fail_new = run_cli(&dir.path, &["expand", "bad.qasm", "-o", "never.qasm"]);
    assert_eq!(fail_new.status.code(), Some(1));
    assert!(!never_created.exists());

    let fail_existing = run_cli(
        &dir.path,
        &["expand", "bad.qasm", "-f", "-o", "canonical.qasm"],
    );
    assert_eq!(fail_existing.status.code(), Some(1));
    assert_eq!(fs::read_to_string(&out_file).unwrap(), forced_bytes);

    let fail_budget = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "1000001",
            "-f",
            "-o",
            "canonical.qasm",
        ],
    );
    assert_eq!(fail_budget.status.code(), Some(4));
    assert_eq!(fs::read_to_string(&out_file).unwrap(), forced_bytes);

    // 6. Writing `stats` and `sample` to files succeeds cleanly.
    let stats_file = dir.path.join("stats.txt");
    let st = run_cli(&dir.path, &["stats", "bell.qasm", "-o", "stats.txt"]);
    assert_eq!(st.status.code(), Some(0), "{}", stderr_str(&st));
    assert!(st.stdout.is_empty());
    assert!(
        fs::read_to_string(&stats_file)
            .unwrap()
            .contains("depth: 3\n")
    );

    let sample_file = dir.path.join("sample.txt");
    let sm = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "32",
            "--seed",
            "9",
            "-o",
            "sample.txt",
        ],
    );
    assert_eq!(sm.status.code(), Some(0), "{}", stderr_str(&sm));
    assert!(sm.stdout.is_empty());
    let sample_text = fs::read_to_string(&sample_file).unwrap();
    assert_eq!(
        parse_sample_counts(&sample_text)
            .iter()
            .map(|(_, n)| *n)
            .sum::<u64>(),
        32
    );
}

// ---------------------------------------------------------------------------
// M5: Shared inline config, `stats --inline` / `--basis u,cx`, and `decompose`
// ---------------------------------------------------------------------------

#[test]
fn stats_distinguishes_calls_inline_and_basis_u_cx_including_opaque_and_gphase() {
    let dir = TempDir::new("stats-modes");
    let custom_pair = "\
OPENQASM 2.0;
include \"qelib1.inc\";
gate pair a, b { h a; cx a, b; }
qreg q[2];
creg c[2];
pair q[0], q[1];
measure q -> c;
";
    dir.write("pair.qasm", custom_pair);

    let calls = run_cli(&dir.path, &["stats", "pair.qasm"]);
    assert_eq!(calls.status.code(), Some(0), "{}", stderr_str(&calls));
    let calls_out = stdout_str(&calls);
    assert!(calls_out.contains("mode: calls\n"), "{calls_out}");
    assert!(calls_out.contains("  single_qubit: 0\n"), "{calls_out}");
    assert!(calls_out.contains("  two_qubit: 1\n"), "{calls_out}");
    assert!(calls_out.contains("  composite pair: 1\n"), "{calls_out}");
    assert!(calls_out.contains("depth: 2\n"), "{calls_out}");

    let inlined = run_cli(&dir.path, &["stats", "--inline", "pair.qasm"]);
    assert_eq!(inlined.status.code(), Some(0), "{}", stderr_str(&inlined));
    let inlined_out = stdout_str(&inlined);
    assert!(inlined_out.contains("mode: inline\n"), "{inlined_out}");
    assert!(inlined_out.contains("  single_qubit: 1\n"), "{inlined_out}");
    assert!(inlined_out.contains("  two_qubit: 1\n"), "{inlined_out}");
    assert!(!inlined_out.contains("composite"), "{inlined_out}");
    assert!(inlined_out.contains("  standard cx: 1\n"), "{inlined_out}");
    assert!(inlined_out.contains("  standard h: 1\n"), "{inlined_out}");
    assert!(inlined_out.contains("depth: 3\n"), "{inlined_out}");

    let basis = run_cli(&dir.path, &["stats", "--basis", "u,cx", "pair.qasm"]);
    assert_eq!(basis.status.code(), Some(0), "{}", stderr_str(&basis));
    let basis_out = stdout_str(&basis);
    assert!(basis_out.contains("mode: u_cx\n"), "{basis_out}");
    assert!(basis_out.contains("  single_qubit: 1\n"), "{basis_out}");
    assert!(basis_out.contains("  two_qubit: 1\n"), "{basis_out}");
    assert!(basis_out.contains("  standard cx: 1\n"), "{basis_out}");
    assert!(basis_out.contains("  standard u: 1\n"), "{basis_out}");
    assert!(!basis_out.contains("standard h:"), "{basis_out}");
    assert!(basis_out.contains("depth: 3\n"), "{basis_out}");

    // Opaque gates are preserved under `calls` and `--inline`, but rejected under `--basis u,cx`.
    let with_opaque = "\
OPENQASM 2.0;
include \"qelib1.inc\";
opaque blackbox a;
gate wrap a { blackbox a; h a; }
qreg q[1];
wrap q[0];
";
    dir.write("opaque.qasm", with_opaque);

    let op_inline = run_cli(&dir.path, &["stats", "--inline", "opaque.qasm"]);
    assert_eq!(
        op_inline.status.code(),
        Some(0),
        "{}",
        stderr_str(&op_inline)
    );
    let op_inline_out = stdout_str(&op_inline);
    assert!(
        op_inline_out.contains("  opaque blackbox: 1\n"),
        "{op_inline_out}"
    );
    assert!(
        op_inline_out.contains("  standard h: 1\n"),
        "{op_inline_out}"
    );

    let op_basis = run_cli(&dir.path, &["stats", "--basis", "u,cx", "opaque.qasm"]);
    assert_eq!(op_basis.status.code(), Some(1));
    assert!(op_basis.stdout.is_empty());
    assert!(
        stderr_str(&op_basis).contains("IRI004"),
        "{}",
        stderr_str(&op_basis)
    );

    // Basis stats execute purely in IR without tripping QASM 2 phase export restrictions.
    let phase_src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
rz(pi/2) q[0];
";
    let phase_stats = run_cli_with_stdin(
        &dir.path,
        &["stats", "--basis", "u,cx", "-"],
        phase_src.as_bytes(),
    );
    assert_eq!(
        phase_stats.status.code(),
        Some(0),
        "{}",
        stderr_str(&phase_stats)
    );
    let phase_out = stdout_str(&phase_stats);
    assert!(phase_out.contains("mode: u_cx\n"), "{phase_out}");
    assert!(phase_out.contains("  standard gphase: 1\n"), "{phase_out}");
    assert!(phase_out.contains("  standard u: 2\n"), "{phase_out}");
    assert!(phase_out.contains("  single_qubit: 2\n"), "{phase_out}");
    assert!(phase_out.contains("total_ops: 3\n"), "{phase_out}");
}

#[test]
fn decompose_inline_only_and_basis_preserve_dynamic_semantics_and_protect_files() {
    let dir = TempDir::new("decompose-modes");

    // Dynamic circuit with custom composite gate, mid-circuit measure, reset, and classical feedback.
    let dynamic_circuit = "\
OPENQASM 2.0;
include \"qelib1.inc\";
gate prep a, b { h a; cx a, b; }
gate flip_if_needed a { x a; }
qreg q[2];
creg c[2];
prep q[0], q[1];
measure q[0] -> c[0];
if (c == 1) flip_if_needed q[1];
reset q[0];
measure q[1] -> c[1];
";
    dir.write("dyn.qasm", dynamic_circuit);

    let baseline_sample = run_cli(
        &dir.path,
        &["sample", "dyn.qasm", "--shots", "512", "--seed", "77"],
    );
    assert_eq!(
        baseline_sample.status.code(),
        Some(0),
        "{}",
        stderr_str(&baseline_sample)
    );
    let baseline_counts = parse_sample_counts(&stdout_str(&baseline_sample));
    // Whenever q[0] measured 1 (c[0]=1), q[1] was flipped from 1 to 0 -> c[1]=0 always!
    for (bits, _) in &baseline_counts {
        assert!(
            bits == "00" || bits == "01",
            "unexpected dynamic outcome: {bits}"
        );
    }

    // 1. Default (`--inline-only`) eliminates custom composite gates and passes strict check.
    let dec_inline = run_cli(&dir.path, &["decompose", "dyn.qasm", "-o", "inlined.qasm"]);
    assert_eq!(
        dec_inline.status.code(),
        Some(0),
        "{}",
        stderr_str(&dec_inline)
    );
    assert!(dec_inline.stdout.is_empty());
    assert!(dec_inline.stderr.is_empty());

    let inlined_src = fs::read_to_string(dir.path.join("inlined.qasm")).unwrap();
    assert!(!inlined_src.contains("gate prep"), "{inlined_src}");
    assert!(
        !inlined_src.contains("gate flip_if_needed"),
        "{inlined_src}"
    );

    let chk_inline = run_cli(&dir.path, &["check", "--strict", "inlined.qasm"]);
    assert_eq!(
        chk_inline.status.code(),
        Some(0),
        "{}",
        stderr_str(&chk_inline)
    );

    let sample_inline = run_cli(
        &dir.path,
        &["sample", "inlined.qasm", "--shots", "512", "--seed", "77"],
    );
    assert_eq!(
        sample_inline.status.code(),
        Some(0),
        "{}",
        stderr_str(&sample_inline)
    );
    assert_eq!(
        parse_sample_counts(&stdout_str(&sample_inline)),
        baseline_counts
    );

    // 2. `--basis u,cx` eliminates all non-primitive gate declarations and passes strict check.
    let dec_basis = run_cli(
        &dir.path,
        &[
            "decompose",
            "dyn.qasm",
            "--basis",
            "u,cx",
            "-o",
            "basis.qasm",
        ],
    );
    assert_eq!(
        dec_basis.status.code(),
        Some(0),
        "{}",
        stderr_str(&dec_basis)
    );
    assert!(dec_basis.stderr.is_empty());

    let basis_src = fs::read_to_string(dir.path.join("basis.qasm")).unwrap();
    assert!(!basis_src.contains("include "), "{basis_src}");
    assert!(!basis_src.contains("gate "), "{basis_src}");
    assert!(basis_src.contains("U("), "{basis_src}");
    assert!(basis_src.contains("CX "), "{basis_src}");

    let chk_basis = run_cli(&dir.path, &["check", "--strict", "basis.qasm"]);
    assert_eq!(
        chk_basis.status.code(),
        Some(0),
        "{}",
        stderr_str(&chk_basis)
    );

    let sample_basis = run_cli(
        &dir.path,
        &["sample", "basis.qasm", "--shots", "512", "--seed", "77"],
    );
    assert_eq!(
        sample_basis.status.code(),
        Some(0),
        "{}",
        stderr_str(&sample_basis)
    );
    assert_eq!(
        parse_sample_counts(&stdout_str(&sample_basis)),
        baseline_counts
    );

    // 3. Opaque gates survive `--inline-only`, but are rejected by `--basis u,cx` even with `--allow-phase-loss`.
    let opaque_src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
opaque custom_op(theta) a;
gate wrap a { custom_op(pi/4) a; }
qreg q[1];
wrap q[0];
";
    dir.write("op.qasm", opaque_src);

    let op_inline = run_cli(&dir.path, &["decompose", "--inline-only", "op.qasm"]);
    assert_eq!(
        op_inline.status.code(),
        Some(0),
        "{}",
        stderr_str(&op_inline)
    );
    let op_inline_src = stdout_str(&op_inline);
    assert!(
        op_inline_src.contains("opaque custom_op"),
        "{op_inline_src}"
    );
    assert!(!op_inline_src.contains("gate wrap"), "{op_inline_src}");
    let chk_op = run_cli_with_stdin(
        &dir.path,
        &["check", "--strict", "-"],
        op_inline_src.as_bytes(),
    );
    assert_eq!(chk_op.status.code(), Some(0), "{}", stderr_str(&chk_op));

    let op_basis_out = dir.path.join("op_basis.qasm");
    let op_basis = run_cli(
        &dir.path,
        &[
            "decompose",
            "--basis",
            "u,cx",
            "--allow-phase-loss",
            "-o",
            "op_basis.qasm",
            "op.qasm",
        ],
    );
    assert_eq!(op_basis.status.code(), Some(1));
    assert!(stderr_str(&op_basis).contains("IRI004"));
    assert!(!op_basis_out.exists());

    // 4. File overwrite & self-overwrite protection on `decompose`.
    let refuse_existing = run_cli(&dir.path, &["decompose", "dyn.qasm", "-o", "basis.qasm"]);
    assert_eq!(refuse_existing.status.code(), Some(3));
    assert!(stderr_str(&refuse_existing).contains("already exists"));

    let refuse_self = run_cli(
        &dir.path,
        &["decompose", "dyn.qasm", "-f", "-o", "dyn.qasm"],
    );
    assert_eq!(refuse_self.status.code(), Some(3));
    assert!(stderr_str(&refuse_self).contains("refusing to overwrite input file"));
    assert_eq!(
        fs::read_to_string(dir.path.join("dyn.qasm")).unwrap(),
        dynamic_circuit
    );

    let force_overwrite = run_cli(
        &dir.path,
        &[
            "decompose",
            "--inline-only",
            "dyn.qasm",
            "-f",
            "-o",
            "basis.qasm",
        ],
    );
    assert_eq!(
        force_overwrite.status.code(),
        Some(0),
        "{}",
        stderr_str(&force_overwrite)
    );
    assert_eq!(
        fs::read_to_string(dir.path.join("basis.qasm")).unwrap(),
        inlined_src
    );
}

#[test]
fn decompose_phase_loss_requires_explicit_flag_emits_lq2w001_and_survives_quiet() {
    let dir = TempDir::new("decompose-phase");
    let rz_src = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[1];
rz(pi/2) q[0];
";
    dir.write("rz.qasm", rz_src);

    // Default refuses unrepresentable uncontrolled global phase without creating `-o`.
    let blocked_out = dir.path.join("rz_out.qasm");
    let fail = run_cli(
        &dir.path,
        &["decompose", "--inline-only", "rz.qasm", "-o", "rz_out.qasm"],
    );
    assert_eq!(fail.status.code(), Some(1));
    assert!(fail.stdout.is_empty());
    let fail_err = stderr_str(&fail);
    assert!(fail_err.contains("LQ2102"), "{fail_err}");
    assert!(fail_err.contains("--allow-phase-loss"), "{fail_err}");
    assert!(
        !blocked_out.exists(),
        "must not leave output file on phase error"
    );

    // Explicit `--allow-phase-loss` succeeds and emits `LQ2W001` with source location and summary.
    let ok = run_cli(
        &dir.path,
        &[
            "decompose",
            "--inline-only",
            "--allow-phase-loss",
            "rz.qasm",
        ],
    );
    assert_eq!(ok.status.code(), Some(0), "{}", stderr_str(&ok));
    let ok_err = stderr_str(&ok);
    assert!(ok_err.contains("warning[LQ2W001]"), "{ok_err}");
    assert!(ok_err.contains("rz.qasm:4:"), "{ok_err}");
    assert!(ok_err.contains("1 warning emitted"), "{ok_err}");

    let recheck = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], &ok.stdout);
    assert_eq!(recheck.status.code(), Some(0), "{}", stderr_str(&recheck));

    // `--quiet` hides only the summary line while retaining the `LQ2W001` phase-loss warning.
    let quiet = run_cli(
        &dir.path,
        &[
            "decompose",
            "--inline-only",
            "--allow-phase-loss",
            "--quiet",
            "rz.qasm",
        ],
    );
    assert_eq!(quiet.status.code(), Some(0), "{}", stderr_str(&quiet));
    let quiet_err = stderr_str(&quiet);
    assert!(quiet_err.contains("warning[LQ2W001]"), "{quiet_err}");
    assert!(
        !quiet_err.contains("warning emitted"),
        "quiet must suppress summary line: {quiet_err}"
    );
}

// ---------------------------------------------------------------------------
// M6: Strict RFC 8259 JSON v1 (`check`, `stats`, `sample`) & Section 1.1 walkthrough
// ---------------------------------------------------------------------------

#[test]
fn strict_json_test_parser_rejects_malformed_rfc8259_inputs() {
    for bad in [
        "",
        "{",
        "[1,]",
        "{\"a\":1,}",
        "{\"a\":1,\"a\":2}",
        "{'a':1}",
        "{\"a\":01}",
        "{\"a\":\"raw\nnewline\"}",
        "{\"a\":\"raw\x00nul\"}",
        "{\"a\":\"\\x1b\"}",
        "{\"a\":\"\\uD800\"}",
        "{\"a\":1} trailing",
    ] {
        assert!(
            parse_json_strict(bad).is_err(),
            "strict parser must reject `{bad}`"
        );
    }
    let valid = parse_json_strict("{\"k\":\"a\\\"b\\\\c\\u001b\\uD83D\\uDE00\"}").unwrap();
    assert_eq!(valid.field("k").as_str(), "a\"b\\c\x1b😀");
}

#[test]
fn check_json_v1_validates_schema_order_utf8_offsets_escaping_no_ansi_and_budget_codes() {
    let dir = TempDir::new("check-json");

    // 1. Single valid file.
    dir.write("bell.qasm", BELL_QASM);
    let ok_single = run_cli(
        &dir.path,
        &["check", "--strict", "--format", "json", "bell.qasm"],
    );
    assert_eq!(ok_single.status.code(), Some(0));
    assert!(ok_single.stderr.is_empty());
    let doc = parse_json_stdout(&ok_single);
    assert_eq!(doc.field("schema_version").as_u64(), 1);
    assert_eq!(doc.field("command").as_str(), "check");
    assert!(doc.field("ok").as_bool());
    let results = doc.field("results").as_array();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].field("input").as_str(), "bell.qasm");
    assert!(results[0].field("ok").as_bool());
    assert!(results[0].field("diagnostics").as_array().is_empty());
    assert!(results[0].field("data").is_null());

    // 2. Non-ASCII source, quote/backslash filename, secondary label, and `--color always` (no ANSI).
    // Line 1: "// 中文😀\n" -> 3 + 6 + 4 + 1 = 14 bytes
    // Line 2: "qreg q[2];\n" -> 11 bytes (bytes 14..25)
    // Line 3: "h q[5];\n" -> `q[5]` at line 3, col 3
    let non_ascii_src = "// 中文😀\nOPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh q[5];\n";
    #[cfg(unix)]
    let special_file = "quote\"file\\test.qasm";
    #[cfg(not(unix))]
    let special_file = "utf8_test.qasm";
    dir.write(special_file, non_ascii_src);

    let utf8_out = run_cli(
        &dir.path,
        &[
            "check",
            "--color",
            "always",
            "--format",
            "json",
            special_file,
        ],
    );
    assert_eq!(utf8_out.status.code(), Some(1));
    assert!(utf8_out.stderr.is_empty());
    let utf8_doc = parse_json_stdout(&utf8_out);
    assert!(!utf8_doc.field("ok").as_bool());
    let item = &utf8_doc.field("results").as_array()[0];
    assert_eq!(item.field("input").as_str(), special_file);
    assert!(!item.field("ok").as_bool());
    assert!(item.field("data").is_null());
    let diags = item.field("diagnostics").as_array();
    assert!(!diags.is_empty());
    let d0 = &diags[0];
    assert_eq!(d0.field("severity").as_str(), "error");
    assert_eq!(d0.field("code").as_str(), "Q2S007");
    let labels = d0.field("labels").as_array();
    assert!(!labels.is_empty());
    let primary = &labels[0];
    assert_eq!(primary.field("file").as_str(), special_file);
    assert_eq!(primary.field("style").as_str(), "primary");
    assert_eq!(primary.field("line").as_u64(), 5);
    let start = primary.field("start_byte").as_u64() as usize;
    let end = primary.field("end_byte").as_u64() as usize;
    assert!(start < end && end <= non_ascii_src.len());
    // Byte offset accounts for multi-byte UTF-8 comment on line 1 (`// 中文😀\n` == 14 bytes).
    assert!(start >= 14, "expected UTF-8 byte offset >= 14, got {start}");
    assert!(
        non_ascii_src[start..end].contains('5'),
        "span slice was `{}`",
        &non_ascii_src[start..end]
    );
    assert!(primary.field("column").as_u64() >= 1);

    // 3. Multi-file order + warning preservation under `--deny-warnings` + exit priority `3 > 1 > 0`.
    let warn_src = "OPENQASM 2.0;\nqreg q[2];\nbarrier q[0], q[0];\n"; // relaxed: Q2S016 warning
    dir.write("warn.qasm", warn_src);

    let multi = run_cli(
        &dir.path,
        &[
            "check",
            "--relaxed",
            "--deny-warnings",
            "--format",
            "json",
            "bell.qasm",
            "warn.qasm",
            special_file,
            "missing.qasm",
        ],
    );
    assert_eq!(multi.status.code(), Some(3));
    assert!(multi.stderr.is_empty());
    let multi_doc = parse_json_stdout(&multi);
    assert!(!multi_doc.field("ok").as_bool());
    let items = multi_doc.field("results").as_array();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].field("input").as_str(), "bell.qasm");
    assert!(items[0].field("ok").as_bool());

    // `warn.qasm`: denied warning marks `ok: false` while preserving `severity: "warning"`.
    assert_eq!(items[1].field("input").as_str(), "warn.qasm");
    assert!(!items[1].field("ok").as_bool());
    let warn_diags = items[1].field("diagnostics").as_array();
    assert!(!warn_diags.is_empty());
    assert_eq!(warn_diags[0].field("severity").as_str(), "warning");

    assert_eq!(items[2].field("input").as_str(), special_file);
    assert!(!items[2].field("ok").as_bool());

    assert_eq!(items[3].field("input").as_str(), "missing.qasm");
    assert!(!items[3].field("ok").as_bool());
    let miss_diags = items[3].field("diagnostics").as_array();
    assert_eq!(miss_diags.len(), 1);
    assert_eq!(miss_diags[0].field("severity").as_str(), "error");
    assert!(miss_diags[0].field("code").is_null());
    assert!(miss_diags[0].field("labels").as_array().is_empty());

    // 4. Frontend budget code `Q2I004` (exceeding 256 include expansions) returns exit 4 + valid JSON.
    dir.write("leaf.inc", "gate g_leaf a { U(0,0,0) a; }\n");
    let mut spam = String::from("OPENQASM 2.0;\n");
    for _ in 0..260 {
        spam.push_str("include \"leaf.inc\";\n");
    }
    dir.write("too_many_includes.qasm", &spam);

    let budget_out = run_cli(
        &dir.path,
        &["check", "--format", "json", "too_many_includes.qasm"],
    );
    assert_eq!(budget_out.status.code(), Some(4));
    assert!(budget_out.stderr.is_empty());
    let budget_doc = parse_json_stdout(&budget_out);
    assert!(!budget_doc.field("ok").as_bool());
    let budget_diags = budget_doc.field("results").as_array()[0]
        .field("diagnostics")
        .as_array();
    assert!(
        budget_diags
            .iter()
            .any(|d| d.field("code").as_str() == "Q2I004"),
        "expected Q2I004 in {budget_diags:?}"
    );
}

#[test]
fn stats_json_v1_validates_all_fields_modes_dynamic_depth_file_output_and_failures() {
    let dir = TempDir::new("stats-json");
    dir.write("bell.qasm", BELL_QASM);

    // 1. Bell baseline JSON v1 (all 16 fields).
    let out = run_cli(&dir.path, &["stats", "bell.qasm", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let doc = parse_json_stdout(&out);
    assert_eq!(doc.field("schema_version").as_u64(), 1);
    assert_eq!(doc.field("command").as_str(), "stats");
    assert!(doc.field("ok").as_bool());
    let item = &doc.field("results").as_array()[0];
    assert_eq!(item.field("input").as_str(), "bell.qasm");
    assert!(item.field("ok").as_bool());
    assert!(item.field("diagnostics").as_array().is_empty());

    let data = item.field("data");
    assert_eq!(data.field("mode").as_str(), "calls");
    assert_eq!(data.field("profile").as_str(), "static");
    assert_eq!(data.field("num_qubits").as_u64(), 2);
    assert_eq!(data.field("num_clbits").as_u64(), 2);
    assert_eq!(data.field("num_qregs").as_u64(), 1);
    assert_eq!(data.field("num_vars").as_u64(), 1);
    assert_eq!(data.field("total_ops").as_u64(), 4);
    assert_eq!(data.field("single_qubit_gates").as_u64(), 1);
    assert_eq!(data.field("two_qubit_gates").as_u64(), 1);
    assert_eq!(data.field("multi_qubit_gates").as_u64(), 0);
    assert_eq!(data.field("measure_count").as_u64(), 2);
    assert_eq!(data.field("reset_count").as_u64(), 0);
    assert_eq!(data.field("barrier_count").as_u64(), 0);
    assert_eq!(data.field("control_flow_ops").as_u64(), 0);
    let gate_counts = data.field("gate_counts").as_array();
    assert_eq!(gate_counts.len(), 2);
    assert_eq!(gate_counts[0].field("kind").as_str(), "standard");
    assert_eq!(gate_counts[0].field("name").as_str(), "cx");
    assert_eq!(gate_counts[0].field("count").as_u64(), 1);
    assert_eq!(gate_counts[1].field("kind").as_str(), "standard");
    assert_eq!(gate_counts[1].field("name").as_str(), "h");
    assert_eq!(gate_counts[1].field("count").as_u64(), 1);
    let depth = data.field("depth");
    assert_eq!(depth.field("kind").as_str(), "exact");
    assert_eq!(depth.field("value").as_u64(), 3);

    // 2. Dynamic depth + all three gate_counts[].kind values (`composite`, `opaque`, `standard`).
    let rich = "\
OPENQASM 2.0;
include \"qelib1.inc\";
opaque my_op a;
gate my_comp a { h a; }
qreg q[1];
creg c[1];
my_comp q[0];
my_op q[0];
measure q[0] -> c[0];
if (c == 1) x q[0];
";
    let rich_out = run_cli_with_stdin(
        &dir.path,
        &["stats", "--format", "json", "-"],
        rich.as_bytes(),
    );
    assert_eq!(rich_out.status.code(), Some(0));
    assert!(rich_out.stderr.is_empty());
    let rich_doc = parse_json_stdout(&rich_out);
    let rich_data = rich_doc.field("results").as_array()[0].field("data");
    assert_eq!(rich_data.field("profile").as_str(), "dynamic_feedback");
    assert_eq!(rich_data.field("depth").field("kind").as_str(), "dynamic");
    assert!(rich_data.field("depth").field("value").is_null());
    let kinds: Vec<(&str, &str)> = rich_data
        .field("gate_counts")
        .as_array()
        .iter()
        .map(|g| (g.field("kind").as_str(), g.field("name").as_str()))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("composite", "my_comp"),
            ("opaque", "my_op"),
            ("standard", "x"),
        ]
    );

    // 3. Failure payloads (opaque rejected under `--basis u,cx`, and missing file) stay valid JSON.
    let fail_basis = run_cli_with_stdin(
        &dir.path,
        &["stats", "--basis", "u,cx", "--format", "json", "-"],
        rich.as_bytes(),
    );
    assert_eq!(fail_basis.status.code(), Some(1));
    assert!(fail_basis.stderr.is_empty());
    let fail_doc = parse_json_stdout(&fail_basis);
    assert!(!fail_doc.field("ok").as_bool());
    let fail_item = &fail_doc.field("results").as_array()[0];
    assert!(fail_item.field("data").is_null());
    assert!(
        fail_item
            .field("diagnostics")
            .as_array()
            .iter()
            .any(|d| d.field("code").as_str() == "IRI004")
    );

    let missing = run_cli(&dir.path, &["stats", "--format", "json", "nope.qasm"]);
    assert_eq!(missing.status.code(), Some(3));
    assert!(missing.stderr.is_empty());
    let miss_doc = parse_json_stdout(&missing);
    assert!(!miss_doc.field("ok").as_bool());
    assert_eq!(
        miss_doc.field("results").as_array()[0]
            .field("input")
            .as_str(),
        "nope.qasm"
    );

    // 4. `-o out.json` writes valid JSON to disk.
    let to_file = run_cli(
        &dir.path,
        &[
            "stats",
            "bell.qasm",
            "--basis",
            "u,cx",
            "--format",
            "json",
            "-o",
            "stats.json",
        ],
    );
    assert_eq!(to_file.status.code(), Some(0));
    assert!(to_file.stdout.is_empty());
    assert!(to_file.stderr.is_empty());
    let saved = fs::read_to_string(dir.path.join("stats.json")).unwrap();
    let parsed_saved = parse_json_strict(&saved).unwrap();
    assert_eq!(
        parsed_saved.field("results").as_array()[0]
            .field("data")
            .field("mode")
            .as_str(),
        "u_cx"
    );
}

#[test]
fn sample_json_v1_validates_max_u64_seed_stabilizer_zero_clbits_and_failures() {
    let dir = TempDir::new("sample-json");
    dir.write("bell.qasm", BELL_QASM);

    // 1. Bell with `u64::MAX` seed -> serialized as decimal string `"18446744073709551615"`.
    let out = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "2048",
            "--seed",
            "18446744073709551615",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let doc = parse_json_stdout(&out);
    assert_eq!(doc.field("schema_version").as_u64(), 1);
    assert_eq!(doc.field("command").as_str(), "sample");
    assert!(doc.field("ok").as_bool());
    let item = &doc.field("results").as_array()[0];
    assert_eq!(item.field("input").as_str(), "bell.qasm");
    assert!(item.field("ok").as_bool());
    assert!(item.field("diagnostics").as_array().is_empty());

    let data = item.field("data");
    assert_eq!(data.field("shots").as_u64(), 2048);
    assert_eq!(data.field("seed").as_str(), "18446744073709551615");
    assert_eq!(data.field("method").as_str(), "statevector");
    assert!(!data.field("algorithm").as_str().is_empty());
    assert_eq!(data.field("rng").as_str(), "philox4x32-10-v1");
    assert_eq!(data.field("precision").as_str(), "double");
    assert_eq!(data.field("threads").as_u64(), 1);
    assert_eq!(data.field("num_qubits").as_u64(), 2);
    assert_eq!(data.field("execution_width").as_u64(), 2);
    assert_eq!(data.field("evolutions").as_u64(), 1);

    let layout = data.field("layout").as_array();
    assert_eq!(layout.len(), 1);
    assert_eq!(layout[0].field("name").as_str(), "c");
    assert_eq!(layout[0].field("offset").as_u64(), 0);
    assert_eq!(layout[0].field("width").as_u64(), 2);

    let counts = data.field("counts").as_object();
    let mut sum = 0u64;
    for (bits, val) in counts {
        assert!(
            bits == "00" || bits == "11",
            "unexpected Bell bitstring `{bits}`"
        );
        sum += val.as_u64();
    }
    assert_eq!(sum, 2048);

    // 2. Stabilizer backend in JSON mode.
    let stab = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--method",
            "stabilizer",
            "--shots",
            "128",
            "--seed",
            "42",
            "--format",
            "json",
        ],
    );
    assert_eq!(stab.status.code(), Some(0));
    assert!(stab.stderr.is_empty());
    let stab_data = parse_json_stdout(&stab).field("results").as_array()[0]
        .field("data")
        .clone();
    assert_eq!(stab_data.field("method").as_str(), "stabilizer");
    assert_eq!(stab_data.field("seed").as_str(), "42");
    assert_eq!(stab_data.field("algorithm").as_str(), "stabilizer");

    // 3. No-measurement / zero-clbit circuit: empty key `""`, empty `layout`, empty `diagnostics`, empty `stderr`.
    let no_meas = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n";
    let empty_clbits = run_cli_with_stdin(
        &dir.path,
        &["sample", "--shots", "16", "--format", "json", "-"],
        no_meas.as_bytes(),
    );
    assert_eq!(empty_clbits.status.code(), Some(0));
    assert!(
        empty_clbits.stderr.is_empty(),
        "JSON mode must not emit no-measurement note to stderr: {}",
        stderr_str(&empty_clbits)
    );
    let empty_doc = parse_json_stdout(&empty_clbits);
    let empty_item = &empty_doc.field("results").as_array()[0];
    assert!(
        empty_item.field("diagnostics").as_array().is_empty(),
        "JSON mode must not mix no-measurement hint into diagnostics"
    );
    let empty_data = empty_item.field("data");
    assert!(empty_data.field("layout").as_array().is_empty());
    let empty_counts = empty_data.field("counts").as_object();
    assert_eq!(empty_counts.len(), 1);
    assert_eq!(empty_counts.get("").unwrap().as_u64(), 16);

    // 4. Simulator budget error (`--shots 1000001` -> exit 4) and stabilizer rejection (exit 1) emit valid JSON.
    let over_shots = run_cli(
        &dir.path,
        &[
            "sample",
            "bell.qasm",
            "--shots",
            "1000001",
            "--format",
            "json",
        ],
    );
    assert_eq!(over_shots.status.code(), Some(4));
    assert!(over_shots.stderr.is_empty());
    let over_doc = parse_json_stdout(&over_shots);
    assert!(!over_doc.field("ok").as_bool());
    let over_item = &over_doc.field("results").as_array()[0];
    assert!(over_item.field("data").is_null());
    assert!(
        over_item
            .field("diagnostics")
            .as_array()
            .iter()
            .any(|d| d.field("code").as_str() == "SIM002")
    );

    let non_clifford = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\ncreg c[1];\nt q[0];\nmeasure q -> c;\n";
    let rej = run_cli_with_stdin(
        &dir.path,
        &["sample", "--method", "stabilizer", "--format", "json", "-"],
        non_clifford.as_bytes(),
    );
    assert_eq!(rej.status.code(), Some(1));
    assert!(rej.stderr.is_empty());
    let rej_doc = parse_json_stdout(&rej);
    assert!(!rej_doc.field("ok").as_bool());
    assert!(
        rej_doc.field("results").as_array()[0]
            .field("data")
            .is_null()
    );
}

#[test]
fn end_to_end_section_1_1_six_command_bell_walkthrough() {
    let dir = TempDir::new("section-1-1");
    dir.write("bell.qasm", BELL_QASM);

    // 1. qasmkit check --strict bell.qasm
    let s1 = run_cli(&dir.path, &["check", "--strict", "bell.qasm"]);
    assert_eq!(s1.status.code(), Some(0), "{}", stderr_str(&s1));
    assert!(s1.stdout.is_empty());
    assert!(s1.stderr.is_empty());

    // 2. qasmkit stats bell.qasm
    let s2 = run_cli(&dir.path, &["stats", "bell.qasm"]);
    assert_eq!(s2.status.code(), Some(0), "{}", stderr_str(&s2));
    let s2_out = stdout_str(&s2);
    assert!(s2_out.contains("qubits: 2 (qregs: 1)\n"), "{s2_out}");
    assert!(s2_out.contains("clbits: 2 (vars: 1)\n"), "{s2_out}");
    assert!(s2_out.contains("  single_qubit: 1\n"), "{s2_out}");
    assert!(s2_out.contains("  two_qubit: 1\n"), "{s2_out}");
    assert!(s2_out.contains("  measure: 2\n"), "{s2_out}");
    assert!(s2_out.contains("depth: 3\n"), "{s2_out}");

    // 3. qasmkit sample bell.qasm --shots 4096 --seed 42
    let s3 = run_cli(
        &dir.path,
        &["sample", "bell.qasm", "--shots", "4096", "--seed", "42"],
    );
    assert_eq!(s3.status.code(), Some(0), "{}", stderr_str(&s3));
    let s3_counts = parse_sample_counts(&stdout_str(&s3));
    assert_eq!(s3_counts.iter().map(|(_, n)| *n).sum::<u64>(), 4096);
    for (bits, _) in &s3_counts {
        assert!(
            bits == "00" || bits == "11",
            "unexpected bitstring `{bits}`"
        );
    }

    // 4. qasmkit normalize bell.qasm -o canonical.qasm
    let s4 = run_cli(
        &dir.path,
        &["normalize", "bell.qasm", "-o", "canonical.qasm"],
    );
    assert_eq!(s4.status.code(), Some(0), "{}", stderr_str(&s4));
    assert!(
        fs::read_to_string(dir.path.join("canonical.qasm"))
            .unwrap()
            .contains("include \"qelib1.inc\";")
    );

    // 5. qasmkit expand bell.qasm | qasmkit check --strict -
    let s5_expand = run_cli(&dir.path, &["expand", "bell.qasm"]);
    assert_eq!(
        s5_expand.status.code(),
        Some(0),
        "{}",
        stderr_str(&s5_expand)
    );
    let s5_check = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], &s5_expand.stdout);
    assert_eq!(s5_check.status.code(), Some(0), "{}", stderr_str(&s5_check));

    // 6. qasmkit decompose bell.qasm --basis u,cx -o basis.qasm
    let s6 = run_cli(
        &dir.path,
        &[
            "decompose",
            "bell.qasm",
            "--basis",
            "u,cx",
            "-o",
            "basis.qasm",
        ],
    );
    assert_eq!(s6.status.code(), Some(0), "{}", stderr_str(&s6));
    assert!(s6.stderr.is_empty());

    // 7. qasmkit stats basis.qasm --format json
    let s7 = run_cli(&dir.path, &["stats", "basis.qasm", "--format", "json"]);
    assert_eq!(s7.status.code(), Some(0), "{}", stderr_str(&s7));
    assert!(s7.stderr.is_empty());
    let s7_doc = parse_json_stdout(&s7);
    assert!(s7_doc.field("ok").as_bool());
    let s7_data = s7_doc.field("results").as_array()[0].field("data");
    assert_eq!(s7_data.field("num_qubits").as_u64(), 2);
    assert_eq!(s7_data.field("num_clbits").as_u64(), 2);
    assert_eq!(s7_data.field("single_qubit_gates").as_u64(), 1);
    assert_eq!(s7_data.field("two_qubit_gates").as_u64(), 1);
    assert_eq!(s7_data.field("measure_count").as_u64(), 2);
    assert_eq!(s7_data.field("depth").field("kind").as_str(), "exact");
    assert_eq!(s7_data.field("depth").field("value").as_u64(), 3);
    let s7_gates = s7_data.field("gate_counts").as_array();
    assert_eq!(s7_gates.len(), 2);
    assert_eq!(s7_gates[0].field("name").as_str(), "cx");
    assert_eq!(s7_gates[1].field("name").as_str(), "u");
}

#[test]
fn json_errors_never_create_or_replace_files_even_with_force() {
    let dir = TempDir::new("json-preserve");
    dir.write("bad.qasm", [0xff]);
    dir.write("invalid.qasm", "OPENQASM 2.0; qreg q[1]; unknown q;");
    dir.write("out.json", "keep");
    for cmd in ["stats", "sample"] {
        for (input, output, code) in [
            ("bad.qasm", "bad.qasm", 1),
            ("missing.qasm", "missing.qasm", 3),
            ("invalid.qasm", "out.json", 1),
        ] {
            let result = run_cli(
                &dir.path,
                &[cmd, "--format", "json", "-f", "-o", output, input],
            );
            assert_eq!(result.status.code(), Some(code), "{result:?}");
            assert!(!parse_json_stdout(&result).field("ok").as_bool());
            assert!(result.stderr.is_empty());
            assert_eq!(fs::read(dir.path.join("bad.qasm")).unwrap(), [0xff]);
            assert!(!dir.path.join("missing.qasm").exists());
            assert_eq!(fs::read(dir.path.join("out.json")).unwrap(), b"keep");
        }
    }
}

#[test]
fn qasm3_all_commands_and_cross_version_workflow() {
    let dir = TempDir::new("qasm3-cli-e2e");
    dir.write("helper.inc", "gate prep a {\n  h a;\n}\n");
    dir.write(
        "bell3.qasm",
        "\
OPENQASM 3.0;
include \"stdgates.inc\";
include \"helper.inc\";
qubit[2] q;
bit[2] c;
reset q;
prep q[0];
cx q[0], q[1];
c = measure q;
",
    );

    // 1. check (text & json) + mixed QASM 2 / QASM 3 check.
    dir.write(
        "q2.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\ncreg c[1];\nx q[0];\nmeasure q -> c;\n",
    );
    let chk = run_cli(&dir.path, &["check", "--strict", "bell3.qasm", "q2.qasm"]);
    assert_eq!(chk.status.code(), Some(0), "{}", stderr_str(&chk));

    let chk_json = run_cli(&dir.path, &["check", "--format=json", "bell3.qasm"]);
    assert_eq!(chk_json.status.code(), Some(0));
    let root = parse_json_stdout(&chk_json);
    assert!(root.field("results").as_array()[0].field("ok").as_bool());

    // 2. normalize preserves include directives and passes strict check.
    let norm = run_cli(&dir.path, &["normalize", "bell3.qasm"]);
    assert_eq!(norm.status.code(), Some(0), "{}", stderr_str(&norm));
    let norm_src = stdout_str(&norm);
    assert!(norm_src.starts_with("OPENQASM 3.0;\n"), "{norm_src}");
    assert!(norm_src.contains("include \"helper.inc\";"), "{norm_src}");

    // 3. expand inlines helper.inc while keeping stdgates.inc, and passes check without helper.inc.
    let exp = run_cli(&dir.path, &["expand", "bell3.qasm"]);
    assert_eq!(exp.status.code(), Some(0), "{}", stderr_str(&exp));
    let exp_src = stdout_str(&exp);
    assert!(!exp_src.contains("helper.inc"), "{exp_src}");
    assert!(exp_src.contains("gate prep a"), "{exp_src}");
    let exp_check = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], exp_src.as_bytes());
    assert_eq!(
        exp_check.status.code(),
        Some(0),
        "{}",
        stderr_str(&exp_check)
    );

    // 4. stats (text & json) with --inline and --basis u,cx.
    let st = run_cli(
        &dir.path,
        &["stats", "--inline", "--format=json", "bell3.qasm"],
    );
    assert_eq!(st.status.code(), Some(0), "{}", stderr_str(&st));
    let st_data = parse_json_stdout(&st).field("results").as_array()[0]
        .field("data")
        .clone();
    assert_eq!(st_data.field("num_qubits").as_u64(), 2);
    assert_eq!(st_data.field("num_clbits").as_u64(), 2);
    assert_eq!(st_data.field("measure_count").as_u64(), 2);
    assert_eq!(st_data.field("reset_count").as_u64(), 2);

    // 5. sample (statevector & stabilizer) deterministic Bell distribution.
    let smp = run_cli(
        &dir.path,
        &[
            "sample",
            "--shots=64",
            "--seed=7",
            "--method=stabilizer",
            "--format=json",
            "bell3.qasm",
        ],
    );
    assert_eq!(smp.status.code(), Some(0), "{}", stderr_str(&smp));
    let counts = parse_json_stdout(&smp).field("results").as_array()[0]
        .field("data")
        .field("counts")
        .as_object()
        .clone();
    assert!(
        counts.iter().all(|(k, _)| k == "00" || k == "11"),
        "{counts:?}"
    );

    // 6. decompose QASM 3 -> QASM 3 (--basis u,cx) and QASM 3 -> QASM 2 (--target qasm2).
    let dec3 = run_cli(&dir.path, &["decompose", "--basis=u,cx", "bell3.qasm"]);
    assert_eq!(dec3.status.code(), Some(0), "{}", stderr_str(&dec3));
    let dec3_src = stdout_str(&dec3);
    assert!(dec3_src.starts_with("OPENQASM 3.0;\n"), "{dec3_src}");
    let dec3_chk = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], dec3_src.as_bytes());
    assert_eq!(dec3_chk.status.code(), Some(0), "{}", stderr_str(&dec3_chk));

    let dec_to_2 = run_cli(
        &dir.path,
        &[
            "decompose",
            "--target=qasm2",
            "--allow-phase-loss",
            "bell3.qasm",
        ],
    );
    assert_eq!(dec_to_2.status.code(), Some(0), "{}", stderr_str(&dec_to_2));
    let dec2_src = stdout_str(&dec_to_2);
    assert!(dec2_src.starts_with("OPENQASM 2.0;\n"), "{dec2_src}");
    let dec2_chk = run_cli_with_stdin(&dir.path, &["check", "--strict", "-"], dec2_src.as_bytes());
    assert_eq!(dec2_chk.status.code(), Some(0), "{}", stderr_str(&dec2_chk));

    // 7. decompose QASM 2 -> QASM 3 (--target qasm3) adds explicit resets and runs in sample.
    let dec_to_3 = run_cli(&dir.path, &["decompose", "--target=qasm3", "q2.qasm"]);
    assert_eq!(dec_to_3.status.code(), Some(0), "{}", stderr_str(&dec_to_3));
    let q3_from_2 = stdout_str(&dec_to_3);
    assert!(q3_from_2.starts_with("OPENQASM 3.0;\n"), "{q3_from_2}");
    let smp_from_2 = run_cli_with_stdin(
        &dir.path,
        &["sample", "--shots=4", "--seed=7", "-"],
        q3_from_2.as_bytes(),
    );
    assert_eq!(
        smp_from_2.status.code(),
        Some(0),
        "{}",
        stderr_str(&smp_from_2)
    );
    assert!(
        stdout_str(&smp_from_2).contains("  1: 4\n"),
        "{}",
        stdout_str(&smp_from_2)
    );

    // 8. Headerless QASM 3 requires `--lang qasm3`, and uninitialized qubit fails to_ir with Q3C002.
    let uninit = run_cli_with_stdin(
        &dir.path,
        &["sample", "--lang=qasm3", "-"],
        b"include \"stdgates.inc\";\nqubit q;\nx q;\n",
    );
    assert_eq!(uninit.status.code(), Some(1));
    assert!(
        stderr_str(&uninit).contains("Q3C002"),
        "{}",
        stderr_str(&uninit)
    );

    // 9. QASM 3 subroutine passes `check`, fails `sample` with Q3C001.
    let sub_src = b"OPENQASM 3.0;\ndef f(int[32] x) -> int[32] { return x; }\n";
    let sub_chk = run_cli_with_stdin(&dir.path, &["check", "-"], sub_src);
    assert_eq!(sub_chk.status.code(), Some(0), "{}", stderr_str(&sub_chk));
    let sub_smp = run_cli_with_stdin(&dir.path, &["sample", "-"], sub_src);
    assert_eq!(sub_smp.status.code(), Some(1));
    assert!(
        stderr_str(&sub_smp).contains("Q3C001"),
        "{}",
        stderr_str(&sub_smp)
    );
}
