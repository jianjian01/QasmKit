//! Systematic tests for `emit`, `emit_program_with_options`, `emit_resolved`,
//! `EmitError::is_budget_error`, and `ProgramBuilder`:
//! - Round-trip coverage for every `Stmt`, `Expr`, `Selection`, and `ParamType` variant.
//! - Complete operator precedence and associativity matrix.
//! - Invalid AST rejection (dangling IDs, cycles, bad tokens/operators/modifiers, braceless multi-stmt blocks).
//! - Injection prevention (include quotes, annotation/pragma newlines, defcalgrammar, unbalanced cal bodies).
//! - Exact `max_bytes` boundaries and `is_budget_error` classification.
//! - `preserve_stdlib_include = false` rejection.
//! - `ProgramBuilder` public API happy path, foreign IDs, numeric extremes, depth limits, closure error recovery.
//! - Deep nesting emit and small-stack drop safety.

use qasmkit_common::{MemoryIncludeResolver, Span, Version};
use qasmkit_qasm3::{
    AnalyzeOptions, EmitOptions, ParseOptions, Program, ProgramBuilder, analyze_with_options,
    ast::{
        Annotation, ArrayRefDims, ArrayRefKind, Block, Expr, ExprId, Modifier, Name, Node, Param,
        ParamType, Selection, Stmt, StmtId, Type,
    },
    emit, emit_program_with_options, emit_resolved, parse,
};

fn node<T>(kind: T) -> Node<T> {
    Node {
        span: Span::DUMMY,
        tokens: 0..0,
        kind,
    }
}

fn name(s: &str) -> Name {
    Name {
        text: s.to_owned(),
        span: Span::DUMMY,
    }
}

fn empty_program(version: Version) -> Program {
    Program {
        version,
        header: None,
        roots: Vec::new(),
        stmts: Vec::new(),
        exprs: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// 1. Every Stmt, Expr, Selection, and ParamType variant round-trip
// ---------------------------------------------------------------------------

#[test]
fn all_ast_stmt_expr_selection_and_param_type_variants_roundtrip() {
    let src = r#"OPENQASM 3.1;
include "stdgates.inc";
defcalgrammar "openpulse";
pragma custom backend option
cal {
    extern frame_fn();
}
input float[64] theta;
output bit[2] out;
const int[32] N = 4;
qubit[4] q;
bit[4] c = "0101";
int[32] k = 1;
float[64] f = 1.5;
complex[float[64]] z = 1.0 + 2.0im;
duration d = 100ns;
stretch s;
array[int[32], 2, 2] grid = {{1, 2}, {3, 4}};
let alias_q = q[0:1] ++ q[2:3];
gate my_gate(a) t {
    rx(a) t;
}
def helper(readonly array[int[32], 2, 2] a, mutable array[int[32], #dim = 1] b, qubit t) -> int[32] {
    b[0] = a[0, 1];
    return a[0, 0] + b[0];
}
extern ext_fn(readonly array[float[64], #dim = 1], int[32]) -> float[64];
defcal x $0 {
    play(d0, drag);
}
@tag payload
reset q;
barrier q[0:2:3], q[{1, 2}];
delay[d] q[0];
box[200ns] {
    duration dt_val = durationof({
        x q[0];
    });
    h q[0];
}
ctrl @ inv @ pow(0.5) @ my_gate(theta) q[0], q[1];
measure q[0] -> c[0];
c[1] = measure q[1];
k += int[32](true);
if (k > 0) {
    x q[0];
} else {
    y q[0];
}
while (k < 2) {
    k += 1;
    continue;
}
for int[32] i in [0:1:2] {
    if (i == 1) {
        break;
    }
}
for int[32] i in {0, 1} {
    k += i;
}
switch (k) {
    case 0, 1 {
        k = 2;
    }
    default {
        k = 3;
    }
}
{
    int[32] scoped = (k + 1) * (-2);
    bit b = !false;
    int[32] m = grid[0, 0:1][0];
    float[64] r = ext_fn(theta, scoped);
}
end;
"#;
    let p1 = parse(src);
    assert!(!p1.failed, "parse failed: {:?}", p1.diagnostics);
    let e1 = emit(&p1.program).expect("first emit failed");
    let p2 = parse(&e1);
    assert!(!p2.failed, "re-parse failed: {:?}\n{e1}", p2.diagnostics);
    let e2 = emit(&p2.program).expect("second emit failed");
    assert_eq!(e1, e2, "emit -> parse -> emit must be textually idempotent");
}

// ---------------------------------------------------------------------------
// 2. Full operator precedence and associativity matrix
// ---------------------------------------------------------------------------

#[test]
fn operator_precedence_and_associativity_matrix_preserves_ast_semantics() {
    // Strip spans/tokens for structural AST comparison of the emitted expression.
    fn shape(p: &Program, id: ExprId) -> String {
        match &p.exprs[id.0].kind {
            Expr::Ident(s) => s.clone(),
            Expr::Integer(s) | Expr::Float(s) | Expr::BitString(s) => s.clone(),
            Expr::Bool(b) => b.to_string(),
            Expr::Paren(inner) => shape(p, *inner),
            Expr::Unary { op, value } => format!("({op} {})", shape(p, *value)),
            Expr::Binary { op, left, right } => {
                format!("({op} {} {})", shape(p, *left), shape(p, *right))
            }
            other => format!("{other:?}"),
        }
    }

    let exprs = [
        // Right-associative power vs left-associative arithmetic
        "2 ** 3 ** 2",
        "(2 ** 3) ** 2",
        "-2 ** 2",
        "(-2) ** 2",
        "1 - 2 - 3",
        "1 - (2 - 3)",
        "8 / 4 / 2",
        "8 / (4 / 2)",
        "1 + 2 * 3",
        "(1 + 2) * 3",
        "1 + 2 % 3 - 4",
        // Shifts, comparisons, bitwise, logical
        "1 << 2 + 1",
        "(1 << 2) + 1",
        "a & b | c ^ d",
        "(a | b) & (c ^ d)",
        "a == b && c != d || e < f && g >= h",
        "!(a && b) || (~c == -d)",
    ];

    for expr_src in exprs {
        let src = format!("OPENQASM 3.0;\nint x = {expr_src};\n");
        let p1 = parse(&src);
        assert!(!p1.failed, "{expr_src}: parse failed: {:?}", p1.diagnostics);
        let e1 = emit(&p1.program).expect("emit 1");
        let p2 = parse(&e1);
        assert!(
            !p2.failed,
            "{expr_src}: re-parse failed: {:?}\n{e1}",
            p2.diagnostics
        );
        let e2 = emit(&p2.program).expect("emit 2");
        assert_eq!(e1, e2, "{expr_src}: emit not idempotent");

        let init1 = match &p1.program.stmts[p1.program.roots[0].0].kind {
            Stmt::Declare { init: Some(id), .. } => *id,
            other => panic!("unexpected stmt {other:?}"),
        };
        let init2 = match &p2.program.stmts[p2.program.roots[0].0].kind {
            Stmt::Declare { init: Some(id), .. } => *id,
            other => panic!("unexpected stmt {other:?}"),
        };
        assert_eq!(
            shape(&p1.program, init1),
            shape(&p2.program, init2),
            "{expr_src}: precedence/associativity altered by emit -> parse:\n{e1}"
        );
    }
}

// ---------------------------------------------------------------------------
// 3. Invalid AST rejection (dangling IDs, cycles, bad tokens, braceless blocks)
// ---------------------------------------------------------------------------

#[test]
fn emitter_rejects_invalid_and_cyclic_ast_nodes() {
    // 1) Unsupported version
    let p = empty_program(Version::new(2, 0));
    let err = emit(&p).unwrap_err();
    assert!(!err.is_budget_error());

    // 2) Dangling StmtId in roots
    let mut p = empty_program(Version::new(3, 0));
    p.roots.push(StmtId(99));
    let err = emit(&p).unwrap_err();
    assert!(!err.is_budget_error());

    // 3) Dangling ExprId in Stmt::Reset
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Reset(ExprId(42))));
    p.roots.push(StmtId(0));
    let err = emit(&p).unwrap_err();
    assert!(!err.is_budget_error());

    // 4) Expression cycle: ExprId(0) -> Unary("-", ExprId(0))
    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Unary {
        op: "-".into(),
        value: ExprId(0),
    }));
    p.stmts.push(node(Stmt::Return(Some(ExprId(0)))));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    // 5) Invalid identifier in declaration
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Declare {
        ty: ProgramBuilder::simple_type("qubit", None),
        name: name("123invalid"),
        constant: false,
        init: None,
    }));
    p.roots.push(StmtId(0));
    let err = emit(&p).unwrap_err();
    assert!(!err.is_budget_error());

    // 6) Invalid numeric literal
    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Integer("not_a_num".into())));
    p.stmts.push(node(Stmt::Declare {
        ty: ProgramBuilder::simple_type("int", None),
        name: name("x"),
        constant: false,
        init: Some(ExprId(0)),
    }));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    // 7) Invalid binary operator
    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Integer("1".into())));
    p.exprs.push(node(Expr::Binary {
        op: "???".into(),
        left: ExprId(0),
        right: ExprId(0),
    }));
    p.stmts.push(node(Stmt::Declare {
        ty: ProgramBuilder::simple_type("int", None),
        name: name("x"),
        constant: false,
        init: Some(ExprId(1)),
    }));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    // 8) Invalid gate modifier
    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Ident("q".into())));
    p.stmts.push(node(Stmt::Call {
        name: name("x"),
        modifiers: vec![Modifier {
            name: name("bogus_mod"),
            arg: None,
        }],
        duration: None,
        args: vec![],
        operands: vec![ExprId(0)],
    }));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    // 9) Non-single-statement braceless block
    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Bool(true)));
    p.stmts.push(node(Stmt::Break));
    p.stmts.push(node(Stmt::Continue));
    p.stmts.push(node(Stmt::If {
        condition: ExprId(0),
        then_block: Block {
            span: Span::DUMMY,
            braced: false,
            stmts: vec![StmtId(0), StmtId(1)],
        },
        else_block: None,
    }));
    p.roots.push(StmtId(2));
    assert!(emit(&p).is_err());

    // 10) Stmt::Error and Expr::Error are rejected
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Error));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    let mut p = empty_program(Version::new(3, 0));
    p.exprs.push(node(Expr::Error));
    p.stmts.push(node(Stmt::Reset(ExprId(0))));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());

    // 11) Invalid type shape (array without element/dims)
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Declare {
        ty: Type {
            name: name("array"),
            width: None,
            element: None,
            dimensions: vec![],
        },
        name: name("a"),
        constant: false,
        init: None,
    }));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err());
}

// ---------------------------------------------------------------------------
// 4. Injection prevention
// ---------------------------------------------------------------------------

#[test]
fn emitter_blocks_syntax_injection_in_strings_directives_and_calibrations() {
    // Include path containing both quote kinds, control chars, or empty -> rejected
    for bad_path in ["foo\"'bar", "foo\nbar", ""] {
        let mut p = empty_program(Version::new(3, 0));
        p.stmts.push(node(Stmt::Include(bad_path.into())));
        p.roots.push(StmtId(0));
        assert!(
            emit(&p).is_err(),
            "include path {bad_path:?} must be rejected"
        );
    }
    // Include path containing only `"` is safely single-quoted without statement injection
    let tricky = "foo\"; qubit injected; \"";
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Include(tricky.into())));
    p.roots.push(StmtId(0));
    let emitted = emit(&p).expect("single-quoted include path");
    let reparsed = parse(&emitted);
    assert!(!reparsed.failed);
    assert_eq!(
        reparsed.program.roots.len(),
        1,
        "must not inject extra statements: {emitted}"
    );
    assert_eq!(
        reparsed.program.stmts[reparsed.program.roots[0].0].kind,
        Stmt::Include(tricky.into())
    );

    // Pragma containing newline
    let mut p = empty_program(Version::new(3, 0));
    p.stmts
        .push(node(Stmt::Pragma("hint\nqubit injected;".into())));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err(), "pragma with newline must be rejected");

    // Annotation containing newline in content
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::End));
    p.stmts.push(node(Stmt::Annotated {
        annotations: vec![Annotation {
            name: name("tag"),
            content: Some("ok\nqubit injected;".into()),
            span: Span::DUMMY,
        }],
        stmt: StmtId(0),
    }));
    p.roots.push(StmtId(1));
    assert!(
        emit(&p).is_err(),
        "annotation with newline must be rejected"
    );

    // DefcalGrammar containing both quotes, newline, or empty -> rejected
    for bad_gram in ["openpulse\"'bad", "open\npulse", ""] {
        let mut p = empty_program(Version::new(3, 0));
        p.stmts.push(node(Stmt::DefcalGrammar(bad_gram.into())));
        p.roots.push(StmtId(0));
        assert!(
            emit(&p).is_err(),
            "defcalgrammar {bad_gram:?} must be rejected"
        );
    }
    // DefcalGrammar containing only `"` is safely single-quoted without statement injection
    let tricky_gram = "openpulse\"; qubit x; \"";
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::DefcalGrammar(tricky_gram.into())));
    p.roots.push(StmtId(0));
    let emitted = emit(&p).expect("single-quoted defcalgrammar");
    let reparsed = parse(&emitted);
    assert!(!reparsed.failed);
    assert_eq!(reparsed.program.roots.len(), 1);
    assert_eq!(
        reparsed.program.stmts[reparsed.program.roots[0].0].kind,
        Stmt::DefcalGrammar(tricky_gram.into())
    );

    // Unbalanced calibration body attempting brace escape
    let mut p = empty_program(Version::new(3, 0));
    p.stmts.push(node(Stmt::Cal("} qubit injected; {".into())));
    p.roots.push(StmtId(0));
    assert!(emit(&p).is_err(), "unbalanced cal body must be rejected");
}

// ---------------------------------------------------------------------------
// 5. Exact max_bytes boundaries, is_budget_error, preserve_stdlib_include=false
// ---------------------------------------------------------------------------

#[test]
fn emit_max_bytes_exact_boundaries_and_stdlib_preserve_flag() {
    let src = "OPENQASM 3.0;\npragma 量子αβγ\nqubit q;\nif (true) {\n    reset q;\n}\n";
    let parsed = parse(src);
    assert!(!parsed.failed, "{:?}", parsed.diagnostics);
    let full = emit(&parsed.program).expect("baseline emit");
    let exact = full.len();

    // Exact byte count succeeds
    let ok = emit_program_with_options(
        &parsed.program,
        &EmitOptions {
            max_bytes: exact,
            ..Default::default()
        },
    )
    .expect("exact max_bytes must succeed");
    assert_eq!(ok, full);

    // exact - 1 fails with is_budget_error() == true
    let err = emit_program_with_options(
        &parsed.program,
        &EmitOptions {
            max_bytes: exact - 1,
            ..Default::default()
        },
    )
    .expect_err("exact - 1 must fail");
    assert!(err.is_budget_error(), "expected budget error, got: {err:?}");

    // Header truncation (max_bytes = 5) fails with is_budget_error() == true
    let err_hdr = emit_program_with_options(
        &parsed.program,
        &EmitOptions {
            max_bytes: 5,
            ..Default::default()
        },
    )
    .expect_err("header truncation must fail");
    assert!(err_hdr.is_budget_error());

    // Non-budget error must NOT report is_budget_error() == true
    let bad = empty_program(Version::new(2, 0));
    let non_budget = emit_program_with_options(&bad, &EmitOptions::default()).unwrap_err();
    assert!(!non_budget.is_budget_error());

    // emit_resolved with inline_includes = true and preserve_stdlib_include = false rejects stdlib
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("helper.inc", "gate myh a { h a; }");
    let resolved_src = r#"OPENQASM 3.0;
include "stdgates.inc";
include "helper.inc";
qubit q;
myh q;
"#;
    let out = analyze_with_options(
        "main.qasm",
        resolved_src,
        &resolver,
        &AnalyzeOptions::default(),
    );
    let ver = out.verified().expect("valid resolved program");

    let inlined = emit_resolved(
        ver,
        &EmitOptions {
            inline_includes: true,
            preserve_stdlib_include: true,
            max_bytes: 65_536,
        },
    )
    .expect("preserve_stdlib_include = true succeeds");
    assert!(inlined.contains("include \"stdgates.inc\";"));
    assert!(inlined.contains("gate myh"));

    let rejected = emit_resolved(
        ver,
        &EmitOptions {
            inline_includes: true,
            preserve_stdlib_include: false,
            max_bytes: 65_536,
        },
    )
    .expect_err("preserve_stdlib_include = false must reject stdlib expansion");
    assert!(!rejected.is_budget_error());
}

// ---------------------------------------------------------------------------
// 6. ProgramBuilder public API happy path, foreign IDs, extremes, closure errors
// ---------------------------------------------------------------------------

#[test]
fn builder_public_methods_extremes_foreign_ids_and_closure_failure() {
    let mut b = ProgramBuilder::with_version(Version::new(3, 1));
    b.include("stdgates.inc").unwrap();
    b.defcalgrammar("openpulse").unwrap();
    b.pragma("custom_hint").unwrap();
    b.cal("raw_cal();").unwrap();

    b.qubit("q0").unwrap();
    b.qubit_reg("q", 2).unwrap();
    let bs = b.bit_string("\"01\"").unwrap();
    b.bit_reg("c", 2, Some(bs)).unwrap();
    let min_i = b.int(i128::MIN).unwrap();
    let neg_f = b.float(-3.25).unwrap();
    let btrue = b.bool_lit(true).unwrap();
    let _ = (min_i, neg_f, btrue);

    let q0_ref = b.ident("q0").unwrap();
    let q_ref = b.ident("q").unwrap();
    b.alias("all_q", vec![q0_ref, q_ref]).unwrap();

    let hw = b.hardware(7).unwrap();
    b.reset(hw).unwrap();
    let q_b = b.ident("q").unwrap();
    b.barrier(vec![q_b]).unwrap();

    let q_m = b.ident("q0").unwrap();
    let c_m = b.ident("c").unwrap();
    let idx0 = b.int(0).unwrap();
    let c0 = b.index_single(c_m, idx0).unwrap();
    b.measure(q_m, Some(c0)).unwrap();

    let dur = b.duration("50ns").unwrap();
    let q_d = b.ident("q0").unwrap();
    b.delay(dur, vec![q_d]).unwrap();

    let dur_box = b.duration("100ns").unwrap();
    b.box_stmt(Some(dur_box), |b| {
        let q = b.ident("q0")?;
        b.gate_call("x", vec![], vec![], vec![q])?;
        Ok(())
    })
    .unwrap();

    let dof = b
        .durationof(|b| {
            let q = b.ident("q0")?;
            b.gate_call("h", vec![], vec![], vec![q])?;
            Ok(())
        })
        .unwrap();
    b.declare(
        ProgramBuilder::simple_type("duration", None),
        "measured_d",
        false,
        Some(dof),
    )
    .unwrap();

    // gate_def + def_stmt + extern_stmt
    b.gate_def("g1", vec!["a".into()], vec!["t".into()], |b| {
        let a = b.ident("a")?;
        let neg_a = b.unary("-", a)?;
        let two = b.float(2.0)?;
        let expr = b.binary("/", neg_a, two)?;
        let t = b.ident("t")?;
        b.gate_call("rx", vec![], vec![expr], vec![t])?;
        Ok(())
    })
    .unwrap();

    let dim1 = b.int(1).unwrap();
    let arr_param = Param {
        ty: ParamType::ArrayRef {
            kind: ArrayRefKind::Readonly,
            element: ProgramBuilder::simple_type("int", None),
            dimensions: ArrayRefDims::Dim(dim1),
        },
        name: ProgramBuilder::name("arr"),
        span: Span::DUMMY,
    };
    b.def_stmt(
        "f",
        vec![arr_param],
        Some(ProgramBuilder::simple_type("int", None)),
        |b| {
            let a = b.ident("arr")?;
            let z = b.int(0)?;
            let elem = b.index(a, Selection::Single(z))?;
            b.return_stmt(Some(elem))?;
            Ok(())
        },
    )
    .unwrap();

    b.extern_stmt(
        "ext",
        vec![ParamType::Scalar(ProgramBuilder::simple_type("int", None))],
        Some(ProgramBuilder::simple_type("int", None)),
    )
    .unwrap();

    let arg = b.int(5).unwrap();
    let call_e = b.call_expr("ext", vec![arg]).unwrap();
    b.declare(
        ProgramBuilder::simple_type("int", None),
        "ext_res",
        false,
        Some(call_e),
    )
    .unwrap();

    // Closure failure must NOT leave dangling partial state in the builder
    let fail_res = b.if_stmt(
        btrue,
        |b| {
            let _ = b.ident("ok_temp")?;
            b.reset(ExprId(9999))?; // foreign ID error inside closure
            Ok(())
        },
        None::<fn(&mut ProgramBuilder) -> Result<(), _>>,
    );
    assert!(fail_res.is_err());

    // Builder should still build cleanly after the failed closure!
    let program = b
        .build()
        .expect("builder should remain valid after failed closure");
    let emitted = emit(&program).expect("emitted built program");
    let reparsed = parse(&emitted);
    assert!(
        !reparsed.failed,
        "reparse failed: {:?}\n{emitted}",
        reparsed.diagnostics
    );

    // Foreign IDs & invalid floats rejected
    let mut b2 = ProgramBuilder::new();
    assert!(b2.float(f64::NAN).is_err());
    assert!(b2.float(f64::INFINITY).is_err());
    assert!(b2.float(f64::NEG_INFINITY).is_err());
    assert!(b2.unary("-", ExprId(99)).is_err());
    assert!(b2.binary("+", ExprId(99), ExprId(100)).is_err());
    assert!(
        b2.cast(ProgramBuilder::simple_type("int", None), ExprId(99))
            .is_err()
    );
    assert!(b2.measure_expr(ExprId(99)).is_err());
    assert!(b2.index_single(ExprId(99), ExprId(100)).is_err());
    assert!(b2.barrier(vec![ExprId(99)]).is_err());
    assert!(b2.assign(ExprId(99), "=", ExprId(100)).is_err());
    assert!(b2.return_stmt(Some(ExprId(99))).is_err());
    assert!(b2.delay(ExprId(99), vec![]).is_err());

    // max_depth enforcement in builder
    let mut shallow = ProgramBuilder::with_options(ParseOptions {
        max_depth: 1,
        ..Default::default()
    });
    let cond = shallow.bool_lit(true).unwrap();
    let depth_err = shallow.if_stmt(
        cond,
        |b| {
            let c2 = b.bool_lit(true)?;
            b.if_stmt(
                c2,
                |_b| Ok(()),
                None::<fn(&mut ProgramBuilder) -> Result<(), _>>,
            )?;
            Ok(())
        },
        None::<fn(&mut ProgramBuilder) -> Result<(), _>>,
    );
    assert!(
        depth_err.is_err(),
        "nested block exceeding max_depth must fail"
    );
}

// ---------------------------------------------------------------------------
// 7. Deep nesting emit & small-stack drop safety
// ---------------------------------------------------------------------------

#[test]
fn deep_nesting_emit_and_drop_on_small_stack() {
    let handle = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            // 1) Deeply nested expression within default depth limit (20 * 2 = 40 levels <= 48)
            let depth = 20;
            let mut src = String::from("OPENQASM 3.0;\nint x = ");
            for _ in 0..depth {
                src.push('(');
            }
            src.push('1');
            for _ in 0..depth {
                src.push_str(" + 0)");
            }
            src.push_str(";\n");

            let parsed = parse(&src);
            assert!(!parsed.failed, "{:?}", parsed.diagnostics);
            let emitted = emit(&parsed.program).expect("deep emit should succeed");
            let reparsed = parse(&emitted);
            assert!(!reparsed.failed);

            // 2) Artificially deep arena (2000 chained unary nodes) dropped iteratively without stack overflow
            let mut deep = empty_program(Version::new(3, 0));
            deep.exprs.push(node(Expr::Integer("1".into())));
            for i in 0..2000 {
                deep.exprs.push(node(Expr::Unary {
                    op: "-".into(),
                    value: ExprId(i),
                }));
            }
            deep.stmts.push(node(Stmt::Return(Some(ExprId(2000)))));
            deep.roots.push(StmtId(0));
            // Emit must safely fail with a depth/budget error rather than overflow stack.
            let err = emit(&deep).expect_err("2000-deep expr must be rejected safely");
            assert!(
                err.is_budget_error()
                    || err.message.contains("depth")
                    || err.message.contains("limit"),
                "unexpected error: {err:?}"
            );
            drop(deep);
        })
        .expect("spawn small-stack thread");
    handle
        .join()
        .expect("small-stack thread must not overflow or panic");
}
