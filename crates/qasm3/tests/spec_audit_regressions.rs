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
const bit cb_zero = 0;
const bit cb_one = 1;
def take_bit(bit x) -> bit { return true; }
bit r = take_bit(true);
array[bit, 2] arr = {true, false};
"#,
    );
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    let bad = analyze("bad_bit.qasm", "OPENQASM 3.1;\nconst bit cb = 2;");
    assert!(
        bad.failed(),
        "a scalar bit only accepts the integer literals 0 and 1"
    );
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

#[test]
fn audit_delay_and_subroutine_overlap_are_linear_and_budgeted() {
    use qasmkit_common::NoopIncludeResolver;
    use qasmkit_qasm3::semantic::RuntimeCheckKind;
    use qasmkit_qasm3::{AnalyzeOptions, analyze_with_options};

    // 1. Dynamic delay operands emit at most one Distinct obligation instead of O(N^2).
    let mut src =
        String::from("OPENQASM 3.1;\nqubit[300] q;\nfor int k in [0:1] {\n  delay[10ns] ");
    for i in 0..200 {
        if i > 0 {
            src.push_str(", ");
        }
        src.push_str("q[k]");
    }
    src.push_str(";\n}\n");
    let dyn_opts = AnalyzeOptions {
        dynamic_qubit_indices: true,
        ..AnalyzeOptions::default()
    };
    let out = analyze_with_options("dyn_delay.qasm", &src, &NoopIncludeResolver, &dyn_opts);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("dynamic delay must analyze cleanly: {:?}", out.diagnostics));
    let distinct_count = verified
        .resolved()
        .runtime_checks
        .iter()
        .filter(|c| matches!(c.kind, RuntimeCheckKind::Distinct))
        .count();
    assert_eq!(distinct_count, 1, "expected O(1) Distinct check per delay");

    // Tight max_work must reject large static delay with Q3R001.
    let mut static_delay = String::from("OPENQASM 3.1;\nqubit[200] q;\ndelay[10ns] ");
    for i in 0..200 {
        if i > 0 {
            static_delay.push_str(", ");
        }
        static_delay.push_str(&format!("q[{i}]"));
    }
    static_delay.push_str(";\n");
    let tight = AnalyzeOptions {
        max_work: 150,
        ..AnalyzeOptions::default()
    };
    let limited = analyze_with_options(
        "tight_delay.qasm",
        &static_delay,
        &NoopIncludeResolver,
        &tight,
    );
    assert!(limited.failed());
    assert!(
        limited
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001")),
        "{:?}",
        limited.diagnostics
    );

    // 2. Dynamic subroutine quantum args also emit at most one Distinct check.
    let mut sub_src = String::from("OPENQASM 3.1;\nqubit[100] q;\ndef f(");
    for i in 0..64 {
        if i > 0 {
            sub_src.push_str(", ");
        }
        sub_src.push_str(&format!("qubit a{i}"));
    }
    sub_src.push_str(") {}\nfor int k in [0:1] {\n  f(");
    for i in 0..64 {
        if i > 0 {
            sub_src.push_str(", ");
        }
        sub_src.push_str("q[k]");
    }
    sub_src.push_str(");\n}\n");
    let sub_out = analyze_with_options("dyn_sub.qasm", &sub_src, &NoopIncludeResolver, &dyn_opts);
    let sub_verified = sub_out.verified().expect("dynamic subroutine call");
    let sub_distinct = sub_verified
        .resolved()
        .runtime_checks
        .iter()
        .filter(|c| matches!(c.kind, RuntimeCheckKind::Distinct))
        .count();
    assert_eq!(sub_distinct, 1);
}

#[test]
fn audit_extreme_duration_exponents_do_not_panic() {
    for lit in [
        "1e-2147483648s",
        "1e2147483647s",
        "1.234e-2147483648ns",
        "1e-2147483640ns",
        "0.00001e-2147483644s",
    ] {
        let src = format!("OPENQASM 3.0;\nduration d = {lit};\n");
        let out = analyze("extreme_dur.qasm", &src);
        assert!(out.failed(), "expected error for {lit}");
    }
}

#[test]
fn audit_wide_bitstring_129_and_256_roundtrip_from_ir_to_ir() {
    use qasmkit_common::{Span, UnsignedInt};
    use qasmkit_ir::{
        BinaryOp, ClassicalType, ExprNode, GateTarget, IrBuilder, StandardGate, VerifyOptions,
    };
    use qasmkit_qasm3::{
        LiftInput, LiftOptions, LowerOptions, from_ir_with_options, to_ir_with_options,
    };

    for width in [128u32, 129, 256] {
        let mut b = IrBuilder::new();
        let qreg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
        let creg = b.add_bit_reg("c", width, Span::DUMMY).unwrap();
        // Compare the wide register to 2^128 + 1 when width >= 129.
        let cond_val = if width >= 129 {
            UnsignedInt::from_decimal_str("340282366920938463463374607431768211457").unwrap()
        } else {
            UnsignedInt::from(1u64)
        };
        let lhs = b.expr(ExprNode::Var(creg, Span::DUMMY)).unwrap();
        let rhs = b
            .expr(ExprNode::UnsignedInt(cond_val, Span::DUMMY))
            .unwrap();
        let cond = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Eq,
                lhs,
                rhs,
                span: Span::DUMMY,
            })
            .unwrap();
        let then_block = b.add_block(Span::DUMMY).unwrap();
        b.block(then_block, Span::DUMMY)
            .unwrap()
            .gate(
                GateTarget::Standard(StandardGate::X),
                vec![],
                &[q0],
                Span::DUMMY,
            )
            .unwrap();
        b.entry().reset(q0, Span::DUMMY).unwrap();
        b.entry()
            .if_else(cond, then_block, None, Span::DUMMY)
            .unwrap();
        let verified_ir = b
            .build_verified(&VerifyOptions::default())
            .expect("valid wide IR");
        let lifted = from_ir_with_options(
            &verified_ir,
            &LiftOptions {
                input: LiftInput::RequireReset,
                ..LiftOptions::default()
            },
        )
        .expect("from_ir must succeed for wide register");

        let analyzed = analyze("wide.qasm", &lifted);
        let verified_qasm = analyzed.verified().unwrap_or_else(|| {
            panic!(
                "analyze failed for width {width}: {:?}",
                analyzed.diagnostics
            )
        });
        let roundtripped = to_ir_with_options(verified_qasm, &LowerOptions::default())
            .unwrap_or_else(|e| panic!("to_ir failed for width {width}: {e:?}"));
        assert_eq!(roundtripped.vars().len(), 1);
        assert_eq!(roundtripped.vars()[0].ty, ClassicalType::BitReg(width));
    }
}

#[test]
fn audit_stretch_linear_negative_coeff_and_constraints_preserved() {
    let ok = analyze(
        "stretch_linear.qasm",
        r#"
OPENQASM 3.0;
qubit q;
stretch a;
stretch b;
stretch c;
stretch d = a + 2 * c;
stretch e = -0.5 * b + c;
delay[d] q;
delay[e] q;
"#,
    );
    let verified = ok
        .verified()
        .unwrap_or_else(|| panic!("expected valid stretch linear init: {:?}", ok.diagnostics));
    assert_eq!(verified.resolved().stretch_constraints.len(), 2);
    let names: Vec<&str> = verified
        .resolved()
        .stretch_constraints
        .iter()
        .map(|c| verified.resolved().symbols[c.symbol.0].name.as_str())
        .collect();
    assert_eq!(names, ["d", "e"]);

    // Strictly negative standalone stretch delays must still be rejected.
    for bad in [
        "OPENQASM 3.0;\nqubit q;\nstretch s;\ndelay[-s] q;\n",
        "OPENQASM 3.0;\nqubit q;\nstretch s;\ndelay[-2 * s] q;\n",
    ] {
        assert!(analyze("bad_neg_stretch.qasm", bad).failed(), "{bad}");
    }
}

#[test]
fn audit_lower_max_ops_counts_if_and_nested_if_exact_boundaries() {
    use qasmkit_qasm3::{LowerOptions, to_ir_with_options};

    // Single empty `if`: requires exactly 1 op.
    let one_if = analyze(
        "one_if.qasm",
        "OPENQASM 3.1;\nbit[1] c = \"0\";\nif (c == 0) {}\n",
    );
    let v1 = one_if
        .verified()
        .unwrap_or_else(|| panic!("one_if failed: {:?}", one_if.diagnostics));
    let err0 = to_ir_with_options(
        v1,
        &LowerOptions {
            max_ops: 0,
            ..LowerOptions::default()
        },
    )
    .expect_err("max_ops=0 must reject Op::If");
    assert_eq!(err0.code.as_deref(), Some("Q3R001"));
    to_ir_with_options(
        v1,
        &LowerOptions {
            max_ops: 1,
            ..LowerOptions::default()
        },
    )
    .expect("max_ops=1 must accept single empty Op::If");

    // Nested `if` with 1 gate inside: requires 1 (outer If) + 1 (inner If) + 1 (X) = 3 ops (+1 reset = 4).
    let nested = analyze(
        "nested_if.qasm",
        r#"
OPENQASM 3.1;
include "stdgates.inc";
qubit q;
bit[1] c = "0";
reset q;
if (c == 0) {
    if (c == 0) {
        x q;
    }
}
"#,
    );
    let v2 = nested
        .verified()
        .unwrap_or_else(|| panic!("nested failed: {:?}", nested.diagnostics));
    let err3 = to_ir_with_options(
        v2,
        &LowerOptions {
            max_ops: 3,
            ..LowerOptions::default()
        },
    )
    .expect_err("max_ops=3 must reject 4-op nested if");
    assert_eq!(err3.code.as_deref(), Some("Q3R001"));
    to_ir_with_options(
        v2,
        &LowerOptions {
            max_ops: 4,
            ..LowerOptions::default()
        },
    )
    .expect("max_ops=4 must accept 4-op nested if");
}
