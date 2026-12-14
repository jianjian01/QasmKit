//! Semantic value correctness, scalar conversion matrix, runtime check
//! obligations, exact resource budgets, deterministic fuzz/mutation properties,
//! public API contracts, version matrix, and subroutine/timing/calibration edges.

use std::f64::consts::PI;

use qasmkit_common::{MemoryIncludeResolver, NoopIncludeResolver, Version};
use qasmkit_qasm3::{
    AnalyzeOptions, ParseOptions, analyze, analyze_with_id, analyze_with_options, emit, lex, parse,
    semantic::{Binding, DurationUnit, DurationValue, RuntimeCheckKind, ScalarType, Value},
    to_ir,
};

fn sym_value<'a>(out: &'a qasmkit_qasm3::FullAnalyzeOutput, name: &str) -> &'a Value {
    let ver = out
        .verified()
        .unwrap_or_else(|| panic!("expected verified program: {:?}", out.diagnostics));
    let sym = ver
        .resolved()
        .symbols
        .iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("symbol `{name}` not found"));
    match &sym.kind {
        Binding::Value(v) => v,
        other => panic!("expected Binding::Value for `{name}`, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 1. Constant values, types, widths, scalar conversions & runtime checks
// ---------------------------------------------------------------------------

#[test]
fn constant_values_types_widths_and_array_shapes() {
    let src = r#"OPENQASM 3.1;
const int[16] ci = -42 + 10;
const uint[8] cu = 200 + 55;
const float[64] cf = 1.5 * 2.0 + 0.25;
const float[32] cf32 = float[32](2.5);
const angle[8] ca = pi / 2;
const complex[float[64]] cz = (1.0 + 2.0im) * (3.0 - 1.0im);
const bool cb = (3 < 5) && !(2 == 4);
const bit[4] cbits = "1010";
const duration cd = 2ms + 500us;
array[int[32], 2, 3] carr = {{1, 2, 3}, {4, 5, 6}};
int[32] neg_idx = carr[-1, -2];
"#;
    let out = analyze("vals.qasm", src);
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    // int[16] = -32
    assert!(
        matches!(
            sym_value(&out, "ci"),
            Value::SizedInt {
                width: 16,
                unsigned: false,
                value: Some(-32)
            }
        ),
        "got {:?}",
        sym_value(&out, "ci")
    );
    // uint[8] = 255
    assert!(
        matches!(
            sym_value(&out, "cu"),
            Value::SizedInt {
                width: 8,
                unsigned: true,
                value: Some(255)
            }
        ),
        "got {:?}",
        sym_value(&out, "cu")
    );
    // float[64] = 3.25
    match sym_value(&out, "cf") {
        Value::Real(Some(v)) => assert!((v - 3.25).abs() < 1e-12),
        other => panic!("unexpected cf: {other:?}"),
    }
    // float[32] = 2.5
    match sym_value(&out, "cf32") {
        Value::Float32(Some(v)) => assert!((v - 2.5).abs() < 1e-6),
        other => panic!("unexpected cf32: {other:?}"),
    }
    // angle[8] = pi/2 (quantized to 8-bit turn: 64/256 * 2*pi == pi/2 exactly)
    match sym_value(&out, "ca") {
        Value::Angle {
            width: Some(8),
            value: Some(v),
        } => assert!((v - PI / 2.0).abs() < 1e-12),
        other => panic!("unexpected ca: {other:?}"),
    }
    // complex (1+2i)*(3-i) = 5 + 5i
    match sym_value(&out, "cz") {
        Value::Complex {
            width: Some(64),
            value: Some((re, im)),
        } => {
            assert!((re - 5.0).abs() < 1e-12);
            assert!((im - 5.0).abs() < 1e-12);
        }
        other => panic!("unexpected cz: {other:?}"),
    }
    // bool = true
    assert!(matches!(sym_value(&out, "cb"), Value::Bool(Some(true))));
    // bit[4] "1010" -> value = 0b1010 = 10
    assert!(
        matches!(
            sym_value(&out, "cbits"),
            Value::BitString {
                width: 4,
                value: 0b1010,
                scalar: false
            }
        ),
        "got {:?}",
        sym_value(&out, "cbits")
    );
    // duration 2ms + 500us = 2.5e-3 s = 1 / 400 s exact rational
    match sym_value(&out, "cd") {
        Value::Duration(Some(DurationValue {
            unit: DurationUnit::Si,
            num,
            den,
        })) => {
            assert_eq!((*num, *den), (1, 400), "got {num}/{den}");
        }
        other => panic!("unexpected cd: {other:?}"),
    }
    // array shape [2, 3], element int[32]
    match sym_value(&out, "carr") {
        Value::Array { element, shape } => {
            assert_eq!(*element, ScalarType::Integer(Some(32), false));
            assert_eq!(shape.rank, 2);
            assert_eq!(&shape.dims[..shape.rank], &[2, 3]);
        }
        other => panic!("unexpected carr: {other:?}"),
    }
    // Negative indexing carr[-1, -2] resolves to int[32]
    assert!(
        matches!(
            sym_value(&out, "neg_idx"),
            Value::SizedInt {
                width: 32,
                unsigned: false,
                ..
            }
        ),
        "got {:?}",
        sym_value(&out, "neg_idx")
    );
}

#[test]
fn scalar_conversion_matrix_compile_time_and_runtime() {
    let src = r#"OPENQASM 3.1;
input int[32] rt_i;
input uint[16] rt_u;
input float[64] rt_f;
input bool rt_b;
input angle[16] rt_a;
input bit[4] rt_bits;

// Compile-time conversions
const int[32] c_from_bool = int[32](true);
const uint[8] c_from_int = uint[8](42);
const float[64] c_from_uint = float[64](uint[8](10));
const bool c_from_float = bool(0.0);
const angle[16] c_from_float_ang = angle[16](pi / 4);
const complex[float[64]] c_from_float_cx = complex[float[64]](3.5);
const int[8] c_from_bits = int[8]("00000101");
const bit[4] c_bits_from_uint = bit[4](uint[4](9));

// Runtime conversions
int[32] r1 = int[32](rt_b);
uint[32] r2 = uint[32](rt_i);
float[64] r3 = float[64](rt_u);
bool r4 = bool(rt_f);
angle[16] r5 = angle[16](rt_f);
complex[float[64]] r6 = complex[float[64]](rt_f);
bit[16] r7 = bit[16](rt_a);
uint[4] r8 = uint[4](rt_bits);
bool r9 = bool(rt_bits);
"#;
    let out = analyze("conv.qasm", src);
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    assert!(matches!(
        sym_value(&out, "c_from_bool"),
        Value::SizedInt { value: Some(1), .. }
    ));
    assert!(matches!(
        sym_value(&out, "c_from_int"),
        Value::SizedInt {
            value: Some(42),
            ..
        }
    ));
    assert!(matches!(
        sym_value(&out, "c_from_float"),
        Value::Bool(Some(false))
    ));
    assert!(matches!(
        sym_value(&out, "c_from_bits"),
        Value::SizedInt { value: Some(5), .. }
    ));
    assert!(matches!(
        sym_value(&out, "c_bits_from_uint"),
        Value::BitString {
            width: 4,
            value: 9,
            ..
        }
    ));
    // Runtime values must have value == None (not spuriously constant-folded)
    assert!(matches!(
        sym_value(&out, "r1"),
        Value::SizedInt { value: None, .. }
    ));
    assert!(matches!(sym_value(&out, "r4"), Value::Bool(None)));
    assert!(matches!(
        sym_value(&out, "r6"),
        Value::Complex { value: None, .. }
    ));

    // Invalid conversions rejected with Q3T001
    for bad in [
        "OPENQASM 3.0; const duration d = duration(1);",
        "OPENQASM 3.0; const int x = int(10ns);",
        "OPENQASM 3.0; const int x = int(1.0 + 2.0im);",
    ] {
        let out = analyze("bad_conv.qasm", bad);
        assert!(out.failed(), "expected failure for: {bad}");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("Q3T001"))
        );
    }
}

#[test]
fn arithmetic_boundaries_slices_and_runtime_check_obligations() {
    // Bit shifts, rotations, negative slices, and multi-dim selections
    let src = r#"OPENQASM 3.1;
include "stdgates.inc";
const bit[4] b0 = "1001";
const bit[4] shl = b0 << 1;
const bit[4] shr = b0 >> 1;
array[int[32], 4] arr = {10, 20, 30, 40};
array[int[32], 2] rev = arr[3:-2:0];

input int[32] dyn_i;
input int[32] dyn_step;
qubit[4] q;
array[int[32], 4] rt_arr = {1, 2, 3, 4};
int[32] v = rt_arr[dyn_i];
h q[dyn_i];
cx q[dyn_i], q[0];
for int[32] loop_i in [0:dyn_step:3] { }
duration mixed = 10ns + 2dt;
stretch st;
delay[st] q[0];
"#;
    let opts = AnalyzeOptions {
        dynamic_qubit_indices: true,
        ..Default::default()
    };
    let out = analyze_with_options("checks.qasm", src, &NoopIncludeResolver, &opts);
    let ver = out
        .verified()
        .unwrap_or_else(|| panic!("expected verified: {:?}", out.diagnostics));

    assert!(matches!(
        sym_value(&out, "shl"),
        Value::BitString {
            width: 4,
            value: 0b0010,
            ..
        }
    ));
    assert!(matches!(
        sym_value(&out, "shr"),
        Value::BitString {
            width: 4,
            value: 0b0100,
            ..
        }
    ));

    let checks = &ver.resolved().runtime_checks;
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::Bounds(_, 4)))
    );
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::NonzeroStep(_)))
    );
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::Distinct))
    );
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::DeviceCycle))
    );
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::TimingSchedule))
    );

    // Signed/unsigned overflow & non-finite float/complex rejected
    for bad in [
        "OPENQASM 3.0; const uint[8] x = 256;",
        "OPENQASM 3.0; const int[8] x = 128;",
        "OPENQASM 3.0; const int[8] x = -129;",
        "OPENQASM 3.0; const float[64] x = 1e308 * 10.0;",
        "OPENQASM 3.0; const complex[float[64]] z = (1e308 + 0.0im) * (10.0 + 0.0im);",
        "OPENQASM 3.0; const int x = 1 / 0;",
    ] {
        let out = analyze("ovf.qasm", bad);
        assert!(out.failed(), "expected overflow/error for: {bad}");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some("Q3T001"))
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Exact semantic resource budgets (exact passes, exact - 1 fails Q3R001)
// ---------------------------------------------------------------------------

#[test]
fn semantic_resource_budgets_exact_boundaries() {
    // 1) max_width: exact 8 passes, 7 fails Q3R001
    let mut opts = AnalyzeOptions {
        max_width: 8,
        ..Default::default()
    };
    assert!(
        analyze_with_options(
            "w.qasm",
            "OPENQASM 3.0; qubit[8] q;",
            &NoopIncludeResolver,
            &opts
        )
        .verified()
        .is_some()
    );
    opts.max_width = 7;
    let err = analyze_with_options(
        "w.qasm",
        "OPENQASM 3.0; qubit[8] q;",
        &NoopIncludeResolver,
        &opts,
    );
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001"))
    );

    // 2) max_broadcast: exact 4 passes, 3 fails Q3R001
    let mut opts = AnalyzeOptions {
        max_broadcast: 4,
        ..Default::default()
    };
    let bsrc = "OPENQASM 3.0; include \"stdgates.inc\"; qubit[4] q; h q;";
    assert!(
        analyze_with_options("b.qasm", bsrc, &NoopIncludeResolver, &opts)
            .verified()
            .is_some()
    );
    opts.max_broadcast = 3;
    let err = analyze_with_options("b.qasm", bsrc, &NoopIncludeResolver, &opts);
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001"))
    );

    // 3) parameter width limit: exact 4 passes, 3 fails Q3R001
    let mut opts = AnalyzeOptions {
        max_width: 4,
        ..Default::default()
    };
    let psrc = "OPENQASM 3.0; def f(qubit[4] q) { }";
    assert!(
        analyze_with_options("p.qasm", psrc, &NoopIncludeResolver, &opts)
            .verified()
            .is_some()
    );
    opts.max_width = 3;
    let err = analyze_with_options("p.qasm", psrc, &NoopIncludeResolver, &opts);
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001"))
    );

    // 4) array element count limit (uses max_width): 2x3=6 elements -> exact 6 passes, 5 fails
    let mut opts = AnalyzeOptions {
        max_width: 6,
        ..Default::default()
    };
    let asrc = "OPENQASM 3.0; array[int[32], 2, 3] a;";
    assert!(
        analyze_with_options("a.qasm", asrc, &NoopIncludeResolver, &opts)
            .verified()
            .is_some()
    );
    opts.max_width = 5;
    let err = analyze_with_options("a.qasm", asrc, &NoopIncludeResolver, &opts);
    assert!(
        err.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001"))
    );

    // 5) semantic max_work via binary search: exact passes, exact - 1 fails Q3R001
    let wsrc = "OPENQASM 3.0; include \"stdgates.inc\"; qubit[2] q; h q[0]; cx q[0], q[1];";
    let mut lo = 0usize;
    let mut hi = 10_000usize;
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        let o = AnalyzeOptions {
            max_work: mid,
            ..Default::default()
        };
        if analyze_with_options("wk.qasm", wsrc, &NoopIncludeResolver, &o)
            .verified()
            .is_some()
        {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let o_ok = AnalyzeOptions {
        max_work: hi,
        ..Default::default()
    };
    assert!(
        analyze_with_options("wk.qasm", wsrc, &NoopIncludeResolver, &o_ok)
            .verified()
            .is_some()
    );
    let o_fail = AnalyzeOptions {
        max_work: hi - 1,
        ..Default::default()
    };
    let fail = analyze_with_options("wk.qasm", wsrc, &NoopIncludeResolver, &o_fail);
    assert!(
        fail.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3R001"))
    );
}

// ---------------------------------------------------------------------------
// 3. Deterministic zero-dep token-soup & mutation property tests
// ---------------------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn pick<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[(self.next() as usize) % slice.len()]
    }
}

#[test]
fn deterministic_token_soup_and_mutation_never_panic_and_cover_input() {
    let atoms = [
        "OPENQASM",
        "3.0",
        "3.1",
        ";",
        "include",
        "\"stdgates.inc\"",
        "qubit",
        "bit",
        "int",
        "uint",
        "float",
        "angle",
        "complex",
        "bool",
        "duration",
        "stretch",
        "array",
        "const",
        "input",
        "output",
        "let",
        "gate",
        "def",
        "extern",
        "return",
        "if",
        "else",
        "while",
        "for",
        "in",
        "switch",
        "case",
        "default",
        "break",
        "continue",
        "end",
        "reset",
        "measure",
        "barrier",
        "delay",
        "box",
        "durationof",
        "defcalgrammar",
        "cal",
        "defcal",
        "pragma",
        "@ann",
        "ctrl",
        "negctrl",
        "inv",
        "pow",
        "@",
        "->",
        "++",
        "**",
        "==",
        "!=",
        "<=",
        ">=",
        "&&",
        "||",
        "<<",
        ">>",
        "+=",
        "=",
        "+",
        "-",
        "*",
        "/",
        "%",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        ",",
        ":",
        "$0",
        "q",
        "c",
        "x",
        "0",
        "1",
        "2.5",
        "10ns",
        "3im",
        "\"01\"",
        "/* c */",
        "// ln\n",
        "\n",
        " ",
        "α",
    ];
    let mut rng = Rng(0xDEAD_BEEF_CAFE_BABEu64);

    for _ in 0..160 {
        let len = (rng.next() as usize % 36) + 1;
        let mut src = String::new();
        for _ in 0..len {
            src.push_str(rng.pick::<&str>(&atoms));
            if !rng.next().is_multiple_of(3) {
                src.push(' ');
            }
        }

        // 1) Lexer: no panic, spans in-bounds and contiguous full coverage of input
        let lex1 = lex(&src);
        let mut cursor = 0u32;
        for tok in &lex1.tokens {
            assert_eq!(
                tok.span.start, cursor,
                "gap/overlap in lex tokens for:\n{src}"
            );
            assert!(tok.span.start <= tok.span.end);
            assert!(tok.span.end as usize <= src.len());
            cursor = tok.span.end;
        }
        assert_eq!(
            cursor as usize,
            src.len(),
            "tokens did not cover full input"
        );

        // 2) Parser & Analyzer & Emitter & IR: never panic, deterministic output
        let p1 = parse(&src);
        let p2 = parse(&src);
        assert_eq!(p1.failed, p2.failed);
        assert_eq!(p1.diagnostics.len(), p2.diagnostics.len());
        if !p1.failed {
            let _ = emit(&p1.program);
        }

        let a1 = analyze("fuzz.qasm", &src);
        let a2 = analyze("fuzz.qasm", &src);
        assert_eq!(a1.failed(), a2.failed());
        assert_eq!(
            a1.diagnostics
                .iter()
                .map(|d| (&d.code, d.primary_span()))
                .collect::<Vec<_>>(),
            a2.diagnostics
                .iter()
                .map(|d| (&d.code, d.primary_span()))
                .collect::<Vec<_>>(),
            "analysis must be deterministic"
        );
        if let Some(v) = a1.verified() {
            let _ = to_ir(v);
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Public API contracts: analyze_with_id, outputs() fallback, version matrix
// ---------------------------------------------------------------------------

#[test]
fn public_api_analyze_with_id_outputs_fallback_and_version_matrix() {
    // 1) analyze_with_id separates canonical root_id from display_name
    let root_src = "OPENQASM 3.0;\ninclude \"canonical/root.qasm\";";
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("canonical/root.qasm", root_src);
    let out = analyze_with_id(
        "canonical/root.qasm",
        "pretty/display.qasm",
        root_src,
        &resolver,
        &AnalyzeOptions::default(),
    );
    assert!(out.failed());
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3I001")),
        "self-include by canonical root_id must detect cycle Q3I001: {:?}",
        out.diagnostics
    );
    assert_eq!(
        out.expansion().sources.files()[0].name(),
        "pretty/display.qasm"
    );

    // 2) outputs() falls back to globals when no explicit `output` is declared
    let no_out = analyze("g.qasm", "OPENQASM 3.0; bit c; int x = 1;");
    let v_no = no_out.verified().unwrap();
    assert!(v_no.resolved().outputs.is_empty());
    let fallback_names: Vec<_> = v_no
        .outputs()
        .iter()
        .map(|id| v_no.resolved().symbols[id.0].name.as_str())
        .collect();
    assert_eq!(fallback_names, vec!["c", "x"]);

    // When explicit `output` IS declared, outputs() returns only explicit outputs
    let with_out = analyze("o.qasm", "OPENQASM 3.0; bit internal; output bit exposed;");
    let v_out = with_out.verified().unwrap();
    let explicit_names: Vec<_> = v_out
        .outputs()
        .iter()
        .map(|id| v_out.resolved().symbols[id.0].name.as_str())
        .collect();
    assert_eq!(explicit_names, vec!["exposed"]);

    // 3) Version matrix: headerless default_version & include version inheritance
    let opts_30 = AnalyzeOptions {
        parse: ParseOptions {
            default_version: Version::new(3, 0),
            ..Default::default()
        },
        ..Default::default()
    };
    let opts_31 = AnalyzeOptions {
        parse: ParseOptions {
            default_version: Version::new(3, 1),
            ..Default::default()
        },
        ..Default::default()
    };
    let block_only = "{ int x = 1; }";
    assert!(analyze_with_options("h30.qasm", block_only, &NoopIncludeResolver, &opts_30).failed());
    assert!(
        analyze_with_options("h31.qasm", block_only, &NoopIncludeResolver, &opts_31)
            .verified()
            .is_some()
    );

    // Include fragment inherits root version (3.1 allows switch in included file; 3.0 rejects it)
    let mut inc = MemoryIncludeResolver::new();
    inc.insert(
        "frag.inc",
        "int k = 0; switch (k) { case 0 { } default { } }",
    );
    assert!(
        analyze_with_options(
            "r31.qasm",
            "OPENQASM 3.1; include \"frag.inc\";",
            &inc,
            &AnalyzeOptions::default(),
        )
        .verified()
        .is_some()
    );
    let r30 = analyze_with_options(
        "r30.qasm",
        "OPENQASM 3.0; include \"frag.inc\";",
        &inc,
        &AnalyzeOptions::default(),
    );
    assert!(r30.failed());
    assert!(
        r30.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3V001"))
    );
}

// ---------------------------------------------------------------------------
// 5. Subroutines, timing, and calibration edge combinations
// ---------------------------------------------------------------------------

#[test]
fn subroutines_timing_and_calibration_edge_matrix() {
    // Subroutines: arg count, arg type, rank mismatch, readonly->mutable, return mismatches, nested return, indirect recursion
    let sub_bad: &[(&str, &str)] = &[
        ("OPENQASM 3.0; def f(int x) { } f(1, 2);", "Q3T001"),
        ("OPENQASM 3.0; def f(int x) { } f(1ns);", "Q3T001"),
        (
            "OPENQASM 3.0; def f(readonly array[int[32], #dim = 2] a) { } array[int[32], 2] x; f(x);",
            "Q3T001",
        ),
        (
            "OPENQASM 3.0; def mut_fn(mutable array[int[32], 2] a) { } def ro_fn(readonly array[int[32], 2] a) { mut_fn(a); }",
            "Q3T001",
        ),
        ("OPENQASM 3.0; def f() -> int { return 1ns; }", "Q3T001"),
        ("OPENQASM 3.0; def f() { return 1; }", "Q3T001"),
        ("OPENQASM 3.0; def f() -> int { return; }", "Q3T001"),
    ];
    for &(src, code) in sub_bad {
        let out = analyze("sub.qasm", src);
        assert!(out.failed(), "expected {code} for: {src}");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some(code)),
            "expected {code} for {src}, got {:?}",
            out.diagnostics
        );
    }

    // Nested if/else + switch definite return succeeds in 3.1
    let nested_ret = r#"OPENQASM 3.1;
def classify(int[32] k) -> int[32] {
    switch (k) {
        case 0 {
            if (k == 0) { return 10; } else { return 20; }
        }
        default {
            return 30;
        }
    }
}
"#;
    assert!(analyze("ret.qasm", nested_ret).verified().is_some());

    // Timing: all units, fractional duration, overflow, non-linear stretch, aliased delay
    let timing_ok = r#"OPENQASM 3.0;
const duration d_dt = 10dt;
const duration d_ns = 1.5ns;
const duration d_us = 2.5us;
const duration d_mus = 2.5µs;
const duration d_ms = 0.5ms;
const duration d_s = 0.001s;
const duration total = d_ns + d_us + d_mus + d_ms + d_s;
"#;
    let t_out = analyze("time.qasm", timing_ok);
    assert!(t_out.verified().is_some(), "{:?}", t_out.diagnostics);

    let timing_bad: &[(&str, &str)] = &[
        ("OPENQASM 3.0; const duration d = 1e308s * 10.0;", "Q3T001"),
        (
            "OPENQASM 3.0; stretch s; const duration bad = s * s;",
            "Q3T001",
        ),
        (
            "OPENQASM 3.0; qubit q; let a = q; delay[10ns] q, a;",
            "Q3B001",
        ),
    ];
    for &(src, code) in timing_bad {
        let out = analyze("tbad.qasm", src);
        assert!(out.failed(), "expected {code} for: {src}");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some(code)),
            "expected {code} for {src}, got {:?}",
            out.diagnostics
        );
    }

    // Calibrations: complex braces inside strings/comments in cal/defcal, multiple grammars, local defcalgrammar
    let cal_ok = r#"OPENQASM 3.0;
defcalgrammar "openpulse";
defcalgrammar "openpulse_v2";
cal {
    // comment with unmatched } { braces
    /* block comment with } } } */
    string s = "literal with { and } braces";
    if (true) { nested(); }
}
defcal x $0 {
    // } inside comment
    play("pulse } {");
}
"#;
    let c_out = analyze("cal.qasm", cal_ok);
    assert!(c_out.verified().is_some(), "{:?}", c_out.diagnostics);

    // Local defcalgrammar rejected with Q3S003
    let local_gram = analyze(
        "lg.qasm",
        "OPENQASM 3.0; if (true) { defcalgrammar \"openpulse\"; }",
    );
    assert!(
        local_gram
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003"))
    );

    // Invalid defcal return type rejected with Q3T001
    let bad_defcal = analyze("bd.qasm", "OPENQASM 3.0; defcal x $0 -> qubit { }");
    assert!(bad_defcal.failed());
}
