use qasmkit_qasm3::{
    ProgramBuilder,
    ast::{ArrayRefDims, ArrayRefKind, Param, ParamType},
    emit, emit_resolved,
    semantic::{Binding, Value},
    to_ir,
};

#[test]
fn def_and_extern_valid_signatures_calls_and_roundtrip() {
    let source = r#"
OPENQASM 3.1;
include "stdgates.inc";

const int[32] SCALE = 2;

extern host_score(int[32], readonly array[float[64], #dim = 1]) -> float[64];
extern host_log(int[32]);

def entangle_and_measure(qubit a, qubit b) -> bit[2] {
    h a;
    cx a, b;
    bit[2] out;
    out[0] = measure a;
    out[1] = measure b;
    return out;
}

def scale_array(mutable array[int[32], #dim = 1] dst, readonly array[int[32], #dim = 1] src) -> uint {
    uint n = sizeof(dst);
    for int[32] i in [0:1:int[32](n) - 1] {
        dst[i] = src[i] * SCALE;
    }
    return n;
}

def measure_direct(qubit q) -> bit {
    h q;
    return measure q;
}

def noop() {
    return;
}

qubit[2] q;
reset q;
bit[2] res = entangle_and_measure(q[0], q[1]);
bit single = measure_direct(q[0]);
noop();

array[int[32], 4] a = {1, 2, 3, 4};
array[int[32], 4] b = {0, 0, 0, 0};
uint len = scale_array(b, a);

array[float[64], 2] weights = {0.25, 0.75};
float[64] score = host_score(3, weights);
host_log(42);
"#;

    let analyzed = qasmkit_qasm3::analyze("subroutines.qasm", source);
    let verified = analyzed
        .verified()
        .unwrap_or_else(|| panic!("expected valid program, got: {:?}", analyzed.diagnostics));

    let resolved = verified.resolved();
    assert_eq!(resolved.subroutines.len(), 4);
    assert_eq!(resolved.externs.len(), 2);
    assert!(resolved.recursive_subroutines.is_empty());

    // Side-effect summary checks.
    for &sym in &resolved.subroutines {
        let Binding::Subroutine(sig) = &resolved.symbols[sym.0].kind else {
            panic!("expected subroutine binding");
        };
        match resolved.symbols[sym.0].name.as_str() {
            "entangle_and_measure" | "scale_array" | "measure_direct" => {
                assert!(sig.has_side_effects, "{}", resolved.symbols[sym.0].name);
            }
            "noop" => assert!(!sig.has_side_effects),
            other => panic!("unexpected subroutine {other}"),
        }
    }

    // Canonical emit -> re-parse -> re-analyze roundtrip.
    let emitted = emit_resolved(verified, &Default::default()).expect("emit_resolved");
    let reanalyzed = qasmkit_qasm3::analyze("subroutines_rt.qasm", &emitted);
    assert!(
        reanalyzed.verified().is_some(),
        "roundtrip failed: {:?}\n{}",
        reanalyzed.diagnostics,
        emitted
    );
    let emitted_twice = emit(&reanalyzed.expansion().files[0].program).expect("second emit");
    assert_eq!(emitted, emitted_twice);

    // Lowering to IR must accurately reject subroutines with Q3C001.
    let err = to_ir(verified).expect_err("subroutines are not yet supported in IR");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn direct_recursion_vs_recursive_gate_layering() {
    // 1. Recursive gate must fail in semantic analysis (Q3S004).
    let bad_gate = "OPENQASM 3.0;\ngate g q { g q; }\nqubit q;\ng q;\n";
    let gate_res = qasmkit_qasm3::analyze("rec_gate.qasm", bad_gate);
    assert!(gate_res.verified().is_none());
    assert!(
        gate_res
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S004")),
        "{:?}",
        gate_res.diagnostics
    );

    // 2. Direct recursive subroutine is valid in the language, recorded in
    //    `recursive_subroutines`, roundtrips cleanly, and is rejected at IR lowering.
    let rec_def = r#"
OPENQASM 3.0;
def fact(int[32] n) -> int[32] {
    if (n <= 1) {
        return 1;
    } else {
        return n * fact(n - 1);
    }
}
int[32] y = fact(5);
"#;
    let res = qasmkit_qasm3::analyze("rec_def.qasm", rec_def);
    let verified = res
        .verified()
        .unwrap_or_else(|| panic!("expected recursive def to verify: {:?}", res.diagnostics));
    assert_eq!(verified.resolved().recursive_subroutines.len(), 1);
    let sym = verified.resolved().recursive_subroutines[0];
    let Binding::Subroutine(sig) = &verified.resolved().symbols[sym.0].kind else {
        panic!("expected subroutine");
    };
    assert!(sig.recursive);

    let emitted = emit_resolved(verified, &Default::default()).expect("emit recursive def");
    assert!(
        qasmkit_qasm3::analyze("rec_rt.qasm", &emitted)
            .verified()
            .is_some()
    );

    let err = to_ir(verified).expect_err("IR rejects recursive subroutines");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn subroutine_scope_isolation_and_global_capture_rejection() {
    // Capturing mutable global variable must fail with Q3S003.
    let capture_var = r#"
OPENQASM 3.0;
int[32] g = 1;
def f() -> int[32] {
    return g;
}
"#;
    let r1 = qasmkit_qasm3::analyze("cap_var.qasm", capture_var);
    assert!(r1.verified().is_none());
    assert!(
        r1.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        r1.diagnostics
    );

    // Capturing global virtual qubit must fail with Q3S003.
    let capture_qubit = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
def f() {
    h q;
}
"#;
    let r2 = qasmkit_qasm3::analyze("cap_q.qasm", capture_qubit);
    assert!(r2.verified().is_none());
    assert!(
        r2.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        r2.diagnostics
    );

    // Defining `def` or `extern` inside a block must fail with Q3S003.
    let nested_def = "OPENQASM 3.1;\n{\n    def inner() {}\n}\n";
    let r3 = qasmkit_qasm3::analyze("nested_def.qasm", nested_def);
    assert!(r3.verified().is_none());
    assert!(
        r3.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        r3.diagnostics
    );

    // Calling a subroutine inside a gate body must fail with Q3S003.
    let call_in_gate = r#"
OPENQASM 3.0;
def helper(qubit q) { }
gate my_gate a { helper(a); }
"#;
    let r4 = qasmkit_qasm3::analyze("call_in_gate.qasm", call_in_gate);
    assert!(r4.verified().is_none());
    assert!(
        r4.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        r4.diagnostics
    );
}

#[test]
fn array_reference_mutability_aliasing_and_concat_rules() {
    // 1. Writing to a readonly array parameter must fail.
    let write_ro = r#"
OPENQASM 3.0;
def bad(readonly array[int[32], 4] a) {
    a[0] = 7;
}
"#;
    assert!(
        qasmkit_qasm3::analyze("ro_write.qasm", write_ro)
            .verified()
            .is_none()
    );

    // 2. Passing a readonly array parameter to a mutable array parameter must fail.
    let ro_to_mut = r#"
OPENQASM 3.0;
def mutate(mutable array[int[32], 4] x) { x[0] = 1; }
def wrap(readonly array[int[32], 4] r) { mutate(r); }
"#;
    assert!(
        qasmkit_qasm3::analyze("ro_to_mut.qasm", ro_to_mut)
            .verified()
            .is_none()
    );

    // 3. Mutable array aliasing another array argument must fail with Q3B001.
    let mut_alias = r#"
OPENQASM 3.0;
def combine(mutable array[int[32], 4] dst, readonly array[int[32], 4] src) {
    dst[0] = src[0];
}
array[int[32], 4] a = {1, 2, 3, 4};
combine(a, a);
"#;
    let r_alias = qasmkit_qasm3::analyze("mut_alias.qasm", mut_alias);
    assert!(r_alias.verified().is_none());
    assert!(
        r_alias
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3B001")),
        "{:?}",
        r_alias.diagnostics
    );

    // 4. Two readonly arguments referencing the same array ARE allowed.
    let ro_alias_ok = r#"
OPENQASM 3.0;
def dot(readonly array[int[32], 4] x, readonly array[int[32], 4] y) -> int[32] {
    return x[0] * y[0];
}
array[int[32], 4] a = {1, 2, 3, 4};
int[32] d = dot(a, a);
"#;
    let r_ok = qasmkit_qasm3::analyze("ro_alias_ok.qasm", ro_alias_ok);
    assert!(r_ok.verified().is_some(), "{:?}", r_ok.diagnostics);

    // 5. Overlapping quantum arguments in a subroutine call must fail with Q3B001.
    let q_alias = r#"
OPENQASM 3.0;
def pair(qubit[2] qs, qubit single) { }
qubit[2] q;
pair(q, q[1]);
"#;
    let r_q = qasmkit_qasm3::analyze("q_alias.qasm", q_alias);
    assert!(r_q.verified().is_none());
    assert!(
        r_q.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3B001")),
        "{:?}",
        r_q.diagnostics
    );

    // 6. Array concatenation cannot be passed directly to def/extern (§6.3).
    let concat_arg = r#"
OPENQASM 3.0;
def inspect(readonly array[int[32], 4] x) { }
array[int[32], 2] a = {1, 2};
inspect(a ++ a);
"#;
    assert!(
        qasmkit_qasm3::analyze("concat_arg.qasm", concat_arg)
            .verified()
            .is_none()
    );
}

#[test]
fn return_paths_void_value_context_and_non_const_extern() {
    // Missing return on else branch must fail with Q3S005.
    let missing_ret = r#"
OPENQASM 3.0;
def maybe(bool c) -> int[32] {
    if (c) {
        return 1;
    }
}
"#;
    let r1 = qasmkit_qasm3::analyze("missing_ret.qasm", missing_ret);
    assert!(r1.verified().is_none());
    assert!(
        r1.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S005")),
        "{:?}",
        r1.diagnostics
    );

    // Switch with default where all arms return is accepted.
    let switch_ret = r#"
OPENQASM 3.1;
def pick(int[32] k) -> int[32] {
    switch (k) {
        case 0 { return 10; }
        default { return 20; }
    }
}
"#;
    let r2 = qasmkit_qasm3::analyze("switch_ret.qasm", switch_ret);
    assert!(r2.verified().is_some(), "{:?}", r2.diagnostics);

    // Return outside subroutine must fail with Q3S003.
    let top_ret = "OPENQASM 3.0;\nreturn;\n";
    let r3 = qasmkit_qasm3::analyze("top_ret.qasm", top_ret);
    assert!(r3.verified().is_none());
    assert!(
        r3.diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3S003")),
        "{:?}",
        r3.diagnostics
    );

    // Void subroutine used as value must fail.
    let void_val = r#"
OPENQASM 3.0;
def v() { }
int[32] x = v();
"#;
    assert!(
        qasmkit_qasm3::analyze("void_val.qasm", void_val)
            .verified()
            .is_none()
    );

    // Extern cannot accept quantum parameters.
    let ext_q = "OPENQASM 3.0;\nextern bad(qubit);\n";
    assert!(
        qasmkit_qasm3::analyze("ext_q.qasm", ext_q)
            .verified()
            .is_none()
    );

    // Extern call is never a compile-time constant.
    let ext_const = r#"
OPENQASM 3.0;
extern f(int[32]) -> int[32];
const int[32] K = f(1);
"#;
    assert!(
        qasmkit_qasm3::analyze("ext_const.qasm", ext_const)
            .verified()
            .is_none()
    );
}

#[test]
fn builder_constructs_subroutine_and_extern() {
    let mut b = ProgramBuilder::new();
    let dim1 = b.int(1).unwrap();
    b.extern_stmt(
        "compute",
        vec![ParamType::ArrayRef {
            kind: ArrayRefKind::Readonly,
            element: ProgramBuilder::simple_type("int", None),
            dimensions: ArrayRefDims::Dim(dim1),
        }],
        Some(ProgramBuilder::simple_type("int", None)),
    )
    .unwrap();
    let x_param = Param {
        ty: ParamType::Scalar(ProgramBuilder::simple_type("int", None)),
        name: ProgramBuilder::name("x"),
        span: qasmkit_common::Span::DUMMY,
    };
    b.def_stmt(
        "double_it",
        vec![x_param],
        Some(ProgramBuilder::simple_type("int", None)),
        |b| {
            let x = b.ident("x")?;
            let two = b.int(2)?;
            let prod = b.binary("*", x, two)?;
            b.return_stmt(Some(prod))?;
            Ok(())
        },
    )
    .unwrap();
    let program = b.build().expect("build");
    let text = emit(&program).expect("emit");
    let analyzed = qasmkit_qasm3::analyze("built_sub.qasm", &text);
    let verified = analyzed.verified().unwrap_or_else(|| {
        panic!(
            "expected valid built program: {:?}\n{}",
            analyzed.diagnostics, text
        )
    });
    assert_eq!(verified.resolved().externs.len(), 1);
    assert_eq!(verified.resolved().subroutines.len(), 1);
    // Verify `double_it` signature return type is Int.
    let sym = verified.resolved().subroutines[0];
    let Binding::Subroutine(sig) = &verified.resolved().symbols[sym.0].kind else {
        panic!("expected subroutine");
    };
    assert_eq!(sig.return_type, Some(Value::Int(None)));
}
