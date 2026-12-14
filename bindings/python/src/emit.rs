//! Canonical root source with the original include directives.
use crate::frontend::Output;
use qasmkit_qasm2 as q2;
use qasmkit_qasm3 as q3;

pub(crate) fn render(out: &Output, version: &str) -> Result<String, String> {
    let unverified = || format!("cannot emit unverified OpenQASM {version} program");
    match out {
        Output::V2(out) => {
            out.verified().ok_or_else(unverified)?;
            // QASM 2 resolution flattens includes. Recover only the root syntax
            // with the same parse settings as frontend::analyze.
            let root = out.sources().get(out.root()).ok_or("missing root source")?;
            let mut options = q2::AnalyzeOptions::strict().parse;
            options.allow_missing_version = true;
            let parsed = q2::parse_in_source(out.root(), root.text(), &options);
            if parsed.has_errors() {
                return Err("failed to reparse verified OpenQASM 2.0 root".into());
            }
            let mut emit = q2::EmitOptions::default();
            emit.max_output_bytes = Some(crate::MAX_BYTES);
            q2::emit_program(&parsed.program, &emit).map_err(|e| e.to_string())
        }
        Output::V3(out) => q3::emit_resolved(
            out.verified().ok_or_else(unverified)?,
            &q3::EmitOptions {
                inline_includes: false,
                max_bytes: crate::MAX_BYTES,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::analyze;

    #[test]
    fn root_round_trip_preserves_includes_and_supplies_missing_headers() {
        for (version, declaration) in [
            ("2.0", "qreg q[1];"),
            ("3.0", "qubit q;"),
            ("3.1", "qubit q;"),
        ] {
            let check = |source: &str| {
                let out = analyze(
                    version,
                    "main.qasm",
                    "dir/main.qasm",
                    source,
                    vec![(
                        "dir/gates.inc".into(),
                        "gate flip a { U(pi,0,pi) a; }".into(),
                    )],
                )
                .unwrap();
                assert!(out.ok(), "{:?}", out.diagnostics());
                render(&out, version).unwrap()
            };
            let emitted = check(&format!("include \"gates.inc\"; {declaration} flip q;"));
            assert!(emitted.starts_with(&format!("OPENQASM {version};")));
            assert_eq!(emitted.matches("include \"gates.inc\";").count(), 1);
            assert!(!emitted.contains("gate flip"));
            assert_eq!(check(&emitted), emitted);
        }
    }

    #[test]
    fn recovered_syntax_is_never_exported() {
        for version in ["2.0", "3.0", "3.1"] {
            let out = analyze(version, "main", "main", "}", vec![]).unwrap();
            assert!(render(&out, version).is_err());
        }
    }
}
