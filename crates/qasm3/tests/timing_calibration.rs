use qasmkit_qasm3::{
    ProgramBuilder, emit, emit_resolved,
    semantic::{CalibrationKind, DurationUnit, DurationValue, RuntimeCheckKind, Value},
    to_ir,
};

#[test]
fn exact_duration_arithmetic_units_and_device_cycle_checks() {
    let source = r#"
OPENQASM 3.1;
include "stdgates.inc";

const duration T1 = 1000ns;
const duration T2 = 1 us;
const duration T3 = 2 * 500ns;
const bool EQ_SI = (T1 == T2) && (T2 == T3);
const float[64] RATIO = 1ms / 1µs;

const duration D1 = 100 dt;
const duration D2 = 50dt;
const duration D3 = D1 + D2;

duration mixed = 100dt + 50ns;
qubit[2] q;
reset q;
delay[T1] q[0];
delay[D3] q[1];
box[200ns] {
    h q[0];
    cx q[0], q[1];
}
duration measured_dur = durationof({
    x q[0];
    delay[10dt] q[0];
});
h[20ns] q[0];
"#;

    let analyzed = qasmkit_qasm3::analyze("timing.qasm", source);
    let verified = analyzed
        .verified()
        .unwrap_or_else(|| panic!("expected valid timing program: {:?}", analyzed.diagnostics));
    let resolved = verified.resolved();
    assert!(resolved.timing_used);

    // Check exact constant values for EQ_SI, RATIO, and D3.
    let find_const = |name: &str| {
        resolved
            .symbols
            .iter()
            .find(|s| s.name == name)
            .map(|s| &s.kind)
            .unwrap()
    };
    assert!(matches!(
        find_const("EQ_SI"),
        qasmkit_qasm3::semantic::Binding::Value(Value::Bool(Some(true)))
    ));
    assert!(matches!(
        find_const("RATIO"),
        qasmkit_qasm3::semantic::Binding::Value(Value::Real(Some(r))) if (*r - 1000.0).abs() < 1e-12
    ));
    assert!(matches!(
        find_const("D3"),
        qasmkit_qasm3::semantic::Binding::Value(Value::Duration(Some(DurationValue {
            unit: DurationUnit::Dt,
            num: 150,
            den: 1,
        })))
    ));

    // Mixed SI + dt recorded DeviceCycle; durationof recorded TimingSchedule.
    assert!(
        resolved
            .runtime_checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::DeviceCycle))
    );
    assert!(
        resolved
            .runtime_checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::TimingSchedule))
    );

    // Roundtrip emit -> re-analyze.
    let emitted = emit_resolved(verified, &Default::default()).expect("emit timing");
    let reanalyzed = qasmkit_qasm3::analyze("timing_rt.qasm", &emitted);
    assert!(
        reanalyzed.verified().is_some(),
        "roundtrip failed: {:?}\n{}",
        reanalyzed.diagnostics,
        emitted
    );

    // IR lowering must reject timing with Q3C001.
    let err = to_ir(verified).expect_err("timing not supported in IR");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn stretch_constraints_and_negative_duration_rejection() {
    // Valid stretch linear expressions.
    let valid = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
stretch a;
stretch b;
delay[a] q[0];
delay[2 * a + 10ns] q[1];
delay[a + b] q[0], q[1];
"#;
    let ok = qasmkit_qasm3::analyze("stretch_ok.qasm", valid);
    let verified = ok
        .verified()
        .unwrap_or_else(|| panic!("expected valid stretch: {:?}", ok.diagnostics));
    assert!(
        verified
            .resolved()
            .runtime_checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::TimingSchedule))
    );

    // Invalid cases must all be rejected.
    let invalids = [
        ("neg_delay", "OPENQASM 3.0;\nqubit q;\ndelay[-10ns] q;\n"),
        ("neg_box", "OPENQASM 3.0;\nqubit q;\nbox[-5dt] { }\n"),
        ("stretch_box", "OPENQASM 3.0;\nstretch s;\nbox[s] { }\n"),
        ("stretch_init", "OPENQASM 3.0;\nstretch s = 10ns;\n"),
        ("const_stretch", "OPENQASM 3.0;\nconst stretch s = 10ns;\n"),
        (
            "neg_stretch",
            "OPENQASM 3.0;\nqubit q;\nstretch s;\ndelay[-s] q;\n",
        ),
        (
            "neg_scale_stretch",
            "OPENQASM 3.0;\nqubit q;\nstretch s;\ndelay[-2 * s] q;\n",
        ),
        (
            "mul_stretch",
            "OPENQASM 3.0;\nqubit q;\nstretch s;\ndelay[s * s] q;\n",
        ),
        ("assign_stretch", "OPENQASM 3.0;\nstretch s;\ns = 10ns;\n"),
        (
            "dup_delay_qubit",
            "OPENQASM 3.0;\nqubit q;\ndelay[10ns] q, q;\n",
        ),
        (
            "return_in_durationof",
            "OPENQASM 3.0;\ndef f() -> int[32] {\n    duration d = durationof({ return 1; });\n    return 0;\n}\n",
        ),
    ];
    for (name, src) in invalids {
        let res = qasmkit_qasm3::analyze(name, src);
        assert!(
            res.verified().is_none(),
            "expected `{name}` to fail, but it verified"
        );
    }
}

#[test]
fn calibration_verbatim_preservation_and_unterminated_recovery() {
    let source = r#"
OPENQASM 3.0;
include "stdgates.inc";
defcalgrammar "openpulse";

cal {
    extern port d0;
    // Comment with unbalanced brace }
    /* Block comment with { brace */
    string msg = "brace } and \"quote\" inside";
    frame f = newframe(d0, 5.0e9, 0.0);
}

defcal rx(angle[20] theta) $0 {
    play(f, drag(100dt, 0.5, 0.1, theta));
}

defcal rx(pi / 2) $0 {
    play(f, gaussian(50dt, 0.25, 10dt));
}

defcal measure $0 -> bit {
    return capture_v1(m0, kernel);
}

defcal reset $0 {
    delay[100dt] $0;
}

defcal delay[duration d] $0 {
    delay[d] $0;
}

reset $0;
rx(pi / 2) $0;
bit c = measure $0;
"#;

    let analyzed = qasmkit_qasm3::analyze("defcal.qasm", source);
    let verified = analyzed.verified().unwrap_or_else(|| {
        panic!(
            "expected valid calibration file: {:?}",
            analyzed.diagnostics
        )
    });

    let cals = &verified.resolved().calibrations;
    assert_eq!(cals.len(), 7);
    assert_eq!(cals[0].kind, CalibrationKind::Grammar("openpulse".into()));
    assert_eq!(cals[1].kind, CalibrationKind::Cal);
    assert!(cals[2..].iter().all(|c| c.kind == CalibrationKind::Defcal));

    // Roundtrip must preserve verbatim calibration payload including braces inside strings/comments.
    let emitted = emit_resolved(verified, &Default::default()).expect("emit defcal");
    assert!(emitted.contains(r#"string msg = "brace } and \"quote\" inside";"#));
    assert!(emitted.contains("play(f, drag(100dt, 0.5, 0.1, theta));"));
    let reanalyzed = qasmkit_qasm3::analyze("defcal_rt.qasm", &emitted);
    assert!(
        reanalyzed.verified().is_some(),
        "defcal roundtrip failed: {:?}\n{}",
        reanalyzed.diagnostics,
        emitted
    );

    // Lowering to IR must reject opaque calibrations with Q3C001.
    let err = to_ir(verified).expect_err("IR rejects calibrations");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    // Unterminated calibration block must report Q3L007 without panicking.
    let unterminated = "OPENQASM 3.0;\ncal { play(f, w);";
    let bad = qasmkit_qasm3::parse(unterminated);
    assert!(bad.failed);
    assert!(
        bad.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3L007")),
        "{:?}",
        bad.diagnostics
    );

    // Calibration block inside local scope must fail with Q3S003.
    let local_cal = "OPENQASM 3.1;\n{\n    cal { foo(); }\n}\n";
    let bad_scope = qasmkit_qasm3::analyze("local_cal.qasm", local_cal);
    assert!(bad_scope.verified().is_none());
    assert!(
        bad_scope
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        bad_scope.diagnostics
    );
}

#[test]
fn pragmas_annotations_orphan_rejection_and_injection_guards() {
    let source = r#"
OPENQASM 3.0;
include "stdgates.inc";
pragma qasmkit.opt level=2
#pragma legacy_flag on
qubit q;
reset q;
@my_ann custom payload
@second_ann
h q;
"#;
    let analyzed = qasmkit_qasm3::analyze("directives.qasm", source);
    let verified = analyzed
        .verified()
        .unwrap_or_else(|| panic!("expected valid directives: {:?}", analyzed.diagnostics));
    assert_eq!(verified.resolved().directives.len(), 4);

    let emitted = emit_resolved(verified, &Default::default()).expect("emit directives");
    assert!(emitted.contains("pragma qasmkit.opt level=2\n"));
    assert!(emitted.contains("@my_ann custom payload\n"));
    assert!(emitted.contains("@second_ann\n"));
    let reanalyzed = qasmkit_qasm3::analyze("directives_rt.qasm", &emitted);
    assert!(
        reanalyzed.verified().is_some(),
        "directives roundtrip failed: {:?}\n{}",
        reanalyzed.diagnostics,
        emitted
    );

    // IR lowering must reject pragmas / annotations with Q3C001.
    let err = to_ir(verified).expect_err("IR rejects directives");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    // Orphan annotation at EOF or end of block must fail with Q3P009.
    let orphan = "OPENQASM 3.0;\nqubit q;\n@orphan\n";
    let bad = qasmkit_qasm3::parse(orphan);
    assert!(bad.failed);
    assert!(
        bad.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3P009")),
        "{:?}",
        bad.diagnostics
    );

    // Builder/emit must reject newline injection in pragma and unbalanced braces in cal.
    let mut b1 = ProgramBuilder::new();
    b1.pragma("ok\nqubit injected;").unwrap();
    let p1 = b1.build().unwrap();
    assert!(emit(&p1).is_err());

    let mut b2 = ProgramBuilder::new();
    b2.cal("foo(); } qubit injected; {").unwrap();
    let p2 = b2.build().unwrap();
    assert!(emit(&p2).is_err());
}

#[test]
fn timing_version_whitespace_rules_30_vs_31() {
    // 3.1 allows horizontal whitespace before timing unit (`10 ns`); 3.0 does not.
    let src_31 = "OPENQASM 3.1;\nduration d = 10 ns;\n";
    assert!(
        qasmkit_qasm3::analyze("v31.qasm", src_31)
            .verified()
            .is_some()
    );

    let src_30 = "OPENQASM 3.0;\nduration d = 10 ns;\n";
    assert!(
        qasmkit_qasm3::analyze("v30.qasm", src_30)
            .verified()
            .is_none()
    );

    let src_30_tight = "OPENQASM 3.0;\nduration d = 10ns;\n";
    assert!(
        qasmkit_qasm3::analyze("v30_ok.qasm", src_30_tight)
            .verified()
            .is_some()
    );
}
