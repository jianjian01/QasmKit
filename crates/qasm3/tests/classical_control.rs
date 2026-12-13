//! Q3-4 acceptance tests: classical types, conversions, builtins, arrays,
//! dynamic indexing, I/O interfaces, loops, 3.1 switch, and emit roundtrips.

use qasmkit_common::NoopIncludeResolver;
use qasmkit_qasm3::{
    AnalyzeOptions, analyze, analyze_with_options, emit, parse, semantic::RuntimeCheckKind, to_ir,
};

fn ok(src: &str) -> qasmkit_qasm3::FullAnalyzeOutput {
    let out = analyze("test.qasm", src);
    assert!(out.verified().is_some(), "{src}\n{:?}", out.diagnostics);
    out
}

fn fail(src: &str) -> qasmkit_qasm3::FullAnalyzeOutput {
    let out = analyze("test.qasm", src);
    assert!(out.verified().is_none(), "expected failure for:\n{src}");
    out
}

#[test]
fn scalar_types_conversions_and_builtins() {
    ok(r#"OPENQASM 3.1;
        const bool b = true;
        const int[8] s = -128;
        const uint[8] u = 255;
        const float[32] f32 = 1.5;
        const float[64] f64 = 2.5;
        const angle[16] a = pi / 2;
        const complex[float[64]] z = 1.0 + 2.0im;
        const complex[float[32]] z32 = 1.0 + 0.5im;
        float r = real(z) + imag(z) + sin(a) + cos(0.0) + tan(0.0)
                + arcsin(0.5) + arccos(0.5) + arctan(1.0)
                + exp(0.0) + log(1.0) + sqrt(4.0) + ceiling(1.2) + floor(1.8)
                + mod(5.5, 2.0) + pow(2.0, 3.0);
        bit[8] bits = bit[8](u);
        uint n = popcount(bits);
        bit[8] r1 = rotl(bits, 2);
        bit[8] r2 = rotr(bits, 3);
        int[8] trunc = int[8](f64);
        bool flag = bool(bits);
        angle[8] ang = angle[8](bits);
        bits = bit[8](ang);
        r += 1.0;
        n *= 2;
    "#);

    // Invalid conversions, domains, precisions, and const mutations.
    for bad in [
        "OPENQASM 3.1; float[16] x;",
        "OPENQASM 3.1; int x = 1ns;",
        "OPENQASM 3.1; uint x = -1;",
        "OPENQASM 3.1; bit[2] b; bool x = b;",
        "OPENQASM 3.1; float x = sqrt(-1.0);",
        "OPENQASM 3.1; float x = log(0.0);",
        "OPENQASM 3.1; float x = arcsin(2.0);",
        "OPENQASM 3.1; float x = arccos(-1.5);",
        "OPENQASM 3.1; int x = mod(5, 0);",
        "OPENQASM 3.1; complex[int] z;",
        "OPENQASM 3.1; const int x = 1; x = 2;",
        "OPENQASM 3.1; const int x = 1; x += 1;",
        "OPENQASM 3.1; bit[4] b; angle[8] a = angle[8](b);",
    ] {
        fail(bad);
    }
}

#[test]
fn arrays_multi_index_sizeof_and_concatenation() {
    ok(r#"OPENQASM 3.1;
        array[int[8], 2] a = {1, 2};
        array[int[8], 4] b = a ++ a;
        array[float[64], 2, 3] m = {{1.0, 2.0, 3.0}, {4.0, 5.0, 6.0}};
        const uint d0 = sizeof(m);
        const uint d1 = sizeof(m, 1);
        qubit[d0 + d1] q;
        float x = m[0, 2];
        array[float[64], 3] row = m[1];
        m[0, 1] += 2.5;
        int i = 0;
        int[8] dyn = b[i];
    "#);

    // Array shape, rank, scope, and concatenation errors.
    for bad in [
        "OPENQASM 3.1; array[int[8], 2] a = {1, 2, 3};",
        "OPENQASM 3.1; array[int[8], 2, 2] a = {1, 2};",
        "OPENQASM 3.1; array[int[8], 1, 1, 1, 1, 1, 1, 1, 1] too_deep;",
        "OPENQASM 3.1; if (true) { array[int[8], 2] local_arr; }",
        "OPENQASM 3.1; array[int[8], 2] a; array[int[8], 5] b = a ++ a;",
        "OPENQASM 3.1; array[int[8], 2] a; uint n = sizeof(a, 1);",
        "OPENQASM 3.1; array[int[8], 2] a; int[8] x = a[2];",
    ] {
        fail(bad);
    }
}

#[test]
fn dynamic_indexing_records_runtime_checks_and_blocks_static_ir() {
    let src = r#"OPENQASM 3.1;
        include "stdgates.inc";
        qubit[4] q;
        reset q;
        int i = 1;
        int j = 2;
        cx q[i], q[j];
    "#;
    // Default config rejects dynamic qubit indices.
    fail(src);

    // Enabled config accepts and records Bounds + Distinct obligations.
    let opts = AnalyzeOptions {
        dynamic_qubit_indices: true,
        ..Default::default()
    };
    let out = analyze_with_options("dyn.qasm", src, &NoopIncludeResolver, &opts);
    let verified = out.verified().expect("dynamic qubit indices allowed");
    let checks = &verified.resolved().runtime_checks;
    assert!(
        checks
            .iter()
            .filter(|c| matches!(c.kind, RuntimeCheckKind::Bounds(_, 4)))
            .count()
            >= 2
    );
    assert!(
        checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::Distinct))
    );

    // Static IR lowering must reject dynamic indexing with Q3C001.
    let err = to_ir(verified).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn io_declarations_control_outputs_and_immutability() {
    let src = r#"OPENQASM 3.1;
        input int[32] mode;
        output bit result;
        qubit q;
        reset q;
        switch (mode) {
            case 0, 2 { U(pi, 0, pi) q; }
            default { }
        }
        result = measure q;
    "#;
    let out = ok(src);
    let verified = out.verified().unwrap();
    assert_eq!(verified.resolved().inputs.len(), 1);
    assert_eq!(verified.resolved().outputs.len(), 1);
    assert_eq!(verified.outputs(), verified.resolved().outputs.as_slice());

    // IR bridge reports capability gap at input declaration.
    let err = to_ir(verified).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    // Input cannot be mutated; I/O requires global scope.
    fail("OPENQASM 3.1; input int[32] x; x = 1;");
    fail("OPENQASM 3.1; if (true) { output bit c; }");

    // Roundtrip emit -> parse -> analyze.
    let parsed = parse(src);
    assert!(!parsed.failed);
    let printed = emit(&parsed.program).unwrap();
    let again = emit(&parse(&printed).program).unwrap();
    assert_eq!(printed, again);
    ok(&printed);
}

#[test]
fn loops_switch_blocks_and_version_gating() {
    // 3.0 allows `switch` as an identifier, rejects 3.1 switch syntax and standalone blocks.
    ok("OPENQASM 3.0; int switch = 1; switch += 2;");
    fail("OPENQASM 3.0; int x; switch (x) { case 0 {} }");
    fail("OPENQASM 3.0; { int x = 1; }");

    // 3.1 allows standalone blocks, while, for, break, continue, end, and switch.
    let src = r#"OPENQASM 3.1;
        {
            int x = 0;
            while (x < 3) {
                x += 1;
                if (x == 2) { continue; }
                if (x == 3) { break; }
            }
        }
        array[int[8], 3] vals = {1, 2, 3};
        bit[2] bits = "01";
        int acc = 0;
        for int i in [0:1:4] { acc += i; }
        for int i in {1, 3, 5} { acc += i; }
        for int[8] v in vals { acc += int(v); }
        for bit b in bits { if (b) { acc += 1; } }
        switch (acc) {
            case 0, 1 { acc = 10; }
            case 2 { acc = 20; }
            default { end; }
        }
    "#;
    ok(src);
    let printed = emit(&parse(src).program).unwrap();
    assert_eq!(printed, emit(&parse(&printed).program).unwrap());
    ok(&printed);

    // Invalid switch & loop forms.
    for bad in [
        "OPENQASM 3.1; float f; switch (f) { case 0 {} }",
        "OPENQASM 3.1; int x; switch (x) {}",
        "OPENQASM 3.1; int x; switch (x) { default {} }",
        "OPENQASM 3.1; int x; switch (x) { case 1 {} case 1 {} }",
        "OPENQASM 3.1; int x; switch (x) { default {} case 1 {} }",
        "OPENQASM 3.1; int x; switch (x) { case 0 {} default {} default {} }",
        "OPENQASM 3.1; break;",
        "OPENQASM 3.1; continue;",
        "OPENQASM 3.1; int x; switch (x) { case 0 { break; } }",
        "OPENQASM 3.1; for int i in [0:0:2] {}",
    ] {
        fail(bad);
    }

    // Runtime step in `for` range records NonzeroStep obligation.
    let step_out = ok("OPENQASM 3.1; int s = 1; for int i in [0:s:4] {}");
    assert!(
        step_out
            .verified()
            .unwrap()
            .resolved()
            .runtime_checks
            .iter()
            .any(|c| matches!(c.kind, RuntimeCheckKind::NonzeroStep(_)))
    );
}
