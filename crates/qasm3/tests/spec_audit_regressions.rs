//! Regression tests covering OpenQASM 3.0/3.1 spec-compliance audit findings.

use qasmkit_qasm3::semantic::{Binding, Value};
use qasmkit_qasm3::{analyze, emit, parse};

fn lookup_const(src: &str, name: &str) -> Value {
    let out = analyze("audit.qasm", src);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("expected valid program:\n{src}\n{:?}", out.diagnostics));
    let sym = verified
        .resolved()
        .symbols
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("symbol `{name}` not found"));
    match sym.kind {
        Binding::Value(v) => v,
        ref other => panic!("expected value binding for `{name}`, got {other:?}"),
    }
}

#[test]
fn issue_1_mixed_signed_unsigned_comparison_uses_c99_conversions() {
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const bool b = uint[32](1) < int[32](-1);",
            "b"
        ),
        Value::Bool(Some(true))
    );
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const bool b = uint[8](1) < int[16](-1);",
            "b"
        ),
        Value::Bool(Some(false))
    );
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const bool b = uint[32](4294967295) == int[32](-1);",
            "b"
        ),
        Value::Bool(Some(true))
    );
}

#[test]
fn issue_2_float32_and_complex_precision_inference() {
    let out = analyze(
        "prec.qasm",
        r#"
OPENQASM 3.1;
float[32] a;
float[32] b = a + 1;
const float[32] f32_sum = float[32](1.5) + 2;

complex ca;
float[32] fb;
complex cc = ca + fb;
const complex c_sum = (1.0 + 2.0im) + float[32](3.0);
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
    assert_eq!(
        lookup_const("OPENQASM 3.1; const float[32] f = float[32](1.5) + 2;", "f"),
        Value::Float32(Some(3.5))
    );
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const complex c = (1.0 + 2.0im) + float[32](3.0);",
            "c"
        ),
        Value::Complex {
            width: None,
            value: Some((4.0, 2.0))
        }
    );
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const complex[float[32]] c = complex[float[32]](1.0 + 2.0im) + 3;",
            "c"
        ),
        Value::Complex {
            width: Some(32),
            value: Some((4.0, 2.0))
        }
    );
}

#[test]
fn issue_3_static_negative_duration_via_real_scaling_is_rejected() {
    let bad = analyze(
        "neg_dur.qasm",
        "OPENQASM 3.1;\nqubit q;\ndelay[-0.5 * 100ns] q;",
    );
    assert!(bad.failed(), "negative real-scaled duration must fail");
    let bad_div = analyze(
        "neg_div.qasm",
        "OPENQASM 3.1;\nqubit q;\ndelay[100ns / -2.0] q;",
    );
    assert!(bad_div.failed(), "negative real-divided duration must fail");

    let ok = analyze(
        "pos_dur.qasm",
        "OPENQASM 3.1;\nqubit q;\ndelay[0.5 * 100ns] q;",
    );
    assert!(ok.verified().is_some(), "{:?}", ok.diagnostics);
}

#[test]
fn issue_4_gate_duration_designator_order_and_stretch() {
    let src = r#"OPENQASM 3.1;
gate rotary(theta) q { U(theta, 0, 0) q; }
qubit q;
stretch s;
rotary(1.0)[250ns] q;
rotary(1.0)[s] q;
"#;
    let out = analyze("rotary.qasm", src);
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    let parsed = parse(src);
    assert!(!parsed.failed, "{:?}", parsed.diagnostics);
    let emitted = emit(&parsed.program).expect("emit rotary");
    assert!(
        emitted.contains("rotary(1.0)[250ns] q;"),
        "expected args before duration in emitted output:\n{emitted}"
    );
    assert!(
        emitted.contains("rotary(1.0)[s] q;"),
        "expected stretch duration after args:\n{emitted}"
    );
    let reparsed = parse(&emitted);
    assert!(!reparsed.failed, "{:?}", reparsed.diagnostics);

    let invalid = analyze(
        "bad_order.qasm",
        "OPENQASM 3.1;\ngate rotary(theta) q { U(theta, 0, 0) q; }\nqubit q;\nrotary[250ns](1.0) q;",
    );
    assert!(invalid.failed(), "rotary[250ns](1.0) q must be rejected");
}

#[test]
fn issue_5_arrow_measure_respects_input_immutability() {
    let bad = analyze(
        "ro_meas.qasm",
        "OPENQASM 3.1;\ninput bit b;\nqubit q;\nmeasure q -> b;",
    );
    assert!(bad.failed(), "measure q -> input_bit must be rejected");

    let bad_reg = analyze(
        "ro_meas_reg.qasm",
        "OPENQASM 3.1;\ninput bit[2] b;\nqubit q;\nmeasure q -> b[0];",
    );
    assert!(
        bad_reg.failed(),
        "measure q -> input_reg[0] must be rejected"
    );
}

#[test]
fn issue_6_fixed_width_int_promotion_wraparound_and_shift() {
    let out = analyze(
        "fixed_int.qasm",
        r#"
OPENQASM 3.1;
int[32] a;
int[64] b;
int[64] c = a * b;
const uint[4] x = 15;
const uint[4] y = x + uint[4](1);
const uint[4] z = x << 1;
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const uint[4] x = 15; const uint[4] y = x + uint[4](1);",
            "y"
        ),
        Value::SizedInt {
            width: 4,
            unsigned: true,
            value: Some(0)
        }
    );
    assert_eq!(
        lookup_const(
            "OPENQASM 3.1; const uint[4] x = 15; const uint[4] z = x << 1;",
            "z"
        ),
        Value::SizedInt {
            width: 4,
            unsigned: true,
            value: Some(14)
        }
    );
}

#[test]
fn issue_7_bit_level_indexing_on_int_uint_and_angle() {
    let out = analyze(
        "bit_idx.qasm",
        r#"
OPENQASM 3.1;
int[32] a = 15;
bit[1] b = a[0];
bit[4] c = a[0:3];
a[4:7] = "1010";
uint[8] u = 255;
bit ub = u[7];
angle[8] ang = pi / 2;
bit[4] ab = ang[0:3];
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
}

#[test]
fn issue_8_complex_pow_exp_sqrt_and_scaled_division() {
    let out = analyze(
        "complex_ops.qasm",
        r#"
OPENQASM 3.1;
complex z = 1.0 + 1.0im;
z **= 2;
const complex p = (0.0 + 1.0im) ** 2;
const complex e = exp(0.0 + pi * 1im);
const complex s = sqrt(-1.0 + 0.0im);
const complex q = (1e200 + 1e200im) / (1e200 + 1e200im);
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    let Value::Complex {
        value: Some((pr, pi)),
        ..
    } = lookup_const("OPENQASM 3.1; const complex p = (0.0 + 1.0im) ** 2;", "p")
    else {
        panic!("expected const complex p");
    };
    assert!((pr + 1.0).abs() < 1e-12 && pi.abs() < 1e-12);

    let Value::Complex {
        value: Some((qr, qi)),
        ..
    } = lookup_const(
        "OPENQASM 3.1; const complex q = (1e200 + 1e200im) / (1e200 + 1e200im);",
        "q",
    )
    else {
        panic!("expected const complex q");
    };
    assert!((qr - 1.0).abs() < 1e-12 && qi.abs() < 1e-12);
}

#[test]
fn issue_9_stretch_init_and_subtype_conversion_to_duration() {
    let out = analyze(
        "stretch.qasm",
        r#"
OPENQASM 3.1;
stretch a;
stretch c;
stretch d = a + 2 * c;
duration dur = a - .5 * durationof({ U(0, 0, 0) $0; });
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
}

#[test]
fn issue_10_expr_stmts_gate_loops_and_angle_gate_params() {
    let out = analyze(
        "expr_and_gate.qasm",
        r#"
OPENQASM 3.1;
include "stdgates.inc";
int a = 3;
int b = 4;
a + 2;
a * b;

const angle ca = pi / 4;
gate g(theta) q {
    for int i in [0:1] {
        rz(theta + ca) q;
    }
    while (false) {
        h q;
    }
}
qubit q;
g(0.5) q;
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    // Non-unitary statements inside a gate loop are still rejected.
    let bad = analyze(
        "bad_gate_loop.qasm",
        "OPENQASM 3.1;\ngate bad q { for int i in [0:1] { reset q; } }",
    );
    assert!(bad.failed());
}

#[test]
fn issue_11_concatenation_in_general_rhs_for_arrays_and_bits() {
    let out = analyze(
        "concat.qasm",
        r#"
OPENQASM 3.1;
array[int[8], 2] a = {1, 2};
array[int[8], 2] b = {3, 4};
array[int[8], 4] c;
c = a ++ b;

bit[1] ba;
bit[1] bb;
bit[2] bc = ba ++ bb;
bit[2] bd;
bd = ba ++ bb;
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
}

#[test]
fn issue_12_array_slicing_runtime_empty_and_no_index_sets() {
    let ok = analyze(
        "slice_ok.qasm",
        r#"
OPENQASM 3.1;
def take(readonly array[int, #dim = 1] x) {}
array[int, 4] a = {1, 2, 3, 4};
int i = 1;
int j = 2;
take(a[i:j]);
take(a[2:1]);
"#,
    );
    assert!(ok.verified().is_some(), "{:?}", ok.diagnostics);

    let bad_set = analyze(
        "slice_bad_set.qasm",
        "OPENQASM 3.1;\narray[int, 3] a = {1, 2, 3};\narray[int, 2] b = a[{0, 1}];",
    );
    assert!(bad_set.failed(), "index sets must be rejected on arrays");
}

#[test]
fn issue_13_implicit_conversions_and_unified_bool_to_bit() {
    let out = analyze(
        "conv.qasm",
        r#"
OPENQASM 3.1;
bool b = true;
int i = b;
float f = 2.0;
int j = f;
const bit cb = true;
def take_bit(bit x) -> bit { return true; }
bit r = take_bit(true);
array[bit, 2] arr = {true, false};
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);
}

#[test]
fn low_priority_extern_creg_emit_and_pragma_rules() {
    let parsed = parse("OPENQASM 3.1;\nextern f(creg[8]);\n");
    assert!(!parsed.failed, "{:?}", parsed.diagnostics);
    let emitted = emit(&parsed.program).expect("extern f(creg[8]) must emit cleanly");
    assert!(emitted.contains("extern f(creg[8]);"), "{emitted}");

    let empty_pragma = parse("OPENQASM 3.1;\npragma\n");
    assert!(empty_pragma.failed, "empty pragma must be rejected");

    let annotated_pragma = parse("OPENQASM 3.1;\n@ann\npragma foo\n");
    assert!(
        annotated_pragma.failed,
        "annotation on pragma must be rejected"
    );
}
