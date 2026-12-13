//! Offline acceptance tests through the public circuit frontend.

use qasmkit_common::{MemoryIncludeResolver, NoopIncludeResolver, Severity, SourceId};
use qasmkit_qasm3::{AnalyzeOptions, FullAnalyzeOutput, analyze, analyze_with_options, parse};

fn verified(src: &str) -> FullAnalyzeOutput {
    let output = analyze("main.qasm", src);
    assert!(!output.failed(), "{src}\n{:?}", output.diagnostics);
    assert!(output.verified().is_some());
    output
}

fn error_in(output: &FullAnalyzeOutput, src: &str, fragment: &str) {
    assert!(output.failed(), "accepted {src}");
    assert!(output.verified().is_none());
    let start = src.rfind(fragment).unwrap();
    let end = start + fragment.len();
    assert!(
        output.diagnostics.iter().any(|d| {
            d.severity == Severity::Error
                && d.primary_span().is_some_and(|s| {
                    s.source == SourceId::ROOT
                        && !s.is_empty()
                        && start <= s.start as usize
                        && s.end as usize <= end
                })
        }),
        "expected error within {fragment:?} in {src}\n{:?}",
        output.diagnostics
    );
}

// Each failing statement is syntactically valid and follows a valid prefix.
fn rejected(prefix: &str, bad: &str) {
    let src = format!("OPENQASM 3.1; include \"stdgates.inc\"; {prefix}\n{bad}");
    let syntax = parse(&src);
    assert!(!syntax.failed, "{src}\n{:?}", syntax.diagnostics);
    error_in(&analyze("main.qasm", &src), &src, bad);
}

#[test]
fn bell_feedback_with_user_gate_in_separate_file() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("pair.inc", "gate pair a, b { h a; cx a, b; }");
    let src = r#"OPENQASM 3.0;
        include "stdgates.inc";
        include "pair.inc";
        qubit[2] q;
        bit[1] flag;
        bit[1] result;
        reset q;
        pair q[0], q[1];
        flag[0] = measure q[0];
        if (bool(flag)) { x q[1]; }
        result[0] = measure q[1];"#;
    let output = analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::default());
    assert!(output.verified().is_some(), "{:?}", output.diagnostics);
    let program = output.verified().unwrap().resolved();
    let calls: Vec<_> = program
        .calls
        .iter()
        .map(|call| &program.symbols[call.gate.0])
        .collect();
    assert_eq!(
        calls.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["h", "cx", "pair", "x"]
    );
    assert_ne!(calls[2].span.source, SourceId::ROOT);
}

#[test]
fn gate_scope_and_declaration_order() {
    verified("OPENQASM 3.1; gate turn(a) t { U(a,0,0) t; } qubit q; turn(pi/2) q;");
    for bad in [
        "gate recur t { recur t; }",
        "gate capture t { h q; }",
        "gate hardware t { x $0; }",
        "gate indexed t { x t[0]; }",
        "gate nonunitary t { reset t; }",
        "gate early t { late t; } gate late t { x t; }",
        "if (true) { qubit inner; }",
        "bit q;",
    ] {
        rejected("qubit q;", bad);
    }
}

#[test]
fn modifier_arity_and_physical_identity() {
    use qasmkit_qasm3::semantic::BoundModifier::{Control, Inverse, Power};
    let output = verified(
        r#"OPENQASM 3.1;
        include "stdgates.inc";
        qubit q;
        ctrl(2) @ negctrl @ inv @ pow(0.5) @ x $0, $1, $42, q;
        reset $0;
        bit c = measure $0;"#,
    );
    let program = output.resolved();
    assert_eq!(program.physical_qubits, [0, 1, 42].into());
    assert_eq!(program.calls.len(), 1);
    assert!(matches!(
        program.calls[0].modifiers.as_slice(),
        [
            Control {
                negative: false,
                offset: 0,
                count: 2
            },
            Control {
                negative: true,
                offset: 2,
                count: 1
            },
            Inverse,
            Power(_)
        ]
    ));
    for bad in [
        "ctrl(0) @ x q;",
        "ctrl(2) @ negctrl @ x $0, $1, q;",
        "inv @ x $0, q;",
        "ctrl @ negctrl @ x $0, $0, q;",
        "cx $7, $7;",
        "let alias = $0;",
    ] {
        rejected("qubit q;", bad);
    }
}

#[test]
fn static_views_preserve_storage_through_broadcast() {
    verified(
        r#"OPENQASM 3.0;
        include "stdgates.inc";
        qubit[4] q;
        bit[2] c;
        reset q;
        let odd = q[3:-2:1];
        cx q[0], odd;
        c = measure odd;"#,
    );
    let prefix = "qubit[4] q; let odd = q[3:-2:1];";
    for bad in [
        "cx q[1], odd;",
        "cx q, odd;",
        "let overlap = odd ++ q[1:2];",
        "x q[0:0:2];",
        "x q[3:1];",
        "x q[4];",
    ] {
        rejected(prefix, bad);
    }
    rejected("qubit[1] a; qubit[2] b;", "cx a, b;");
}

#[test]
fn dimensions_require_positive_constant_integers() {
    verified("OPENQASM 3.1; const int n = 1 + 2 * 2; qubit[n] q; reset q[4];");
    rejected("int n = 2;", "qubit[n] q;");
    rejected("int n = 1; qubit[2] q;", "x q[n];");
    rejected("const int n = 2;", "qubit[n-2] q;");
    rejected("", "bit[1/0] c;");
    rejected("", "qubit[1.5] q;");
}

#[test]
fn measurement_requires_matching_shape_and_writable_bits() {
    verified(
        "OPENQASM 3.0; qubit[2] q; bit[2] c; measure q -> c; if (c[0]) { reset q; } else { measure q; }",
    );
    for bad in [
        "bit c = measure q;",
        "bit[1] c = measure q[0];",
        "bit[3] c; measure q -> c;",
        "q[1] = measure q[0];",
        "bit c; reset c;",
    ] {
        rejected("qubit[2] q;", bad);
    }
}

#[test]
fn independent_semantic_errors_survive_recovery() {
    let src = "OPENQASM 3.1; qubit q; reset missing; bit c; reset c;";
    let output = analyze("main.qasm", src);
    error_in(&output, src, "reset missing;");
    error_in(&output, src, "reset c;");
}

#[test]
fn register_and_broadcast_limits_are_inclusive_and_fail_closed() {
    let src = "OPENQASM 3.1; qubit[3] q; U(0,0,0) q;";
    let mut options = AnalyzeOptions {
        max_width: 3,
        max_broadcast: 3,
        ..AnalyzeOptions::default()
    };
    let run = |options: &AnalyzeOptions| {
        analyze_with_options("main.qasm", src, &NoopIncludeResolver, options)
    };
    let exact = run(&options);
    assert!(exact.verified().is_some(), "{:?}", exact.diagnostics);
    options.max_width = 2;
    error_in(&run(&options), src, "qubit[3] q;");
    options.max_width = 3;
    options.max_broadcast = 2;
    error_in(&run(&options), src, "U(0,0,0) q;");
    options.parse.max_diagnostics = 0;
    let silent = run(&options);
    assert!(silent.diagnostics.is_empty());
    assert!(silent.failed());
    assert!(silent.verified().is_none());
}
