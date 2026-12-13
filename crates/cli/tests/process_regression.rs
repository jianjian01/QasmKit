//! Real process regressions for filesystem inputs, output pipes and circuit size.

#[path = "support/json_parser.rs"]
mod json_parser;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("qasmkit-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn cli(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_qasmkit"));
        cmd.current_dir(&self.0).stdin(Stdio::null());
        cmd
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn check_fifo(input: &str, code: i32) {
    use std::time::{Duration, Instant};

    let dir = Fixture::new(input);
    assert!(
        Command::new("mkfifo")
            .arg(dir.0.join("blocked.inc"))
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        dir.0.join("main.qasm"),
        "OPENQASM 2.0;\ninclude \"blocked.inc\";\n",
    )
    .unwrap();
    // No writer ever connects. Opening the FIFO before checking its type would hang.
    let mut child = dir
        .cli()
        .args(["check", input])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() >= Duration::from_secs(5) {
            let _ = child.kill();
            child.wait().unwrap();
            panic!("check {input} blocked on FIFO");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(code), "{err}");
    assert!(
        err.contains("blocked.inc") && err.contains("not a regular file"),
        "{err}"
    );
    assert!(out.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn rejects_fifo_root_without_waiting_for_writer() {
    check_fifo("blocked.inc", 3);
}

#[cfg(unix)]
#[test]
fn rejects_fifo_include_without_waiting_for_writer() {
    check_fifo("main.qasm", 1);
}

#[test]
fn closed_stdout_pipe_reports_io_failure() {
    let dir = Fixture::new("closed-pipe");
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    fs::write(dir.0.join("main.qasm"), "OPENQASM 2.0;\nqreg q[1];\n").unwrap();
    let out = dir
        .cli()
        .args(["check", "--format", "json", "main.qasm"])
        .stdout(writer)
        .output()
        .unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("stdout") && !err.contains("panicked"), "{err}");
}

#[test]
fn stats_counts_every_gate_in_large_circuit() {
    let dir = Fixture::new("large-circuit");
    let source = format!(
        "OPENQASM 2.0;\nqreg q[2];\n{}",
        "CX q[0],q[1];\n".repeat(20_000)
    );
    fs::write(dir.0.join("large.qasm"), source).unwrap();
    let out = dir
        .cli()
        .args(["stats", "--format", "json", "large.qasm"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let json = json_parser::parse_json_strict(std::str::from_utf8(&out.stdout).unwrap()).unwrap();
    assert!(json.field("ok").as_bool());
    let data = json.field("results").as_array()[0].field("data");
    assert!(!data.is_null());
    assert_eq!(data.field("total_ops").as_u64(), 20_000);
    assert_eq!(data.field("two_qubit_gates").as_u64(), 20_000);
    let gates = data.field("gate_counts").as_array();
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0].field("kind").as_str(), "standard");
    assert_eq!(gates[0].field("count").as_u64(), 20_000);
}

#[cfg(unix)]
#[test]
fn diagnostic_paths_resolve_parent_after_symlink_in_text_and_json() {
    let dir = Fixture::new("link-parent");
    fs::create_dir_all(dir.0.join("actual/sub")).unwrap();
    std::os::unix::fs::symlink("actual/sub", dir.0.join("alias")).unwrap();
    fs::write(
        dir.0.join("main.qasm"),
        "OPENQASM 2.0;\ninclude \"alias/../bad.inc\";\n",
    )
    .unwrap();
    fs::write(dir.0.join("bad.inc"), "// unrelated file\n").unwrap();
    let bad = dir.0.join("actual/bad.inc");
    fs::write(&bad, "// invalid gate\ngate broken a { U(0,0,0) a }\n").unwrap();
    let text = dir.cli().args(["check", "main.qasm"]).output().unwrap();
    assert_eq!(text.status.code(), Some(1));
    let err = String::from_utf8(text.stderr).unwrap();
    let out = dir
        .cli()
        .args(["check", "--format", "json", "main.qasm"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty());
    let json = json_parser::parse_json_strict(std::str::from_utf8(&out.stdout).unwrap()).unwrap();
    let item = &json.field("results").as_array()[0];
    assert!(item.field("data").is_null());
    let label = &item.field("diagnostics").as_array()[0]
        .field("labels")
        .as_array()[0];
    assert_eq!(label.field("style").as_str(), "primary");
    assert_eq!(label.field("line").as_u64(), 2);
    let file = label.field("file").as_str();
    assert_eq!(
        dir.0.join(file).canonicalize().unwrap(),
        bad.canonicalize().unwrap()
    );
    assert!(err.contains(&format!("--> {file}:2:")), "{err}");
}

#[cfg(unix)]
#[test]
fn nested_diagnostics_follow_the_requesting_files_real_parent() {
    let dir = Fixture::new("requester-link");
    fs::create_dir(dir.0.join("lib")).unwrap();
    fs::write(dir.0.join("lib/entry.inc"), "include \"bad.inc\";").unwrap();
    fs::write(dir.0.join("lib/bad.inc"), "gate foo a { unknown a; }").unwrap();
    fs::write(dir.0.join("bad.inc"), "// unrelated").unwrap();
    std::os::unix::fs::symlink("lib/entry.inc", dir.0.join("alias.inc")).unwrap();
    fs::write(
        dir.0.join("main.qasm"),
        "OPENQASM 2.0; include \"alias.inc\";",
    )
    .unwrap();
    let out = dir.cli().args(["check", "main.qasm"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(err.contains("--> lib/bad.inc:1:"), "{err}");
}
