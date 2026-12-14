use qasmkit::common::Version;

#[test]
fn detect_version_and_root_workflows() {
    assert_eq!(
        qasmkit::detect_version("// comment\nOPENQASM 2.0; qreg q[1];"),
        Some(Version::new(2, 0))
    );
    assert_eq!(
        qasmkit::detect_version("/* block */ OPENQASM 3; qubit q;"),
        Some(Version::new(3, 0))
    );
    assert_eq!(
        qasmkit::detect_version("OPENQASM 3.1; qubit q;"),
        Some(Version::new(3, 1))
    );
    assert_eq!(qasmkit::detect_version("qreg q[1];"), None);

    let q2 = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;
    let ir2 = qasmkit::to_ir(q2).expect("qasm2 to_ir");
    assert_eq!(ir2.num_qubits(), 2);
    assert_eq!(ir2.stats().unwrap().measure_count, 2);

    let q3 = qasmkit::qasm2_to_qasm3(q2).expect("qasm2_to_qasm3");
    assert!(q3.starts_with("OPENQASM 3.0;"));
    let ir3 = qasmkit::to_ir(&q3).expect("qasm3 to_ir");
    assert_eq!(ir3.num_qubits(), 2);

    let q2_back = qasmkit::qasm3_to_qasm2(&q3).expect("qasm3_to_qasm2");
    assert!(q2_back.starts_with("OPENQASM 2.0;"));
    assert!(qasmkit::qasm2::compile_to_ir(&q2_back).is_ok());

    let norm2 = qasmkit::normalize("qreg q[1]; U(+1e-3, 0, 0,) q[0];").unwrap();
    assert!(norm2.contains("OPENQASM 2.0;"));
    let norm3 = qasmkit::normalize("OPENQASM 3.0;\nqubit[1] q;\n").unwrap();
    assert!(norm3.starts_with("OPENQASM 3.0;"));

    assert!(qasmkit::to_ir("OPENQASM 2.0; h q[0];").is_err());
    assert!(qasmkit::normalize("OPENQASM 2.0; qreg ;").is_err());
}
