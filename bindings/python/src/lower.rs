//! Lower a verified analysis without changing its initialization guarantees.
use crate::frontend::Output;
use qasmkit_common::Diagnostic;
use qasmkit_ir::VerifiedIr;
use qasmkit_qasm2::{StdlibRecognition, ToIrOptions};

pub(crate) fn lower(out: &Output) -> Result<VerifiedIr, Vec<Diagnostic>> {
    let invalid = || out.diagnostics().to_vec();
    match out {
        Output::V2(analysis) => {
            let program = analysis.verified().ok_or_else(invalid)?;
            let mut options = ToIrOptions::default();
            options.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
            program.to_ir(&options).map_err(|err| {
                let mut diagnostics = err.to_diagnostics();
                if diagnostics.is_empty() {
                    diagnostics.push(Diagnostic::error(err.to_string()));
                }
                diagnostics
            })
        }
        Output::V3(analysis) => {
            let program = analysis.verified().ok_or_else(invalid)?;
            qasmkit_qasm3::to_ir(program).map_err(|diag| vec![diag])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::analyze;
    use qasmkit_ir::{GateTarget, Op, StandardGate};

    fn verified(version: &str, source: &str) -> Output {
        let out = analyze(version, "main.qasm", "main.qasm", source, vec![]).unwrap();
        assert!(out.ok(), "{:?}", out.diagnostics());
        out
    }

    fn calls(ir: &VerifiedIr) -> Vec<GateTarget> {
        ir.block(ir.entry())
            .unwrap()
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::GateCall { target, .. } => Some(*target),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn invalid_analysis_preserves_frontend_diagnostics() {
        for version in ["2.0", "3.0"] {
            let out = analyze(version, "main.qasm", "main.qasm", "?", vec![]).unwrap();
            assert!(!out.ok());
            assert_eq!(lower(&out).unwrap_err(), out.diagnostics());
        }
    }

    #[test]
    fn bell_recognizes_only_trusted_qelib1() {
        let out = verified(
            "2.0",
            r#"OPENQASM 2.0; include "qelib1.inc";
            qreg q[2]; creg c[2]; h q[0]; cx q[0],q[1]; measure q -> c;"#,
        );
        let ir = lower(&out).unwrap();
        assert!(ir.gates().is_empty());
        assert_eq!(
            calls(&ir),
            [
                GateTarget::Standard(StandardGate::H),
                GateTarget::Standard(StandardGate::Cx)
            ]
        );

        let out = verified(
            "2.0",
            "OPENQASM 2.0; gate h a { U(0,0,0) a; } qreg q[1]; h q;",
        );
        assert!(matches!(
            calls(&lower(&out).unwrap()).as_slice(),
            [GateTarget::User(_)]
        ));
    }

    #[test]
    fn native_u_keeps_default_phase_without_su2_correction() {
        let out = verified("2.0", "OPENQASM 2.0; qreg q[1]; U(pi/2,pi/3,pi/4) q;");
        assert_eq!(
            calls(&lower(&out).unwrap()),
            [GateTarget::Standard(StandardGate::U)]
        );
    }

    #[test]
    fn qasm3_bell_requires_explicit_initialization() {
        for reset in ["", "reset q;"] {
            let out = verified(
                "3.0",
                &format!(
                    r#"OPENQASM 3.0; include "stdgates.inc";
                qubit[2] q; {reset} h q[0]; cx q[0],q[1];"#
                ),
            );
            if reset.is_empty() {
                assert_eq!(lower(&out).unwrap_err()[0].code.as_deref(), Some("Q3C002"));
            } else {
                lower(&out).unwrap();
            }
        }
    }

    #[test]
    fn rejects_duration_inside_gate_body() {
        let out = verified(
            "3.0",
            r#"OPENQASM 3.0; include "stdgates.inc";
            gate timed a { h[20ns] a; } qubit q; reset q; timed q;"#,
        );
        assert_eq!(lower(&out).unwrap_err()[0].code.as_deref(), Some("Q3C001"));
    }
}
