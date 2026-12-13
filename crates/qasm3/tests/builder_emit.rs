//! Q3-3 unit tests for ProgramBuilder, canonical emit, and emit_resolved.

use qasmkit_common::{MemoryIncludeResolver, Version};
use qasmkit_qasm3::{
    AnalyzeOptions, EmitOptions, ParseOptions, ProgramBuilder, analyze, analyze_with_options,
    ast::{ExprId, Modifier},
    emit, emit_resolved, parse, to_ir,
};

#[test]
fn builder_constructs_and_emits_verified_feedback_circuit() {
    let mut b = ProgramBuilder::new();
    b.include("stdgates.inc").unwrap();
    b.qubit_reg("q", 2).unwrap();
    b.bit_reg("flag", 1, None).unwrap();
    b.bit_reg("res", 1, None).unwrap();
    let q = b.ident("q").unwrap();
    b.reset(q).unwrap();

    let q0 = {
        let q = b.ident("q").unwrap();
        let i0 = b.int(0).unwrap();
        b.index_single(q, i0).unwrap()
    };
    b.gate_call("h", vec![], vec![], vec![q0]).unwrap();

    let (q0, q1) = {
        let qa = b.ident("q").unwrap();
        let i0 = b.int(0).unwrap();
        let qb = b.ident("q").unwrap();
        let i1 = b.int(1).unwrap();
        (
            b.index_single(qa, i0).unwrap(),
            b.index_single(qb, i1).unwrap(),
        )
    };
    b.gate_call("cx", vec![], vec![], vec![q0, q1]).unwrap();

    let flag0 = {
        let f = b.ident("flag").unwrap();
        let i0 = b.int(0).unwrap();
        b.index_single(f, i0).unwrap()
    };
    let meas_q0 = {
        let q = b.ident("q").unwrap();
        let i0 = b.int(0).unwrap();
        let q0 = b.index_single(q, i0).unwrap();
        b.measure_expr(q0).unwrap()
    };
    b.assign(flag0, "=", meas_q0).unwrap();

    let cond = {
        let f = b.ident("flag").unwrap();
        b.cast(ProgramBuilder::simple_type("bool", None), f)
            .unwrap()
    };
    b.if_stmt(
        cond,
        |b| {
            let q = b.ident("q").unwrap();
            let i1 = b.int(1).unwrap();
            let q1 = b.index_single(q, i1)?;
            b.gate_call("x", vec![], vec![], vec![q1])?;
            Ok(())
        },
        None::<fn(&mut ProgramBuilder) -> Result<(), _>>,
    )
    .unwrap();

    let res0 = {
        let r = b.ident("res").unwrap();
        let i0 = b.int(0).unwrap();
        b.index_single(r, i0).unwrap()
    };
    let meas_q1 = {
        let q = b.ident("q").unwrap();
        let i1 = b.int(1).unwrap();
        let q1 = b.index_single(q, i1).unwrap();
        b.measure_expr(q1).unwrap()
    };
    b.assign(res0, "=", meas_q1).unwrap();

    let program = b.build().unwrap();
    let text = emit(&program).unwrap();
    let again = emit(&parse(&text).program).unwrap();
    assert_eq!(text, again);

    let out = analyze("built.qasm", &text);
    let verified = out.verified().expect("built program should verify");
    assert!(to_ir(verified).is_ok());
}

#[test]
fn builder_rejects_foreign_ids_and_budgets() {
    let mut b = ProgramBuilder::new();
    assert!(b.reset(ExprId(99)).is_err());
    assert!(b.float(f64::NAN).is_err());

    let mut tiny = ProgramBuilder::with_options(ParseOptions {
        max_nodes: 2,
        ..Default::default()
    });
    assert!(tiny.ident("a").is_ok());
    assert!(tiny.ident("b").is_ok());
    assert!(tiny.ident("c").is_err());

    let mut bad_ver = ProgramBuilder::with_version(Version::new(2, 0));
    bad_ver.qubit("q").unwrap();
    assert!(bad_ver.build().is_err());
}

#[test]
fn emit_rejects_error_nodes_and_unsafe_includes() {
    let bad = parse("OPENQASM 3.0; ???; bit b;");
    assert!(bad.failed);
    assert!(emit(&bad.program).is_err());

    let mut b = ProgramBuilder::new();
    b.include("bad\npath.inc").unwrap();
    assert!(emit(&b.build().unwrap()).is_err());

    let mut b = ProgramBuilder::new();
    let q = b.ident("q").unwrap();
    b.gate_call(
        "x",
        vec![Modifier {
            name: ProgramBuilder::name("bogus"),
            arg: None,
        }],
        vec![],
        vec![q],
    )
    .unwrap();
    assert!(emit(&b.build().unwrap()).is_err());
}

#[test]
fn emit_resolved_supports_preserving_and_inlining_includes() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("helpers.inc", "gate pair a, b { h a; cx a, b; }");
    let src = r#"OPENQASM 3.0;
        include "stdgates.inc";
        include "helpers.inc";
        qubit[2] q;
        reset q;
        pair q[0], q[1];
    "#;
    let out = analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::default());
    let verified = out.verified().unwrap();

    // Default preserves includes.
    let preserved = emit_resolved(verified, &EmitOptions::default()).unwrap();
    assert!(preserved.contains(r#"include "helpers.inc";"#));
    assert!(preserved.contains(r#"include "stdgates.inc";"#));

    // Inlining flattens helpers.inc while keeping stdgates.inc, so it re-analyzes without resolver.
    let inlined = emit_resolved(
        verified,
        &EmitOptions {
            inline_includes: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!inlined.contains("helpers.inc"));
    assert!(inlined.contains("gate pair a, b"));
    assert!(analyze("inlined.qasm", &inlined).verified().is_some());
}
