//! Sampling layout and resource regressions at the CLI boundary.

#[path = "support/json_parser.rs"]
mod json_parser;

use std::io::Write;
use std::process::{Command, Stdio};

use json_parser::parse_json_strict;

fn sample(source: &str, args: &[&str], expected_status: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qasmkit"))
        .arg("sample")
        .args(args)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(expected_status), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn sparse_feedback_compresses_active_qubits_on_both_backends() {
    let source = r#"OPENQASM 2.0;
        include "qelib1.inc";
        qreg q[128];
        creg c[2];
        x q[127];
        measure q[127] -> c[0];
        if(c==1) x q[1];
        measure q[1] -> c[1];"#;
    for method in ["statevector", "stabilizer"] {
        let text = sample(source, &["--method", method, "--shots", "8"], 0);
        assert!(
            text.contains("num_qubits: 128\nexecution_width: 2\n"),
            "{text}"
        );
        assert!(text.ends_with("counts:\n  11: 8\n"), "{text}");
    }
}

#[test]
fn disconnected_qubits_sample_independently_with_reproducible_counts() {
    let source = r#"OPENQASM 2.0;
        include "qelib1.inc";
        qreg q[64];
        creg c[2];
        h q;
        measure q[0] -> c[0];
        measure q[63] -> c[1];"#;
    let args = ["--format", "json", "--seed", "42", "--shots", "4096"];
    let first = parse_json_strict(&sample(source, &args, 0)).unwrap();
    assert_eq!(first, parse_json_strict(&sample(source, &args, 0)).unwrap());
    let data = first.field("results").as_array()[0].field("data");
    assert_eq!(data.field("algorithm").as_str(), "components");
    assert_eq!(data.field("num_qubits").as_u64(), 64);
    assert_eq!(data.field("execution_width").as_u64(), 1);
    let counts = data.field("counts");
    assert_eq!(counts.as_object().len(), 4);
    let draws = ["00", "01", "10", "11"].map(|bits| counts.field(bits).as_u64());
    assert_eq!(draws.iter().sum::<u64>(), 4096);
    assert!(draws.iter().all(|n| (800..=1250).contains(n)), "{draws:?}");
}

#[test]
fn connected_statevector_still_respects_peak_memory_limit() {
    let mut source = String::from("OPENQASM 2.0; qreg q[30]; creg c[1];");
    for i in 1..30 {
        source.push_str(&format!("CX q[{}],q[{i}];", i - 1));
    }
    source.push_str("measure q[29] -> c[0];");
    let doc = parse_json_strict(&sample(&source, &["--format", "json"], 4)).unwrap();
    assert!(!doc.field("ok").as_bool());
    let result = &doc.field("results").as_array()[0];
    assert!(result.field("data").is_null());
    let error = &result.field("diagnostics").as_array()[0];
    assert_eq!(error.field("code").as_str(), "SIM002");
    assert!(error.field("message").as_str().contains("peak bytes"));
}
