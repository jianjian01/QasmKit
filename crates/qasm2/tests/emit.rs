use std::thread;

use qasmkit_common::{
    DiagnosticPolicy, MemoryIncludeResolver, NoopIncludeResolver, SourceId, SourceMap, Span,
    Version,
};
use qasmkit_qasm2::ast::{
    BinaryOp, CxGateOp, GateCallOp, GateDecl, GateOp, Ident, IfCondition, IntLiteral, MathFunc,
    OpaqueDecl, Program, Stmt, UGateOp, UnaryOp, VersionHeader,
};
use qasmkit_qasm2::resolved::{
    BarrierTargets, ClbitRef, Condition, ConstAngle, GateBarrierTargets, GateExpr, GateId,
    GateKind, GateQubitId, QubitRef, ResolvedConstExpr, ResolvedGateOp, ResolvedOp,
    ResolvedProgram,
};
use qasmkit_qasm2::{
    AnalyzeOptions, Argument, CustomBuiltinEmit, CustomGateSig, EmitError, EmitOptions,
    ExpandOptions, Expr, LineEnding, ParseOptions, ProgramBuilder, QOp, SemanticOptions, analyze,
    analyze_program, analyze_with_options, diagnostic as diag, emit, emit_program, emit_resolved,
    expand, parse, parse_in_source, parse_with_options,
};

fn assert_strict_ok(src: &str) -> Program {
    let parsed = parse_with_options(src, &ParseOptions::strict());
    assert!(
        parsed.diagnostics.is_empty(),
        "expected strict parse success, got {:?}\nsource:\n{src}",
        parsed.diagnostics
    );
    parsed.program
}

fn strip_ast_program(program: &Program) -> Program {
    Program {
        version: program.version.as_ref().map(|v| VersionHeader {
            raw: v.raw.clone(),
            version: v.version,
            span: Span::DUMMY,
        }),
        statements: program
            .statements
            .iter()
            .filter(|s| !matches!(s, Stmt::Empty(_)))
            .map(strip_stmt)
            .collect(),
        span: Span::DUMMY,
    }
}

fn strip_ident(ident: &Ident) -> Ident {
    Ident {
        name: ident.name.clone(),
        span: Span::DUMMY,
    }
}

fn strip_int(lit: &IntLiteral) -> IntLiteral {
    IntLiteral {
        raw: lit.raw.clone(),
        span: Span::DUMMY,
    }
}

fn strip_arg(arg: &Argument) -> Argument {
    match arg {
        Argument::Register { name, .. } => Argument::Register {
            name: strip_ident(name),
            span: Span::DUMMY,
        },
        Argument::Indexed { name, index, .. } => Argument::Indexed {
            name: strip_ident(name),
            index: strip_int(index),
            span: Span::DUMMY,
        },
    }
}

fn strip_expr(expr: &Expr) -> Expr {
    match expr {
        Expr::Group { expr: inner, .. }
        | Expr::Unary {
            op: UnaryOp::Pos,
            operand: inner,
            ..
        } => strip_expr(inner),
        Expr::Real(lit) => Expr::real_raw(lit.raw.clone()),
        Expr::Int(lit) => Expr::int_raw(lit.raw.clone()),
        Expr::Pi(_) => Expr::pi_lit(),
        Expr::Ident(ident) => Expr::ident(ident.name.clone()),
        Expr::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => Expr::neg(strip_expr(operand)),
        Expr::Binary { op, lhs, rhs, .. } => Expr::Binary {
            op: *op,
            lhs: Box::new(strip_expr(lhs)),
            rhs: Box::new(strip_expr(rhs)),
            span: Span::DUMMY,
        },
        Expr::MathCall { func, arg, .. } => Expr::MathCall {
            func: *func,
            arg: Box::new(strip_expr(arg)),
            span: Span::DUMMY,
        },
        Expr::Error(_) => Expr::Error(Span::DUMMY),
    }
}

fn strip_u(op: &UGateOp) -> UGateOp {
    UGateOp {
        params: op.params.iter().map(strip_expr).collect(),
        target: strip_arg(&op.target),
        span: Span::DUMMY,
    }
}

fn strip_cx(op: &CxGateOp) -> CxGateOp {
    CxGateOp {
        control: strip_arg(&op.control),
        target: strip_arg(&op.target),
        span: Span::DUMMY,
    }
}

fn strip_call(op: &GateCallOp) -> GateCallOp {
    GateCallOp {
        name: strip_ident(&op.name),
        params: op.params.iter().map(strip_expr).collect(),
        has_param_parens: !op.params.is_empty(),
        qubits: op.qubits.iter().map(strip_arg).collect(),
        span: Span::DUMMY,
    }
}

fn strip_qop(op: &QOp) -> QOp {
    match op {
        QOp::UGate(u) => QOp::UGate(strip_u(u)),
        QOp::CxGate(cx) => QOp::CxGate(strip_cx(cx)),
        QOp::GateCall(call) => QOp::GateCall(strip_call(call)),
        QOp::Measure { qubit, clbit, .. } => QOp::Measure {
            qubit: strip_arg(qubit),
            clbit: strip_arg(clbit),
            span: Span::DUMMY,
        },
        QOp::Reset { target, .. } => QOp::Reset {
            target: strip_arg(target),
            span: Span::DUMMY,
        },
        QOp::Error(_) => QOp::Error(Span::DUMMY),
    }
}

fn strip_gate_op(op: &GateOp) -> GateOp {
    match op {
        GateOp::UGate(u) => GateOp::UGate(strip_u(u)),
        GateOp::CxGate(cx) => GateOp::CxGate(strip_cx(cx)),
        GateOp::GateCall(call) => GateOp::GateCall(strip_call(call)),
        GateOp::Barrier { qubits, .. } => GateOp::Barrier {
            qubits: qubits.iter().map(strip_ident).collect(),
            span: Span::DUMMY,
        },
        GateOp::Error(_) => GateOp::Error(Span::DUMMY),
    }
}

fn strip_stmt(stmt: &Stmt) -> Stmt {
    match stmt {
        Stmt::Include { path, .. } => Stmt::Include {
            path: path.clone(),
            path_span: Span::DUMMY,
            span: Span::DUMMY,
        },
        Stmt::QReg { name, size, .. } => Stmt::QReg {
            name: strip_ident(name),
            size: strip_int(size),
            span: Span::DUMMY,
        },
        Stmt::CReg { name, size, .. } => Stmt::CReg {
            name: strip_ident(name),
            size: strip_int(size),
            span: Span::DUMMY,
        },
        Stmt::Gate(decl) => Stmt::Gate(GateDecl {
            name: strip_ident(&decl.name),
            params: decl.params.iter().map(strip_ident).collect(),
            has_param_parens: !decl.params.is_empty(),
            qubits: decl.qubits.iter().map(strip_ident).collect(),
            body: decl.body.iter().map(strip_gate_op).collect(),
            span: Span::DUMMY,
        }),
        Stmt::Opaque(decl) => Stmt::Opaque(OpaqueDecl {
            name: strip_ident(&decl.name),
            params: decl.params.iter().map(strip_ident).collect(),
            has_param_parens: !decl.params.is_empty(),
            qubits: decl.qubits.iter().map(strip_ident).collect(),
            span: Span::DUMMY,
        }),
        Stmt::QOp(op) => Stmt::QOp(strip_qop(op)),
        Stmt::If { condition, op, .. } => Stmt::If {
            condition: IfCondition {
                register: strip_ident(&condition.register),
                value: strip_int(&condition.value),
                span: Span::DUMMY,
            },
            op: Box::new(strip_qop(op)),
            span: Span::DUMMY,
        },
        Stmt::Barrier { qubits, .. } => Stmt::Barrier {
            qubits: qubits.iter().map(strip_arg).collect(),
            span: Span::DUMMY,
        },
        Stmt::Empty(_) => Stmt::Empty(Span::DUMMY),
        Stmt::Error(_) => Stmt::Error(Span::DUMMY),
    }
}

#[derive(Debug, PartialEq)]
struct ResolvedSnapshot {
    version: Option<Version>,
    qregs: Vec<(String, usize)>,
    cregs: Vec<(String, usize)>,
    gates: Vec<GateSnapshot>,
    ops: Vec<OpSnapshot>,
}

#[derive(Debug, PartialEq)]
struct GateSnapshot {
    name: String,
    num_params: usize,
    num_qubits: usize,
    kind: GateKindSnapshot,
}

#[derive(Debug, PartialEq)]
enum GateKindSnapshot {
    User {
        params: Vec<String>,
        qubits: Vec<String>,
        body: Vec<GateOpSnapshot>,
    },
    OpaqueOrBuiltin,
}

#[derive(Debug, PartialEq)]
enum GateOpSnapshot {
    U(GateExpr, GateExpr, GateExpr, GateQubitId),
    Cx(GateQubitId, GateQubitId),
    Call(String, Vec<GateExpr>, Vec<GateQubitId>),
    Barrier(Vec<GateQubitId>),
}

#[derive(Debug, PartialEq)]
enum OpSnapshot {
    U(
        ResolvedConstExpr,
        ResolvedConstExpr,
        ResolvedConstExpr,
        QubitRef,
    ),
    Cx(QubitRef, QubitRef),
    Call(String, Vec<ResolvedConstExpr>, Vec<QubitRef>),
    Measure(QubitRef, ClbitRef),
    Reset(QubitRef),
    Barrier(Vec<QubitRef>),
    If(Condition, Box<OpSnapshot>),
}

fn gate_name(resolved: &ResolvedProgram, id: GateId) -> String {
    resolved
        .gate(id)
        .expect("valid gate handle")
        .name()
        .to_owned()
}

fn snapshot_gate_op(resolved: &ResolvedProgram, op: &ResolvedGateOp) -> GateOpSnapshot {
    match op {
        ResolvedGateOp::UGate {
            theta,
            phi,
            lambda,
            target,
            ..
        } => GateOpSnapshot::U(theta.clone(), phi.clone(), lambda.clone(), *target),
        ResolvedGateOp::CxGate {
            control, target, ..
        } => GateOpSnapshot::Cx(*control, *target),
        ResolvedGateOp::GateCall {
            gate,
            params,
            qubits,
            ..
        } => GateOpSnapshot::Call(gate_name(resolved, *gate), params.clone(), qubits.clone()),
        ResolvedGateOp::Barrier { targets, .. } => {
            let expanded = match targets {
                GateBarrierTargets::Explicit(qs) => qs.clone(),
                GateBarrierTargets::AllParams(_) => targets.iter().collect(),
            };
            GateOpSnapshot::Barrier(expanded)
        }
    }
}

fn angle_expr(angle: &ConstAngle) -> ResolvedConstExpr {
    angle.expr.clone()
}

fn snapshot_op(resolved: &ResolvedProgram, op: &ResolvedOp) -> OpSnapshot {
    match op {
        ResolvedOp::UGate {
            theta,
            phi,
            lambda,
            target,
            ..
        } => OpSnapshot::U(
            angle_expr(theta),
            angle_expr(phi),
            angle_expr(lambda),
            *target,
        ),
        ResolvedOp::CxGate {
            control, target, ..
        } => OpSnapshot::Cx(*control, *target),
        ResolvedOp::GateCall {
            gate,
            params,
            qubits,
            ..
        } => OpSnapshot::Call(
            gate_name(resolved, *gate),
            params.iter().map(angle_expr).collect(),
            qubits.clone(),
        ),
        ResolvedOp::Measure { qubit, clbit, .. } => OpSnapshot::Measure(*qubit, *clbit),
        ResolvedOp::Reset { target, .. } => OpSnapshot::Reset(*target),
        ResolvedOp::Barrier { targets, .. } => {
            let expanded = match targets {
                BarrierTargets::Explicit(qs) => qs.clone(),
                BarrierTargets::DeclaredPrefix(_) => targets.iter().collect(),
            };
            OpSnapshot::Barrier(expanded)
        }
        ResolvedOp::If { condition, op, .. } => {
            OpSnapshot::If(condition.clone(), Box::new(snapshot_op(resolved, op)))
        }
    }
}

fn snapshot_resolved(resolved: &ResolvedProgram) -> ResolvedSnapshot {
    ResolvedSnapshot {
        version: resolved.version(),
        qregs: resolved
            .qregs()
            .iter()
            .map(|r| (r.name().to_owned(), r.size()))
            .collect(),
        cregs: resolved
            .cregs()
            .iter()
            .map(|r| (r.name().to_owned(), r.size()))
            .collect(),
        gates: resolved
            .gates()
            .iter()
            .map(|g| GateSnapshot {
                name: g.name().to_owned(),
                num_params: g.num_params(),
                num_qubits: g.num_qubits(),
                kind: match g.kind() {
                    GateKind::User {
                        params,
                        qubits,
                        body,
                    } => GateKindSnapshot::User {
                        params: params.iter().map(|p| p.name.clone()).collect(),
                        qubits: qubits.iter().map(|q| q.name.clone()).collect(),
                        body: body
                            .iter()
                            .map(|op| snapshot_gate_op(resolved, op))
                            .collect(),
                    },
                    GateKind::Opaque { .. } | GateKind::CustomBuiltin => {
                        GateKindSnapshot::OpaqueOrBuiltin
                    }
                },
            })
            .collect(),
        ops: resolved
            .operations()
            .iter()
            .map(|op| snapshot_op(resolved, op))
            .collect(),
    }
}

#[test]
fn builder_constructs_full_program_and_verifies() {
    let mut builder = ProgramBuilder::default();
    let angle = Expr::add(
        Expr::sin(Expr::div(Expr::pi_lit(), Expr::int(4))),
        Expr::sub(
            Expr::mul(
                Expr::cos(Expr::real(0.5).expect("finite")),
                Expr::tan(Expr::real_raw("0.25")),
            ),
            Expr::div(
                Expr::exp(Expr::real(-0.25).expect("finite")),
                Expr::add(
                    Expr::ln(Expr::int(2)),
                    Expr::sqrt(Expr::pow(Expr::int_raw("3"), Expr::int(2))),
                ),
            ),
        ),
    );
    builder
        .qreg("q", 2)
        .creg("c", 2)
        .creg("wide", 81)
        .opaque("pulse", &["dur"], &["a"])
        .gate("noop", &[], &["a"], |_| {})
        .gate("bell", &["theta"], &["a", "b"], |body| {
            body.u(
                Expr::div(Expr::pi_lit(), Expr::int(2)),
                Expr::neg(Expr::ident("theta")),
                Expr::pi_lit(),
                "a",
            )
            .cx("a", "b")
            .call("pulse", vec![Expr::real(1e-5).expect("finite")], &["b"])
            .barrier(&["a", "b"]);
        })
        .u(
            angle,
            Expr::real(0.0).expect("finite"),
            Expr::pi_lit(),
            Argument::indexed("q", 0),
        )
        .cx(Argument::indexed("q", 0), Argument::indexed("q", 1))
        .call("noop", vec![], vec![Argument::indexed("q", 0)])
        .call(
            "bell",
            vec![Expr::div(Expr::pi_lit(), Expr::int(3))],
            vec![Argument::indexed("q", 0), Argument::indexed("q", 1)],
        )
        .barrier(vec![Argument::reg("q")])
        .measure(Argument::reg("q"), Argument::reg("c"))
        .if_eq("c", 1, QOp::reset(Argument::indexed("q", 0)))
        .if_eq(
            "c",
            2,
            QOp::u(
                Expr::pi_lit(),
                Expr::int(0),
                Expr::pi_lit(),
                Argument::indexed("q", 1),
            ),
        )
        .if_eq(
            "c",
            3,
            QOp::cx(Argument::indexed("q", 0), Argument::indexed("q", 1)),
        )
        .if_eq_raw(
            "wide",
            "1208925819614629174706176",
            QOp::call("noop", vec![], vec![Argument::indexed("q", 0)]),
        )
        .if_eq(
            "c",
            0,
            QOp::measure(Argument::indexed("q", 0), Argument::indexed("c", 0)),
        )
        .reset(Argument::reg("q"))
        .stmt(Stmt::Empty(Span::DUMMY));

    let program = builder.build();
    assert_eq!(program.span, Span::DUMMY);
    assert!(
        program
            .version
            .as_ref()
            .is_some_and(|v| v.raw == "2.0" && v.span == Span::DUMMY)
    );

    let analyzed = analyze_program(
        program.version.as_ref(),
        &program.statements,
        &SemanticOptions::strict(),
    );
    assert!(
        analyzed.diagnostics().is_empty(),
        "unexpected semantic diagnostics: {:?}",
        analyzed.diagnostics()
    );
    assert!(analyzed.verified().is_some());

    let emitted = emit(&program).expect("builder output must emit strictly");
    let reparsed = assert_strict_ok(&emitted);
    assert_eq!(strip_ast_program(&reparsed), strip_ast_program(&program));
}

#[test]
fn builder_include_emits_double_quoted() {
    let mut b = ProgramBuilder::new();
    b.include("qelib1.inc").qreg("q", 1);
    let emitted = emit(&b.build()).expect("emit succeeds");
    assert_eq!(
        emitted,
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\n"
    );
    assert_strict_ok(&emitted);
}

#[test]
fn lenient_inputs_normalize_to_strict_openqasm2() {
    let inputs = [
        ("qreg q[2];", "OPENQASM 2.0;\nqreg q[2];\n"),
        (
            "OPENQASM 2;\n;\nqreg q[2];\n;",
            "OPENQASM 2.0;\nqreg q[2];\n",
        ),
        (
            "OPENQASM 2.00;\ninclude 'dir/sub.inc';\n",
            "OPENQASM 2.0;\ninclude \"dir/sub.inc\";\n",
        ),
        (
            "gate g(a,) x, y, {\n  U(+1e-5, +(+2E3), 2E+3,) x;\n  barrier x, y,;\n}\ngate z() a {}\nz() q[0],;\n",
            "OPENQASM 2.0;\ngate g(a) x, y {\n  U(1.0e-5, 2.0E3, 2.0E+3) x;\n  barrier x, y;\n}\ngate z a {}\nz q[0];\n",
        ),
        (
            "U(.5, 1., 00.25) q[0];\nU(0.25, +(-2) ^ 2, -(+(-pi))) q[0];\n",
            "OPENQASM 2.0;\nU(.5, 1., 00.25) q[0];\nU(0.25, (-2) ^ 2, - -pi) q[0];\n",
        ),
    ];

    for (src, expected) in inputs {
        let parsed = parse(src);
        assert!(
            parsed.diagnostics.is_empty(),
            "relaxed parse failed for `{src}`: {:?}",
            parsed.diagnostics
        );
        let emitted = emit(&parsed.program).expect("strict normalization must succeed");
        assert_eq!(emitted, expected, "input:\n{src}");
        let reparsed = assert_strict_ok(&emitted);
        assert_eq!(emit(&reparsed).expect("idempotent re-emit"), expected);
    }
}

#[test]
fn emit_options_control_indent_line_ending_parens_and_trailing_newline() {
    let src = "OPENQASM 2.0;\nqreg q[1];\nopaque ext a;\ngate h a {\n  U(pi/2, 0, pi) a;\n}\ngate id a {}\nh q[0];\next q[0];\n";
    let parsed = assert_strict_ok(src);
    let opts = EmitOptions::new()
        .with_indent("\t")
        .with_line_ending(LineEnding::CrLf)
        .with_emit_empty_parens(true)
        .with_ensure_trailing_newline(false);
    let expected = concat!(
        "OPENQASM 2.0;\r\n",
        "qreg q[1];\r\n",
        "opaque ext() a;\r\n",
        "gate h() a {\r\n",
        "\tU(pi / 2, 0, pi) a;\r\n",
        "}\r\n",
        "gate id() a {}\r\n",
        "h() q[0];\r\n",
        "ext() q[0];",
    );
    assert_eq!(emit_program(&parsed, &opts).unwrap(), expected);
    assert_strict_ok(expected);

    let verified = analyze("main.qasm", src).into_verified().unwrap();
    assert_eq!(emit_resolved(&verified, &opts).unwrap(), expected);
}

#[test]
fn minimal_parenthesization_matches_contract() {
    let cases = [
        ("-2 ^ 2", "-2 ^ 2"),
        ("(-2) ^ 2", "(-2) ^ 2"),
        ("2 ^ 3 ^ 2", "2 ^ 3 ^ 2"),
        ("(2 ^ 3) ^ 2", "(2 ^ 3) ^ 2"),
        ("2 ^ -3", "2 ^ -3"),
        ("2 ^ (-3)", "2 ^ -3"),
        ("2 ^ -3 ^ 2", "2 ^ -3 ^ 2"),
        ("2 ^ -3 * 4", "2 ^ -3 * 4"),
        ("-a * b", "-a * b"),
        ("a * -b", "a * -b"),
        ("--x", "- -x"),
        ("-(-x)", "- -x"),
        ("---x", "- - -x"),
        ("(--2) ^ 3", "(- -2) ^ 3"),
        ("2 ^ --3", "2 ^ - -3"),
        ("-(-2 ^ 3)", "- -2 ^ 3"),
        ("-((-2) ^ 3)", "-(-2) ^ 3"),
        ("-(a + -b)", "-(a + -b)"),
        ("-(-a + b)", "-(-a + b)"),
        ("a - --b", "a - - -b"),
        ("2 ^ --3 ^ 2", "2 ^ - -3 ^ 2"),
        ("sin(--x)", "sin(- -x)"),
        ("-(a + b)", "-(a + b)"),
        ("-(a * b)", "-(a * b)"),
        ("-(a ^ b)", "-a ^ b"),
        ("a - b - c", "a - b - c"),
        ("a - (b - c)", "a - (b - c)"),
        ("a - (b + c)", "a - (b + c)"),
        ("a + (b + c)", "a + (b + c)"),
        ("(a + b) + c", "a + b + c"),
        ("a / b / c", "a / b / c"),
        ("a / (b * c)", "a / (b * c)"),
        ("(a + b) * c", "(a + b) * c"),
        ("a + b * c", "a + b * c"),
        ("2 ^ -(a + b)", "2 ^ -(a + b)"),
        ("((a))", "a"),
        ("+(+(a))", "a"),
    ];

    for (input, expected) in cases {
        let src = format!("U({input}, 0, 0) q[0];");
        let parsed = parse(&src);
        assert!(parsed.diagnostics.is_empty(), "failed parsing `{input}`");
        let emitted = emit(&parsed.program).expect("emit succeeds");
        assert_eq!(
            emitted,
            format!("OPENQASM 2.0;\nU({expected}, 0, 0) q[0];\n")
        );
        let reparsed = assert_strict_ok(&emitted);
        assert_eq!(
            strip_ast_program(&reparsed).statements,
            strip_ast_program(&parsed.program).statements
        );
    }
}

fn single_stmt_program(stmt: Stmt) -> Program {
    Program {
        version: None,
        statements: vec![stmt],
        span: Span::DUMMY,
    }
}

#[test]
fn emit_program_rejects_every_invalid_construct() {
    // EmptyProgram
    assert!(matches!(
        emit(&Program {
            version: None,
            statements: vec![],
            span: Span::DUMMY,
        }),
        Err(EmitError::EmptyProgram { .. })
    ));
    assert!(matches!(
        emit(&parse("OPENQASM 2.0;\n;\n;\n").program),
        Err(EmitError::EmptyProgram { .. })
    ));

    // ContainsErrorNode
    assert!(matches!(
        emit(&single_stmt_program(Stmt::Error(Span::DUMMY))),
        Err(EmitError::ContainsErrorNode { .. })
    ));
    assert!(matches!(
        emit(&single_stmt_program(Stmt::QOp(QOp::Error(Span::DUMMY)))),
        Err(EmitError::ContainsErrorNode { .. })
    ));
    assert!(matches!(
        emit(&single_stmt_program(Stmt::Gate(GateDecl {
            name: Ident {
                name: "g".into(),
                span: Span::DUMMY
            },
            params: vec![],
            has_param_parens: false,
            qubits: vec![Ident {
                name: "a".into(),
                span: Span::DUMMY
            }],
            body: vec![GateOp::Error(Span::DUMMY)],
            span: Span::DUMMY,
        }))),
        Err(EmitError::ContainsErrorNode { .. })
    ));
    assert!(matches!(
        emit(&single_stmt_program(Stmt::QOp(QOp::u(
            Expr::Error(Span::DUMMY),
            Expr::int(0),
            Expr::int(0),
            Argument::reg("q"),
        )))),
        Err(EmitError::ContainsErrorNode { .. })
    ));

    // EmptyBarrier (top-level and gate body)
    assert!(matches!(
        emit(&parse("barrier;").program),
        Err(EmitError::EmptyBarrier { .. })
    ));
    assert!(matches!(
        emit(&parse("gate g a { barrier; }").program),
        Err(EmitError::EmptyBarrier { .. })
    ));

    // EmptyArgumentList
    assert!(matches!(
        emit(&single_stmt_program(Stmt::QOp(QOp::UGate(UGateOp {
            params: vec![],
            target: Argument::reg("q"),
            span: Span::DUMMY,
        })))),
        Err(EmitError::EmptyArgumentList { .. })
    ));
    let mut b = ProgramBuilder::new();
    b.gate("g", &[], &[], |_| {});
    assert!(matches!(
        emit(&b.build()),
        Err(EmitError::EmptyArgumentList { .. })
    ));
    let mut b = ProgramBuilder::new();
    b.opaque("g", &[], &[]);
    assert!(matches!(
        emit(&b.build()),
        Err(EmitError::EmptyArgumentList { .. })
    ));
    let mut b = ProgramBuilder::new();
    b.call("g", vec![], vec![]);
    assert!(matches!(
        emit(&b.build()),
        Err(EmitError::EmptyArgumentList { .. })
    ));
    let mut b = ProgramBuilder::new();
    b.gate("outer", &[], &["a"], |body| {
        body.call("inner", vec![], &[]);
    });
    assert!(matches!(
        emit(&b.build()),
        Err(EmitError::EmptyArgumentList { .. })
    ));

    // InvalidIdentifier
    for bad in ["", "Q", "_q", "exp", "U", "CX", "gate", "a-b", "量"] {
        let mut b = ProgramBuilder::new();
        b.qreg(bad, 1);
        assert!(
            matches!(emit(&b.build()), Err(EmitError::InvalidIdentifier { .. })),
            "expected InvalidIdentifier for `{bad}`"
        );
    }

    // InvalidIntLiteral
    for bad in ["", "01", "-1", "+1", "1_000", "1.0"] {
        let mut b = ProgramBuilder::new();
        b.if_eq_raw("c", bad, QOp::reset(Argument::indexed("q", 0)));
        assert!(
            matches!(emit(&b.build()), Err(EmitError::InvalidIntLiteral { .. })),
            "expected InvalidIntLiteral for `{bad}`"
        );
    }

    // InvalidRealLiteral
    for bad in [
        "", ".", "42", "1e", "1e+", "+1.0", "-1.0", "1_0.0", "NaN", "inf",
    ] {
        let mut b = ProgramBuilder::new();
        b.u(
            Expr::real_raw(bad),
            Expr::int(0),
            Expr::int(0),
            Argument::reg("q"),
        );
        assert!(
            matches!(emit(&b.build()), Err(EmitError::InvalidRealLiteral { .. })),
            "expected InvalidRealLiteral for `{bad}`"
        );
    }

    // InvalidIncludePath
    assert!(matches!(
        emit(&parse("include 'a\"b.inc';").program),
        Err(EmitError::InvalidIncludePath { .. })
    ));
    for bad_path in ["a\"b.inc", "a\nb.inc", "a\rb.inc"] {
        let mut b = ProgramBuilder::new();
        b.include(bad_path);
        assert!(matches!(
            emit(&b.build()),
            Err(EmitError::InvalidIncludePath { .. })
        ));
    }

    // InvalidGateOperand (U, CX, GateCall with indexed operand inside gate body)
    let bad_gate_ops = [
        GateOp::UGate(UGateOp {
            params: vec![Expr::int(0), Expr::int(0), Expr::int(0)],
            target: Argument::indexed("a", 0),
            span: Span::DUMMY,
        }),
        GateOp::CxGate(CxGateOp {
            control: Argument::indexed("a", 0),
            target: Argument::reg("b"),
            span: Span::DUMMY,
        }),
        GateOp::GateCall(GateCallOp {
            name: Ident {
                name: "x".into(),
                span: Span::DUMMY,
            },
            params: vec![],
            has_param_parens: false,
            qubits: vec![Argument::indexed("a", 0)],
            span: Span::DUMMY,
        }),
    ];
    for op in bad_gate_ops {
        let program = single_stmt_program(Stmt::Gate(GateDecl {
            name: Ident {
                name: "g".into(),
                span: Span::DUMMY,
            },
            params: vec![],
            has_param_parens: false,
            qubits: vec![
                Ident {
                    name: "a".into(),
                    span: Span::DUMMY,
                },
                Ident {
                    name: "b".into(),
                    span: Span::DUMMY,
                },
            ],
            body: vec![op],
            span: Span::DUMMY,
        }));
        assert!(matches!(
            emit(&program),
            Err(EmitError::InvalidGateOperand { .. })
        ));
    }

    // InvalidVersion
    for bad_src in [
        "OPENQASM 3.0;\nqreg q[1];",
        "OPENQASM 2.0e0;\nqreg q[1];",
        "OPENQASM ;\nqreg q[1];",
    ] {
        let parsed = parse(bad_src);
        assert!(
            matches!(emit(&parsed.program), Err(EmitError::InvalidVersion { .. })),
            "expected InvalidVersion for `{bad_src}`"
        );
    }
    let mismatched = Program {
        version: Some(VersionHeader {
            raw: "2.0".into(),
            version: Some(Version::major_only(2)),
            span: Span::DUMMY,
        }),
        statements: parse("qreg q[1];").program.statements,
        span: Span::DUMMY,
    };
    assert!(matches!(
        emit(&mismatched),
        Err(EmitError::InvalidVersion { .. })
    ));

    // InvalidIndent (both emit_program and emit_resolved)
    let valid_src = "OPENQASM 2.0;\nqreg q[1];\n";
    let valid_ast = assert_strict_ok(valid_src);
    let verified = analyze("main.qasm", valid_src).into_verified().unwrap();
    for bad_indent in ["// ", "x", "\n", "\r", "\u{00A0}"] {
        let opts = EmitOptions::new().with_indent(bad_indent);
        assert!(matches!(
            emit_program(&valid_ast, &opts),
            Err(EmitError::InvalidIndent { .. })
        ));
        assert!(matches!(
            emit_resolved(&verified, &opts),
            Err(EmitError::InvalidIndent { .. })
        ));
    }
}

#[test]
fn parse_emit_program_parse_round_trip() {
    let src = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[3];
creg c[3];
opaque delay(t) a;
gate empty a {}
gate rot(theta, phi) a, b {
  U(theta / 2, -phi, pi ^ 2) a;
  CX a, b;
  delay(sin(theta) + cos(phi)) b;
  barrier a, b;
}
U(ln(exp(1.5)), sqrt(4), tan(pi / 6)) q[0];
CX q[0], q[1];
empty q[2];
rot(pi / 4, -pi / 2) q[0], q[2];
barrier q[0], q[1], q[2];
measure q -> c;
reset q[2];
if (c == 5) rot(0.5, 1.0) q[0], q[1];
if (c == 999999999999999999999999999999) reset q[0];
"#;
    let first = assert_strict_ok(src);
    let emitted = emit(&first).expect("emit succeeds");
    let second = assert_strict_ok(&emitted);
    assert_eq!(strip_ast_program(&second), strip_ast_program(&first));
    assert_eq!(emit(&second).expect("second emit succeeds"), emitted);
}

#[test]
fn emit_resolved_custom_builtin_modes_and_collision_avoidance() {
    let custom = vec![CustomGateSig::new("iswap", 1, 2)];
    let opts_with_custom =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(custom));

    // Top-level call, call inside `if`, and call only inside an uncalled `gate` body.
    let top_src = "OPENQASM 2.0;\nqreg q[2];\niswap(pi / 2) q[0], q[1];\n";
    let if_src = "OPENQASM 2.0;\nqreg q[2];\ncreg c[1];\nif (c == 1) iswap(0) q[0], q[1];\n";
    let gate_src = "OPENQASM 2.0;\ngate wrap a, b {\n  iswap(0) a, b;\n}\n";

    for src in [top_src, if_src, gate_src] {
        let verified =
            analyze_with_options("main.qasm", src, &NoopIncludeResolver, &opts_with_custom)
                .into_verified()
                .expect("source with custom built-in must verify");

        let omitted = emit_resolved(
            &verified,
            &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::Omit),
        )
        .expect("omit succeeds");
        assert!(!omitted.contains("opaque iswap"));
        assert_strict_ok(&omitted);
        assert!(
            analyze_with_options(
                "out.qasm",
                &omitted,
                &NoopIncludeResolver,
                &opts_with_custom
            )
            .into_verified()
            .is_ok()
        );

        let as_opaque = emit_resolved(
            &verified,
            &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::EmitOpaque),
        )
        .expect("emit opaque succeeds");
        assert!(as_opaque.contains("opaque iswap(p0) q0, q1;"));
        assert!(
            analyze_with_options(
                "out.qasm",
                &as_opaque,
                &NoopIncludeResolver,
                &AnalyzeOptions::strict()
            )
            .into_verified()
            .is_ok(),
            "self-contained opaque output failed strict re-analysis:\n{as_opaque}"
        );

        let err = emit_resolved(
            &verified,
            &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::Reject),
        )
        .expect_err("reject must fail on referenced custom built-in");
        match err {
            EmitError::UnemittableCustomBuiltin { name, span } => {
                assert_eq!(name, "iswap");
                let call_offset = src.find("iswap").unwrap() as u32;
                assert_eq!(span.start, call_offset);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    // Unreferenced custom built-in triggers neither opaque emission nor rejection.
    let unused_src = "OPENQASM 2.0;\nqreg q[1];\n";
    let unused = analyze_with_options(
        "unused.qasm",
        unused_src,
        &NoopIncludeResolver,
        &opts_with_custom,
    )
    .into_verified()
    .unwrap();
    for mode in [
        CustomBuiltinEmit::Omit,
        CustomBuiltinEmit::EmitOpaque,
        CustomBuiltinEmit::Reject,
    ] {
        assert_eq!(
            emit_resolved(&unused, &EmitOptions::new().with_custom_builtins(mode)).unwrap(),
            unused_src
        );
    }

    // Program containing only an unreferenced custom built-in has nothing to emit.
    let empty_opts = AnalyzeOptions::relaxed().with_semantic(
        SemanticOptions::relaxed().with_custom_gates(vec![CustomGateSig::new("iswap", 0, 2)]),
    );
    let empty_verified = analyze_with_options("empty.qasm", "", &NoopIncludeResolver, &empty_opts)
        .into_verified()
        .unwrap();
    assert!(matches!(
        emit_resolved(&empty_verified, &EmitOptions::default()),
        Err(EmitError::EmptyProgram { .. })
    ));

    // Synthesized opaque stub parameters skip colliding global gate names so re-analysis
    // succeeds even with allow_gate_param_shadowing = false.
    let shadow_custom = vec![
        CustomGateSig::new("p0", 0, 1),
        CustomGateSig::new("q0", 0, 1),
        CustomGateSig::new("mix", 2, 2),
    ];
    let shadow_opts = AnalyzeOptions::strict().with_semantic(
        SemanticOptions::strict()
            .with_allow_gate_param_shadowing(false)
            .with_custom_gates(shadow_custom),
    );
    let shadow_src = "OPENQASM 2.0;\nqreg r[2];\np0 r[0];\nq0 r[1];\nmix(0, 1) r[0], r[1];\n";
    let shadow_verified = analyze_with_options(
        "shadow.qasm",
        shadow_src,
        &NoopIncludeResolver,
        &shadow_opts,
    )
    .into_verified()
    .unwrap();
    let shadow_emitted = emit_resolved(
        &shadow_verified,
        &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::EmitOpaque),
    )
    .unwrap();
    assert!(shadow_emitted.contains("opaque p0 q1;"));
    assert!(shadow_emitted.contains("opaque q0 q1;"));
    assert!(shadow_emitted.contains("opaque mix(p1, p2) q1, q2;"));
    let no_shadow = AnalyzeOptions::strict()
        .with_semantic(SemanticOptions::strict().with_allow_gate_param_shadowing(false));
    assert!(
        analyze_with_options(
            "shadow_out.qasm",
            &shadow_emitted,
            &NoopIncludeResolver,
            &no_shadow
        )
        .into_verified()
        .is_ok()
    );
}

#[test]
fn emit_resolved_handles_empty_barriers_zero_len_regs_and_relaxed_exprs() {
    let only_barrier = analyze("b.qasm", "barrier;").into_verified().unwrap();
    assert!(matches!(
        emit_resolved(&only_barrier, &EmitOptions::default()),
        Err(EmitError::EmptyProgram { .. })
    ));

    let src = "barrier;\nqreg a[2];\nbarrier;\nqreg b[3];\nbarrier;\ngate g x, y { U(+1e-5, 0, 0) x; barrier; }\ng a[0], b[0];\n";
    let verified = analyze("mixed.qasm", src).into_verified().unwrap();
    let emitted = emit_resolved(&verified, &EmitOptions::default()).unwrap();
    assert_eq!(
        emitted,
        concat!(
            "OPENQASM 2.0;\n",
            "qreg a[2];\n",
            "qreg b[3];\n",
            "gate g x, y {\n",
            "  U(1.0e-5, 0, 0) x;\n",
            "  barrier x, y;\n",
            "}\n",
            "barrier a;\n",
            "barrier a, b;\n",
            "g a[0], b[0];\n",
        )
    );
    let reparsed_verified = analyze_with_options(
        "mixed_out.qasm",
        &emitted,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    )
    .into_verified()
    .unwrap();
    let reparsed_snap = snapshot_resolved(reparsed_verified.as_resolved());
    let orig_snap = snapshot_resolved(verified.as_resolved());
    assert_eq!(reparsed_snap.version, Some(Version::new(2, 0)));
    assert_eq!(orig_snap.version, None);
    assert_eq!(reparsed_snap.qregs, orig_snap.qregs);
    assert_eq!(reparsed_snap.cregs, orig_snap.cregs);
    assert_eq!(reparsed_snap.ops, orig_snap.ops[1..]);
    assert_eq!(orig_snap.ops[0], OpSnapshot::Barrier(vec![]));

    let zero_src = "OPENQASM 2.0;\nqreg z[0];\ncreg cz[0];\nU(+2E3, 0, 0) z;\n";
    let zero_verified = analyze("zero.qasm", zero_src).into_verified().unwrap();
    let zero_emitted = emit_resolved(&zero_verified, &EmitOptions::default()).unwrap();
    assert_eq!(
        zero_emitted,
        "OPENQASM 2.0;\nqreg z[0];\ncreg cz[0];\nU(2.0E3, 0, 0) z;\n"
    );
    assert_strict_ok(&zero_emitted);
    let zero_opts = AnalyzeOptions::strict()
        .with_semantic(SemanticOptions::strict().with_allow_zero_length_register(true));
    assert!(
        analyze_with_options(
            "zero_out.qasm",
            &zero_emitted,
            &NoopIncludeResolver,
            &zero_opts
        )
        .into_verified()
        .is_ok()
    );
}

#[test]
fn analyze_emit_resolved_analyze_semantic_round_trip_with_qelib1() {
    let src = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[3];
creg c[3];
opaque blackbox(a) x;
gate myrot(theta) a, b {
  rx(theta / 2) a;
  ry(-theta) b;
  rz(sin(theta) + cos(theta)) a;
  xx(theta) a, b;
  barrier a, b;
}
h q;
cx q[0], q[1];
ccx q[0], q[1], q[2];
cu1(pi / 4) q[0], q[2];
cu3(pi / 2, pi / 4, -pi / 8) q[1], q[2];
blackbox(tan(0.25) + exp(0.1) + ln(2) + sqrt(9)) q[0];
myrot(pi / 3) q[0], q[1];
if (c == 0) measure q -> c;
reset q[2];
barrier q[0], q[2];
"#;
    let custom = vec![CustomGateSig::new("xx", 1, 2)];
    let opts =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(custom));
    let verified = analyze_with_options("circuit.qasm", src, &NoopIncludeResolver, &opts)
        .into_verified()
        .expect("qelib1 + custom built-in circuit must verify");

    // Round-trip under Omit with matching custom_gates.
    let emitted_omit = emit_resolved(&verified, &EmitOptions::default()).unwrap();
    let reanalyzed_omit =
        analyze_with_options("out_omit.qasm", &emitted_omit, &NoopIncludeResolver, &opts)
            .into_verified()
            .expect("omit round-trip must verify with matching custom_gates");
    assert_eq!(
        snapshot_resolved(reanalyzed_omit.as_resolved()),
        snapshot_resolved(verified.as_resolved())
    );

    // Round-trip under EmitOpaque with zero external custom_gates.
    let emitted_opaque = emit_resolved(
        &verified,
        &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::EmitOpaque),
    )
    .unwrap();
    let reanalyzed_opaque = analyze_with_options(
        "out_opaque.qasm",
        &emitted_opaque,
        &NoopIncludeResolver,
        &AnalyzeOptions::strict(),
    )
    .into_verified()
    .expect("emit-opaque round-trip must be self-contained");
    assert_eq!(
        snapshot_resolved(reanalyzed_opaque.as_resolved()),
        snapshot_resolved(verified.as_resolved())
    );

    // Verify single outer condition on broadcast `if (c == 0) measure q -> c;` survives.
    let orig_ops = verified.as_resolved().operations();
    let rt_ops = reanalyzed_opaque.as_resolved().operations();
    let orig_if = orig_ops
        .iter()
        .find(|op| matches!(op, ResolvedOp::If { .. }))
        .unwrap();
    let rt_if = rt_ops
        .iter()
        .find(|op| matches!(op, ResolvedOp::If { .. }))
        .unwrap();
    let orig_mat = verified
        .as_resolved()
        .collect_expanded(orig_if, 16)
        .unwrap();
    let rt_mat = reanalyzed_opaque
        .as_resolved()
        .collect_expanded(rt_if, 16)
        .unwrap();
    assert!(orig_mat.condition.is_some());
    assert_eq!(rt_mat.condition, orig_mat.condition);
    assert_eq!(rt_mat.ops.len(), 3);
}

#[test]
fn long_expression_chains_emit_without_stack_overflow() {
    let handle = thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            // Parser-bounded chain (depth 200 <= default 256): parse, emit, and normal Drop.
            let mut src = String::from("OPENQASM 2.0;\nU(1");
            for _ in 0..199 {
                src.push_str(" + 1");
            }
            src.push_str(", 0, 0) q[0];\n");
            let parsed = assert_strict_ok(&src);
            let emitted = emit(&parsed).expect("bounded chain emits");
            assert_eq!(emitted, src);
            drop(parsed);

            // Manually built 20,000-deep left-associative addition chain: emit AND normal drop.
            let mut add_chain = Expr::int(1);
            for _ in 0..20_000 {
                add_chain = Expr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(add_chain),
                    rhs: Box::new(Expr::int(1)),
                    span: Span::DUMMY,
                };
            }
            let mut b = ProgramBuilder::new();
            b.u(add_chain, Expr::int(0), Expr::int(0), Argument::reg("q"));
            let program = b.build();
            let add_out = emit(&program).expect("deep left-assoc chain emits iteratively");
            assert!(add_out.starts_with("OPENQASM 2.0;\nU(1 + 1 + 1"));
            assert!(add_out.ends_with(" + 1, 0, 0) q;\n"));
            assert_eq!(add_out.matches(" + ").count(), 20_000);
            drop(program);

            // Manually built 10,000-deep unary negation chain: emit AND normal drop.
            let mut neg_chain = Expr::ident("x");
            for _ in 0..10_000 {
                neg_chain = Expr::neg(neg_chain);
            }
            let mut b = ProgramBuilder::new();
            b.u(neg_chain, Expr::int(0), Expr::int(0), Argument::reg("q"));
            let program = b.build();
            let neg_out = emit(&program).expect("deep negation chain emits iteratively");
            assert!(neg_out.starts_with("OPENQASM 2.0;\nU(- - - -"));
            assert!(neg_out.ends_with("-x, 0, 0) q;\n"));
            assert_eq!(neg_out.matches('-').count(), 10_000);
            drop(program);

            // Deep ResolvedConstExpr and GateExpr also drop iteratively on a small stack.
            let mut resolved_chain = ResolvedConstExpr::Pi;
            let mut gate_chain = GateExpr::Pi;
            for _ in 0..20_000 {
                resolved_chain = ResolvedConstExpr::Unary {
                    op: UnaryOp::Neg,
                    operand: Box::new(resolved_chain),
                };
                gate_chain = GateExpr::Unary {
                    op: UnaryOp::Neg,
                    operand: Box::new(gate_chain),
                };
            }
            drop(resolved_chain);
            drop(gate_chain);
        })
        .expect("spawn small-stack test thread");

    handle.join().expect("small-stack emit test panicked");
}

#[test]
fn chained_unary_negations_preserve_strict_parse_depth_and_node_budgets() {
    for n in [2usize, 128, 129, 255] {
        let minuses = "-".repeat(n);
        let src = format!(
            "OPENQASM 2.0;\nqreg q[1];\ngate g a {{\n  U({minuses}1, 0, 0) a;\n}}\nU({minuses}1, 0, 0) q[0];\n"
        );
        let parsed = assert_strict_ok(&src);
        let emitted = emit(&parsed).expect("emit succeeds");
        let reparsed = assert_strict_ok(&emitted);
        assert_eq!(emit(&reparsed).expect("idempotent re-emit"), emitted);

        let verified = analyze_with_options(
            "m.qasm",
            &src,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict(),
        )
        .into_verified()
        .expect("strict analysis verifies");
        let emitted_res =
            emit_resolved(&verified, &EmitOptions::default()).expect("emit_resolved succeeds");
        assert!(
            analyze_with_options(
                "m2.qasm",
                &emitted_res,
                &NoopIncludeResolver,
                &AnalyzeOptions::strict()
            )
            .into_verified()
            .is_ok(),
            "n={n} failed strict re-analysis after emit_resolved"
        );
    }

    // Shallow expression containing many double negations close to default max_expr_nodes (4,096).
    let terms = vec!["--1"; 800];
    let expr = terms
        .chunks(32)
        .map(|chunk| format!("({})", chunk.join(" + ")))
        .collect::<Vec<_>>()
        .join(" + ");
    let src = format!("OPENQASM 2.0;\nU({expr}, 0, 0) q[0];\n");
    let parsed = assert_strict_ok(&src);
    let emitted = emit(&parsed).expect("shallow multi-negation emits");
    let reparsed = assert_strict_ok(&emitted);
    assert_eq!(strip_ast_program(&reparsed), strip_ast_program(&parsed));
}

#[test]
fn max_output_bytes_caps_header_exact_boundary_indent_and_empty_barriers() {
    let simple = "OPENQASM 2.0;\nqreg q[1];\n";
    let parsed = assert_strict_ok(simple);

    // Header itself cannot bypass the cap.
    for limit in [0usize, 1, 12] {
        let err = emit_program(
            &parsed,
            &EmitOptions::new().with_max_output_bytes(Some(limit)),
        )
        .expect_err("header must respect max_output_bytes");
        assert_eq!(err, EmitError::OutputTooLarge { limit });
        assert_eq!(err.span(), None);
    }

    // Exact boundary succeeds; one byte smaller fails.
    assert_eq!(
        emit_program(
            &parsed,
            &EmitOptions::new().with_max_output_bytes(Some(simple.len()))
        )
        .unwrap(),
        simple
    );
    assert_eq!(
        emit_program(
            &parsed,
            &EmitOptions::new().with_max_output_bytes(Some(simple.len() - 1))
        ),
        Err(EmitError::OutputTooLarge {
            limit: simple.len() - 1,
        })
    );
    assert_eq!(
        emit_program(&parsed, &EmitOptions::new().with_max_output_bytes(None)).unwrap(),
        simple
    );

    // Large indentation counts against max_output_bytes.
    let gate_ast = assert_strict_ok("OPENQASM 2.0;\ngate g a {\n  U(0, 0, 0) a;\n}\n");
    let huge_indent = " ".repeat(2_000);
    assert_eq!(
        emit_program(
            &gate_ast,
            &EmitOptions::new()
                .with_indent(huge_indent)
                .with_max_output_bytes(Some(512)),
        ),
        Err(EmitError::OutputTooLarge { limit: 512 })
    );

    // Top-level compact empty barriers expanding quadratically stop once limit is reached.
    let mut top_barrier_src = String::from("OPENQASM 2.0;\n");
    for i in 0..120 {
        top_barrier_src.push_str(&format!("qreg q{i}[1];\n"));
    }
    for _ in 0..120 {
        top_barrier_src.push_str("barrier;\n");
    }
    let top_verified = analyze("barriers.qasm", &top_barrier_src)
        .into_verified()
        .unwrap();
    assert_eq!(
        emit_resolved(
            &top_verified,
            &EmitOptions::new().with_max_output_bytes(Some(4_096))
        ),
        Err(EmitError::OutputTooLarge { limit: 4_096 })
    );

    // Gate-body compact empty barriers expanding quadratically also honor max_output_bytes.
    let params: Vec<String> = (0..120).map(|i| format!("a{i}")).collect();
    let mut gate_barrier_src = format!("OPENQASM 2.0;\ngate wide {} {{\n", params.join(", "));
    for _ in 0..120 {
        gate_barrier_src.push_str("  barrier;\n");
    }
    gate_barrier_src.push_str("}\n");
    let gate_verified = analyze("gate_barriers.qasm", &gate_barrier_src)
        .into_verified()
        .unwrap();
    assert_eq!(
        emit_resolved(
            &gate_verified,
            &EmitOptions::new().with_max_output_bytes(Some(4_096))
        ),
        Err(EmitError::OutputTooLarge { limit: 4_096 })
    );
}

#[test]
fn custom_builtin_reject_uses_earliest_span_and_opaque_avoids_registers() {
    // Earlier top-level reference wins over later gate-body reference.
    let src1 = "OPENQASM 2.0;\nqreg q[1];\next q[0];\ngate wrap a { ext a; }\n";
    let opts1 = AnalyzeOptions::strict().with_semantic(
        SemanticOptions::strict().with_custom_gates(vec![CustomGateSig::new("ext", 0, 1)]),
    );
    let v1 = analyze_with_options("m.qasm", src1, &NoopIncludeResolver, &opts1)
        .into_verified()
        .unwrap();
    let err1 = emit_resolved(
        &v1,
        &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::Reject),
    )
    .unwrap_err();
    assert_eq!(
        err1.span().map(|s| s.start),
        Some(src1.find("ext q[0]").unwrap() as u32)
    );

    // Earlier call wins even when registered after another referenced custom built-in.
    let src2 = "OPENQASM 2.0;\nqreg q[1];\next_b q[0];\next_a q[0];\n";
    let opts2 =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(vec![
            CustomGateSig::new("ext_a", 0, 1),
            CustomGateSig::new("ext_b", 0, 1),
        ]));
    let v2 = analyze_with_options("m.qasm", src2, &NoopIncludeResolver, &opts2)
        .into_verified()
        .unwrap();
    let err2 = emit_resolved(
        &v2,
        &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::Reject),
    )
    .unwrap_err();
    match &err2 {
        EmitError::UnemittableCustomBuiltin { name, span } => {
            assert_eq!(name, "ext_b");
            assert_eq!(span.start, src2.find("ext_b").unwrap() as u32);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        err2.span().map(|s| s.start),
        Some(src2.find("ext_b").unwrap() as u32)
    );

    // EmitOpaque placeholders avoid declared qreg and creg names as well as gate names.
    let src3 = "OPENQASM 2.0;\nqreg p0[2];\ncreg q0[2];\next(0) p0[0], p0[1];\nother(0,1) p0[0];\n";
    let opts3 =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(vec![
            CustomGateSig::new("ext", 1, 2),
            CustomGateSig::new("other", 2, 1),
        ]));
    let v3 = analyze_with_options("m.qasm", src3, &NoopIncludeResolver, &opts3)
        .into_verified()
        .unwrap();
    let emitted = emit_resolved(
        &v3,
        &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::EmitOpaque),
    )
    .unwrap();
    assert!(emitted.contains("opaque other(p1, p2) q1;"));
    assert!(
        emitted.contains("opaque ext(p1) q1, q2;"),
        "expected placeholders to avoid qreg/creg names:\n{emitted}"
    );
    assert!(
        analyze_with_options(
            "out.qasm",
            &emitted,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict()
        )
        .into_verified()
        .is_ok()
    );
}

#[test]
fn emit_error_span_and_indent_and_lenient_semantic_round_trip() {
    let dummy = Span::DUMMY;
    assert_eq!(EmitError::EmptyProgram { span: dummy }.span(), Some(dummy));
    assert_eq!(EmitError::InvalidIndent { indent: "x".into() }.span(), None);
    assert_eq!(EmitError::OutputTooLarge { limit: 10 }.span(), None);

    let gate_src = "OPENQASM 2.0;\ngate g a {\n  U(0, 0, 0) a;\n}\n";
    let gate_ast = assert_strict_ok(gate_src);
    for indent in ["", " \t "] {
        let emitted = emit_program(&gate_ast, &EmitOptions::new().with_indent(indent)).unwrap();
        assert_strict_ok(&emitted);
        assert!(emitted.contains(&format!("\n{indent}U(0, 0, 0) a;\n")));
    }

    // Lenient duplicate barrier and non-finite expr re-analyze cleanly with matching options.
    let lenient_sem = SemanticOptions::strict()
        .with_duplicate_barrier_qubit(DiagnosticPolicy::Warn)
        .with_non_finite_expr(DiagnosticPolicy::Warn);
    let lenient_opts = AnalyzeOptions::strict().with_semantic(lenient_sem);
    let src = "OPENQASM 2.0;\nqreg q[1];\nbarrier q[0], q[0];\nU(1 / 0, 0, 0) q[0];\n";
    let verified = analyze_with_options("l.qasm", src, &NoopIncludeResolver, &lenient_opts)
        .into_verified()
        .unwrap();
    let emitted = emit_resolved(&verified, &EmitOptions::default()).unwrap();
    assert_strict_ok(&emitted);
    assert!(
        analyze_with_options("l2.qasm", &emitted, &NoopIncludeResolver, &lenient_opts)
            .into_verified()
            .is_ok()
    );
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next() as usize) % upper
    }
}

fn gen_valid_expr(rng: &mut XorShift64, depth: usize, allow_ident: bool) -> Expr {
    if depth == 0 {
        let choices = if allow_ident { 7 } else { 6 };
        return match rng.range(choices) {
            0 => Expr::int(rng.range(10) as u64),
            1 => Expr::real_raw("0.5"),
            2 => Expr::real_raw("1."),
            3 => Expr::real_raw(".25"),
            4 => Expr::real_raw("2e-3"),
            5 => Expr::pi_lit(),
            _ => Expr::ident("p"),
        };
    }
    match rng.range(10) {
        0 => Expr::neg(gen_valid_expr(rng, depth - 1, allow_ident)),
        1 => Expr::Unary {
            op: UnaryOp::Pos,
            operand: Box::new(gen_valid_expr(rng, depth - 1, allow_ident)),
            span: Span::DUMMY,
        },
        2 => Expr::Group {
            expr: Box::new(gen_valid_expr(rng, depth - 1, allow_ident)),
            span: Span::DUMMY,
        },
        3 => {
            let func = [
                MathFunc::Sin,
                MathFunc::Cos,
                MathFunc::Tan,
                MathFunc::Exp,
                MathFunc::Ln,
                MathFunc::Sqrt,
            ][rng.range(6)];
            Expr::MathCall {
                func,
                arg: Box::new(gen_valid_expr(rng, depth - 1, allow_ident)),
                span: Span::DUMMY,
            }
        }
        4..=8 => {
            let op = [
                BinaryOp::Add,
                BinaryOp::Sub,
                BinaryOp::Mul,
                BinaryOp::Div,
                BinaryOp::Pow,
            ][rng.range(5)];
            Expr::Binary {
                op,
                lhs: Box::new(gen_valid_expr(rng, depth - 1, allow_ident)),
                rhs: Box::new(gen_valid_expr(rng, depth - 1, allow_ident)),
                span: Span::DUMMY,
            }
        }
        _ => gen_valid_expr(rng, 0, allow_ident),
    }
}

#[test]
fn deterministic_random_exprs_and_f64_bits_round_trip() {
    let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
    let lenient_eval = SemanticOptions::strict().with_non_finite_expr(DiagnosticPolicy::Allow);

    for _ in 0..1_000 {
        let gate_expr = gen_valid_expr(&mut rng, 4, true);
        let const_expr = gen_valid_expr(&mut rng, 4, false);
        let mut b = ProgramBuilder::new();
        b.qreg("q", 1)
            .gate("g", &["p"], &["a"], |body| {
                body.u(gate_expr, Expr::int(0), Expr::int(0), "a");
            })
            .u(
                const_expr,
                Expr::int(0),
                Expr::int(0),
                Argument::indexed("q", 0),
            );
        let program = b.build();

        let emitted = emit(&program).expect("valid random AST must emit");
        let reparsed = assert_strict_ok(&emitted);
        assert_eq!(
            strip_ast_program(&reparsed),
            normalize_random_program(&program)
        );
        assert_eq!(emit(&reparsed).expect("emit_program idempotent"), emitted);

        let verified =
            analyze_program(program.version.as_ref(), &program.statements, &lenient_eval)
                .into_verified()
                .expect("random AST verifies");
        let resolved_text =
            emit_resolved(&verified, &EmitOptions::default()).expect("emit_resolved");
        assert_strict_ok(&resolved_text);
        let reanalyzed = analyze_with_options(
            "rt.qasm",
            &resolved_text,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict().with_semantic(lenient_eval.clone()),
        )
        .into_verified()
        .expect("emit_resolved round-trip verifies");
        assert_eq!(
            snapshot_resolved(reanalyzed.as_resolved()),
            normalize_random_snapshot(snapshot_resolved(verified.as_resolved()))
        );
        assert_eq!(
            emit_resolved(&reanalyzed, &EmitOptions::default()).unwrap(),
            resolved_text
        );
    }

    // Random raw AST fields: whenever emit succeeds, output strictly parses and re-emits identically.
    let raw_idents = ["q", "id", "Bad", "_x", "exp", "U", "CX", ""];
    let raw_ints = ["0", "7", "01", "-1", ""];
    let raw_reals = ["0.5", "1e-5", ".", "1e", "NaN", "-1.0"];
    let raw_paths = ["a.inc", "a\"b.inc", "a\nb.inc", "a\rb.inc", ""];
    for _ in 0..1_000 {
        let mut b = ProgramBuilder::new();
        match rng.range(4) {
            0 => {
                b.include(raw_paths[rng.range(raw_paths.len())]);
            }
            1 => {
                b.qreg(raw_idents[rng.range(raw_idents.len())], rng.range(4));
            }
            2 => {
                b.if_eq_raw(
                    raw_idents[rng.range(raw_idents.len())],
                    raw_ints[rng.range(raw_ints.len())],
                    QOp::reset(Argument::reg(raw_idents[rng.range(raw_idents.len())])),
                );
            }
            _ => {
                b.u(
                    Expr::real_raw(raw_reals[rng.range(raw_reals.len())]),
                    Expr::int_raw(raw_ints[rng.range(raw_ints.len())]),
                    Expr::ident(raw_idents[rng.range(raw_idents.len())]),
                    Argument::reg(raw_idents[rng.range(raw_idents.len())]),
                );
            }
        }
        match emit(&b.build()) {
            Ok(text) => {
                let reparsed = assert_strict_ok(&text);
                assert_eq!(emit(&reparsed).expect("idempotent"), text);
            }
            Err(err) => {
                assert!(!err.to_string().is_empty());
            }
        }
    }

    // Random finite f64 bit patterns preserve IEEE 754 bit identity (-0.0 normalized to +0.0).
    let strict_sem = SemanticOptions::strict();
    for _ in 0..2_000 {
        let value = f64::from_bits(rng.next());
        let Some(expr) = Expr::real(value) else {
            assert!(!value.is_finite());
            continue;
        };
        let mut b = ProgramBuilder::new();
        b.qreg("q", 1)
            .u(expr, Expr::int(0), Expr::int(0), Argument::indexed("q", 0));
        let emitted = emit(&b.build()).expect("Expr::real always emits strictly");
        let parsed = assert_strict_ok(&emitted);
        let verified = analyze_program(parsed.version.as_ref(), &parsed.statements, &strict_sem)
            .into_verified()
            .expect("emitted finite f64 verifies");
        let ResolvedOp::UGate { theta, .. } = &verified.as_resolved().operations()[0] else {
            panic!("expected UGate");
        };
        let expected_bits = if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        };
        assert_eq!(theta.value.map(f64::to_bits), Some(expected_bits));
    }
}

fn normalize_real_text(raw: &str) -> String {
    if raw == "2e-3" {
        "2.0e-3".to_owned()
    } else {
        raw.to_owned()
    }
}

fn normalize_random_expr(expr: &Expr) -> Expr {
    match strip_expr(expr) {
        Expr::Real(ref lit) => Expr::real_raw(normalize_real_text(&lit.raw)),
        Expr::Unary {
            op: UnaryOp::Neg,
            ref operand,
            ..
        } => Expr::neg(normalize_random_expr(operand)),
        Expr::Binary {
            op,
            ref lhs,
            ref rhs,
            ..
        } => Expr::Binary {
            op,
            lhs: Box::new(normalize_random_expr(lhs)),
            rhs: Box::new(normalize_random_expr(rhs)),
            span: Span::DUMMY,
        },
        Expr::MathCall { func, ref arg, .. } => Expr::MathCall {
            func,
            arg: Box::new(normalize_random_expr(arg)),
            span: Span::DUMMY,
        },
        other => other,
    }
}

fn normalize_random_program(program: &Program) -> Program {
    let mut stripped = strip_ast_program(program);
    for stmt in &mut stripped.statements {
        match stmt {
            Stmt::Gate(decl) => {
                for op in &mut decl.body {
                    if let GateOp::UGate(u) = op {
                        u.params = u.params.iter().map(normalize_random_expr).collect();
                    }
                }
            }
            Stmt::QOp(QOp::UGate(u)) => {
                u.params = u.params.iter().map(normalize_random_expr).collect();
            }
            _ => {}
        }
    }
    stripped
}

fn normalize_const_expr(expr: ResolvedConstExpr) -> ResolvedConstExpr {
    match expr {
        ResolvedConstExpr::Real(ref raw) => ResolvedConstExpr::Real(normalize_real_text(raw)),
        ResolvedConstExpr::Unary {
            op: UnaryOp::Pos,
            ref operand,
        } => normalize_const_expr(operand.as_ref().clone()),
        ResolvedConstExpr::Unary {
            op: UnaryOp::Neg,
            ref operand,
        } => ResolvedConstExpr::Unary {
            op: UnaryOp::Neg,
            operand: Box::new(normalize_const_expr(operand.as_ref().clone())),
        },
        ResolvedConstExpr::Binary {
            op,
            ref lhs,
            ref rhs,
        } => ResolvedConstExpr::Binary {
            op,
            lhs: Box::new(normalize_const_expr(lhs.as_ref().clone())),
            rhs: Box::new(normalize_const_expr(rhs.as_ref().clone())),
        },
        ResolvedConstExpr::MathCall { func, ref arg } => ResolvedConstExpr::MathCall {
            func,
            arg: Box::new(normalize_const_expr(arg.as_ref().clone())),
        },
        other => other,
    }
}

fn normalize_gate_expr(expr: GateExpr) -> GateExpr {
    match expr {
        GateExpr::Real(ref raw) => GateExpr::Real(normalize_real_text(raw)),
        GateExpr::Unary {
            op: UnaryOp::Pos,
            ref operand,
        } => normalize_gate_expr(operand.as_ref().clone()),
        GateExpr::Unary {
            op: UnaryOp::Neg,
            ref operand,
        } => GateExpr::Unary {
            op: UnaryOp::Neg,
            operand: Box::new(normalize_gate_expr(operand.as_ref().clone())),
        },
        GateExpr::Binary {
            op,
            ref lhs,
            ref rhs,
        } => GateExpr::Binary {
            op,
            lhs: Box::new(normalize_gate_expr(lhs.as_ref().clone())),
            rhs: Box::new(normalize_gate_expr(rhs.as_ref().clone())),
        },
        GateExpr::MathCall { func, ref arg } => GateExpr::MathCall {
            func,
            arg: Box::new(normalize_gate_expr(arg.as_ref().clone())),
        },
        other => other,
    }
}

fn normalize_random_snapshot(mut snap: ResolvedSnapshot) -> ResolvedSnapshot {
    for gate in &mut snap.gates {
        if let GateKindSnapshot::User { body, .. } = &mut gate.kind {
            for op in body {
                if let GateOpSnapshot::U(t, p, l, q) = op {
                    *op = GateOpSnapshot::U(
                        normalize_gate_expr(t.clone()),
                        normalize_gate_expr(p.clone()),
                        normalize_gate_expr(l.clone()),
                        *q,
                    );
                }
            }
        }
    }
    for op in &mut snap.ops {
        if let OpSnapshot::U(t, p, l, q) = op {
            *op = OpSnapshot::U(
                normalize_const_expr(t.clone()),
                normalize_const_expr(p.clone()),
                normalize_const_expr(l.clone()),
                *q,
            );
        }
    }
    snap
}

#[test]
fn all_emit_error_variants_report_expected_span_and_display() {
    let sp = Span::new(SourceId::new(3), 4, 9);
    let spanned = [
        EmitError::ContainsErrorNode { span: sp },
        EmitError::EmptyProgram { span: sp },
        EmitError::EmptyBarrier { span: sp },
        EmitError::EmptyArgumentList { span: sp },
        EmitError::InvalidIdentifier {
            name: "Bad".into(),
            span: sp,
        },
        EmitError::InvalidIntLiteral {
            raw: "01".into(),
            span: sp,
        },
        EmitError::InvalidRealLiteral {
            raw: "1e".into(),
            span: sp,
        },
        EmitError::InvalidIncludePath {
            path: "a\"b".into(),
            span: sp,
        },
        EmitError::InvalidGateOperand { span: sp },
        EmitError::InvalidVersion {
            raw: "2.0".into(),
            span: sp,
        },
        EmitError::UnemittableCustomBuiltin {
            name: "ext".into(),
            span: sp,
        },
    ];
    for err in &spanned {
        assert_eq!(err.span(), Some(sp), "missing span on {err:?}");
        let msg = err.to_string();
        assert!(!msg.is_empty());
        assert!(!msg.ends_with('.'), "unexpected trailing period in `{msg}`");
    }
    let ver_msg = EmitError::InvalidVersion {
        raw: "2".repeat(200),
        span: sp,
    }
    .to_string();
    assert!(ver_msg.contains("mismatched"), "{ver_msg}");
    assert!(ver_msg.contains("..."), "{ver_msg}");

    for unspanned in [
        EmitError::InvalidIndent {
            indent: "//".into(),
        },
        EmitError::OutputTooLarge { limit: 64 },
    ] {
        assert_eq!(unspanned.span(), None);
        let msg = unspanned.to_string();
        assert!(!msg.is_empty());
        assert!(!msg.ends_with('.'), "unexpected trailing period in `{msg}`");
    }
}

#[test]
fn emit_error_precedence_crlf_utf8_and_emit_opaque_output_limits() {
    let custom = vec![CustomGateSig::new("ext", 8, 8)];
    let opts =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(custom));
    let src = "OPENQASM 2.0;\nqreg q[8];\next(0, 0, 0, 0, 0, 0, 0, 0) q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7];\n";
    let verified = analyze_with_options("m.qasm", src, &NoopIncludeResolver, &opts)
        .into_verified()
        .unwrap();

    // InvalidIndent wins over Reject and max_output_bytes = Some(0).
    let bad_indent = EmitOptions::new()
        .with_indent("x")
        .with_custom_builtins(CustomBuiltinEmit::Reject)
        .with_max_output_bytes(Some(0));
    assert!(matches!(
        emit_resolved(&verified, &bad_indent),
        Err(EmitError::InvalidIndent { .. })
    ));

    // Reject runs before allocating/writing header bytes even when max_output_bytes = Some(0).
    let reject_zero = EmitOptions::new()
        .with_custom_builtins(CustomBuiltinEmit::Reject)
        .with_max_output_bytes(Some(0));
    assert!(matches!(
        emit_resolved(&verified, &reject_zero),
        Err(EmitError::UnemittableCustomBuiltin { name, .. }) if name == "ext"
    ));

    // EmitOpaque honors exact byte boundary including CRLF trailing newline.
    let crlf_opts = EmitOptions::new()
        .with_line_ending(LineEnding::CrLf)
        .with_custom_builtins(CustomBuiltinEmit::EmitOpaque);
    let full = emit_resolved(&verified, &crlf_opts).unwrap();
    assert_eq!(
        emit_resolved(
            &verified,
            &crlf_opts.clone().with_max_output_bytes(Some(full.len()))
        )
        .unwrap(),
        full
    );
    assert_eq!(
        emit_resolved(
            &verified,
            &crlf_opts
                .clone()
                .with_max_output_bytes(Some(full.len() - 1)),
        ),
        Err(EmitError::OutputTooLarge {
            limit: full.len() - 1,
        })
    );
    // Omitting the trailing 2-byte CRLF fits at full.len() - 2.
    assert_eq!(
        emit_resolved(
            &verified,
            &crlf_opts
                .with_ensure_trailing_newline(false)
                .with_max_output_bytes(Some(full.len() - 2)),
        )
        .unwrap()
        .len(),
        full.len() - 2
    );

    // UTF-8 include path enforces byte length rather than Unicode scalar count.
    let mut b = ProgramBuilder::new();
    b.include("量子.inc");
    let prog = b.build();
    let emitted = emit(&prog).unwrap();
    assert_eq!(
        emit_program(
            &prog,
            &EmitOptions::new().with_max_output_bytes(Some(emitted.len()))
        )
        .unwrap(),
        emitted
    );
    assert_eq!(
        emit_program(
            &prog,
            &EmitOptions::new().with_max_output_bytes(Some(emitted.len() - 1)),
        ),
        Err(EmitError::OutputTooLarge {
            limit: emitted.len() - 1,
        })
    );
}

#[test]
fn custom_builtin_reject_orders_if_gate_body_and_cross_file_deterministically() {
    let custom = vec![CustomGateSig::new("ext", 0, 1)];
    let opts =
        AnalyzeOptions::strict().with_semantic(SemanticOptions::strict().with_custom_gates(custom));
    let reject = EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::Reject);

    // Earlier `if`-guarded call beats later gate-body and unconditional top-level calls.
    let if_first = "OPENQASM 2.0;\nqreg q[1];\ncreg c[1];\nif (c == 1) ext q[0];\ngate g a { ext a; ext a; }\next q[0];\n";
    let v_if = analyze_with_options("m.qasm", if_first, &NoopIncludeResolver, &opts)
        .into_verified()
        .unwrap();
    let err_if = emit_resolved(&v_if, &reject).unwrap_err();
    assert_eq!(
        err_if.span().map(|s| s.start),
        Some(if_first.find("ext q[0]").unwrap() as u32)
    );

    // Multiple calls inside one gate body pick the first call in that body.
    let gate_only = "OPENQASM 2.0;\ngate g a {\n  ext a;\n  ext a;\n}\n";
    let v_gate = analyze_with_options("m.qasm", gate_only, &NoopIncludeResolver, &opts)
        .into_verified()
        .unwrap();
    let err_gate = emit_resolved(&v_gate, &reject).unwrap_err();
    assert_eq!(
        err_gate.span().map(|s| s.start),
        Some(gate_only.find("ext a").unwrap() as u32)
    );

    // Cross-file ordering follows `(span.source, span.start)` deterministically (root SourceId(0) < include SourceId(1)).
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("sub.inc", "ext q[0];\n");
    let root_src = "OPENQASM 2.0;\nqreg q[1];\ninclude \"sub.inc\";\next q[0];\n";
    let v_cross = analyze_with_options("main.qasm", root_src, &mem, &opts)
        .into_verified()
        .unwrap();
    let err_cross = emit_resolved(&v_cross, &reject).unwrap_err();
    let span = err_cross.span().expect("custom builtin error carries span");
    assert_eq!(span.source, SourceId::ROOT);
    assert_eq!(span.start, root_src.find("ext q[0]").unwrap() as u32);
}

#[test]
fn emit_resolved_hoisted_regs_no_shadowing_and_policy_prerequisites() {
    // Gate declared before identically named qreg/creg still passes strict no-shadowing after hoisting.
    let src =
        "OPENQASM 2.0;\ngate g(a) q {\n  U(a, 0, 0) q;\n}\nqreg q[1];\ncreg a[1];\ng(0) q[0];\n";
    let no_shadow = AnalyzeOptions::strict()
        .with_semantic(SemanticOptions::strict().with_allow_gate_param_shadowing(false));
    let verified = analyze_with_options("hoist.qasm", src, &NoopIncludeResolver, &no_shadow)
        .into_verified()
        .unwrap();
    let emitted = emit_resolved(&verified, &EmitOptions::default()).unwrap();
    assert!(emitted.starts_with("OPENQASM 2.0;\nqreg q[1];\ncreg a[1];\ngate g(a) q {"));
    assert!(
        analyze_with_options("hoist2.qasm", &emitted, &NoopIncludeResolver, &no_shadow)
            .into_verified()
            .is_ok()
    );

    // Impossible `if` condition, duplicate barrier, and non-finite expr require matching policies.
    let cases = [
        (
            "OPENQASM 2.0;\nqreg q[1];\ncreg c[2];\nif (c == 99) reset q[0];\n",
            SemanticOptions::strict().with_impossible_if_condition(DiagnosticPolicy::Allow),
            SemanticOptions::strict().with_impossible_if_condition(DiagnosticPolicy::Error),
        ),
        (
            "OPENQASM 2.0;\nqreg q[1];\nbarrier q[0], q[0];\n",
            SemanticOptions::strict().with_duplicate_barrier_qubit(DiagnosticPolicy::Allow),
            SemanticOptions::strict(),
        ),
        (
            "OPENQASM 2.0;\nqreg q[1];\nU(1 / 0, 0, 0) q[0];\n",
            SemanticOptions::strict().with_non_finite_expr(DiagnosticPolicy::Allow),
            SemanticOptions::strict(),
        ),
    ];
    for (case_src, allow_sem, reject_sem) in cases {
        let allow_opts = AnalyzeOptions::strict().with_semantic(allow_sem);
        let reject_opts = AnalyzeOptions::strict().with_semantic(reject_sem);
        let verified = analyze_with_options("c.qasm", case_src, &NoopIncludeResolver, &allow_opts)
            .into_verified()
            .unwrap();
        let emitted = emit_resolved(&verified, &EmitOptions::default()).unwrap();
        assert_strict_ok(&emitted);
        assert!(
            analyze_with_options("c_ok.qasm", &emitted, &NoopIncludeResolver, &allow_opts)
                .into_verified()
                .is_ok()
        );
        assert!(
            analyze_with_options("c_err.qasm", &emitted, &NoopIncludeResolver, &reject_opts)
                .into_verified()
                .is_err()
        );
    }
}

#[test]
fn leading_zero_exponents_include_edge_paths_and_error_recovery_contracts() {
    let real_src =
        "qreg q[1];\ngate g a { U(01e2, 0e0, 00e-05) a; }\nU(1.e+2, .5e-2, 01e2) q[0];\n";
    let parsed = parse(real_src);
    assert!(!parsed.has_errors());
    let ast_out = emit(&parsed.program).unwrap();
    assert_strict_ok(&ast_out);
    assert!(ast_out.contains("U(01.0e2, 0.0e0, 00.0e-05) a;"));
    assert!(ast_out.contains("U(1.e+2, .5e-2, 01.0e2) q[0];"));

    let verified = analyze("r.qasm", real_src).into_verified().unwrap();
    let res_out = emit_resolved(&verified, &EmitOptions::default()).unwrap();
    assert_strict_ok(&res_out);
    assert!(res_out.contains("U(01.0e2, 0.0e0, 00.0e-05) a;"));
    assert!(res_out.contains("U(1.e+2, .5e-2, 01.0e2) q[0];"));

    // Empty and NUL include paths emit valid lexer tokens; `expand` rejects them with Q2I001.
    for path in ["", "a\0b.inc"] {
        let mut b = ProgramBuilder::new();
        b.include(path);
        let text = emit(&b.build()).unwrap();
        let mut sm = SourceMap::new();
        let rid = sm.add_file("m.qasm", &text).unwrap();
        let reparsed = parse_in_source(rid, &text, &ParseOptions::strict());
        assert!(reparsed.diagnostics.is_empty());
        let expanded = expand(
            "m.qasm",
            &reparsed.program,
            &mut sm,
            &NoopIncludeResolver,
            &ParseOptions::strict(),
            &ExpandOptions::strict(),
        );
        assert_eq!(expanded.diagnostics.len(), 1);
        assert_eq!(expanded.diagnostics[0].code.as_deref(), Some(diag::Q2I001));
    }
    let mut b = ProgramBuilder::new();
    b.include("dir\\sub.inc");
    let backslash = emit(&b.build()).unwrap();
    assert_eq!(backslash, "OPENQASM 2.0;\ninclude \"dir\\sub.inc\";\n");
    assert_strict_ok(&backslash);

    // Invalid raw Builder fields leave `analyze_program` unverified with empty diagnostics,
    // whereas `emit_program` returns a typed `EmitError`.
    let mut bad_ident = ProgramBuilder::new();
    bad_ident.qreg("BadName", 1);
    let p_ident = bad_ident.build();
    let a_ident = analyze_program(
        p_ident.version.as_ref(),
        &p_ident.statements,
        &SemanticOptions::strict(),
    );
    assert!(
        !a_ident.has_errors()
            && a_ident.diagnostics().is_empty()
            && a_ident.into_verified() == Err(vec![])
    );
    assert!(matches!(
        emit(&p_ident),
        Err(EmitError::InvalidIdentifier { .. })
    ));

    let mut bad_int = ProgramBuilder::new();
    bad_int
        .creg("c", 2)
        .qreg("q", 1)
        .if_eq_raw("c", "01", QOp::reset(Argument::indexed("q", 0)));
    let p_int = bad_int.build();
    let a_int = analyze_program(
        p_int.version.as_ref(),
        &p_int.statements,
        &SemanticOptions::strict(),
    );
    assert!(
        !a_int.has_errors()
            && a_int.diagnostics().is_empty()
            && a_int.into_verified() == Err(vec![])
    );
    assert!(matches!(
        emit(&p_int),
        Err(EmitError::InvalidIntLiteral { .. })
    ));

    let mut bad_real = ProgramBuilder::new();
    bad_real.qreg("q", 1).u(
        Expr::real_raw("NaN"),
        Expr::int(0),
        Expr::int(0),
        Argument::indexed("q", 0),
    );
    let p_real = bad_real.build();
    let a_real = analyze_program(
        p_real.version.as_ref(),
        &p_real.statements,
        &SemanticOptions::strict(),
    );
    assert!(
        !a_real.has_errors()
            && a_real.diagnostics().is_empty()
            && a_real.into_verified() == Err(vec![])
    );
    assert!(matches!(
        emit(&p_real),
        Err(EmitError::InvalidRealLiteral { .. })
    ));

    // Error-recovered parses flag `has_errors()`, so callers must inspect it before `emit`.
    for recovered_src in [
        "OPENQASM 2.0;\ninclude 'unterminated\nqreg q[1];\n",
        "OPENQASM 2.0;\nU(2 ** 3, 0, 0) q[0];\n",
        "OPENQASM 2.0\nqreg q[1];\n",
    ] {
        let out = parse(recovered_src);
        assert!(
            out.has_errors(),
            "expected parse errors for `{recovered_src}`"
        );
        let emitted = emit(&out.program).expect("recovered AST has no Error placeholder");
        assert_strict_ok(&emitted);
    }
}

#[test]
fn emit_program_validates_identifiers_and_integers_in_every_position() {
    let bad_id = Ident {
        name: "Bad".into(),
        span: Span::DUMMY,
    };
    let ok_id = Ident {
        name: "ok".into(),
        span: Span::DUMMY,
    };
    let bad_int = IntLiteral {
        raw: "01".into(),
        span: Span::DUMMY,
    };
    let ok_int = IntLiteral {
        raw: "1".into(),
        span: Span::DUMMY,
    };

    let bad_ident_stmts = [
        Stmt::CReg {
            name: bad_id.clone(),
            size: ok_int.clone(),
            span: Span::DUMMY,
        },
        Stmt::Gate(GateDecl {
            name: bad_id.clone(),
            params: vec![],
            has_param_parens: false,
            qubits: vec![ok_id.clone()],
            body: vec![],
            span: Span::DUMMY,
        }),
        Stmt::Gate(GateDecl {
            name: ok_id.clone(),
            params: vec![bad_id.clone()],
            has_param_parens: true,
            qubits: vec![ok_id.clone()],
            body: vec![],
            span: Span::DUMMY,
        }),
        Stmt::Gate(GateDecl {
            name: ok_id.clone(),
            params: vec![],
            has_param_parens: false,
            qubits: vec![bad_id.clone()],
            body: vec![],
            span: Span::DUMMY,
        }),
        Stmt::Gate(GateDecl {
            name: ok_id.clone(),
            params: vec![],
            has_param_parens: false,
            qubits: vec![ok_id.clone()],
            body: vec![GateOp::Barrier {
                qubits: vec![bad_id.clone()],
                span: Span::DUMMY,
            }],
            span: Span::DUMMY,
        }),
        Stmt::Opaque(OpaqueDecl {
            name: bad_id.clone(),
            params: vec![],
            has_param_parens: false,
            qubits: vec![ok_id.clone()],
            span: Span::DUMMY,
        }),
        Stmt::QOp(QOp::call("Bad", vec![], vec![Argument::reg("ok")])),
        Stmt::QOp(QOp::measure(Argument::reg("ok"), Argument::reg("Bad"))),
        Stmt::QOp(QOp::reset(Argument::reg("Bad"))),
        Stmt::QOp(QOp::reset(Argument::indexed("Bad", 0))),
        Stmt::QOp(QOp::u(
            Expr::ident("Bad"),
            Expr::int(0),
            Expr::int(0),
            Argument::reg("ok"),
        )),
        Stmt::If {
            condition: IfCondition {
                register: bad_id,
                value: ok_int,
                span: Span::DUMMY,
            },
            op: Box::new(QOp::reset(Argument::reg("ok"))),
            span: Span::DUMMY,
        },
    ];
    for stmt in bad_ident_stmts {
        assert!(
            matches!(
                emit(&single_stmt_program(stmt.clone())),
                Err(EmitError::InvalidIdentifier { .. })
            ),
            "expected InvalidIdentifier for {stmt:?}"
        );
    }

    let bad_int_stmts = [
        Stmt::QReg {
            name: ok_id.clone(),
            size: bad_int.clone(),
            span: Span::DUMMY,
        },
        Stmt::CReg {
            name: ok_id.clone(),
            size: bad_int.clone(),
            span: Span::DUMMY,
        },
        Stmt::QOp(QOp::reset(Argument::Indexed {
            name: ok_id,
            index: bad_int,
            span: Span::DUMMY,
        })),
        Stmt::QOp(QOp::u(
            Expr::int_raw("01"),
            Expr::int(0),
            Expr::int(0),
            Argument::reg("ok"),
        )),
    ];
    for stmt in bad_int_stmts {
        assert!(
            matches!(
                emit(&single_stmt_program(stmt.clone())),
                Err(EmitError::InvalidIntLiteral { .. })
            ),
            "expected InvalidIntLiteral for {stmt:?}"
        );
    }
}

#[test]
fn iterative_drop_handles_all_compound_expression_variants_on_small_stack() {
    let handle = thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut right_bin = Expr::int(1);
            let mut group_chain = Expr::int(1);
            let mut math_chain = Expr::int(1);
            let mut rc_bin = ResolvedConstExpr::Pi;
            let mut rc_math = ResolvedConstExpr::Pi;
            let mut g_bin = GateExpr::Pi;
            let mut g_math = GateExpr::Pi;
            for _ in 0..20_000 {
                right_bin = Expr::pow(Expr::int(2), right_bin);
                group_chain = Expr::Group {
                    expr: Box::new(group_chain),
                    span: Span::DUMMY,
                };
                math_chain = Expr::sin(math_chain);
                rc_bin = ResolvedConstExpr::Binary {
                    op: BinaryOp::Add,
                    lhs: Box::new(rc_bin),
                    rhs: Box::new(ResolvedConstExpr::Pi),
                };
                rc_math = ResolvedConstExpr::MathCall {
                    func: MathFunc::Cos,
                    arg: Box::new(rc_math),
                };
                g_bin = GateExpr::Binary {
                    op: BinaryOp::Mul,
                    lhs: Box::new(GateExpr::Pi),
                    rhs: Box::new(g_bin),
                };
                g_math = GateExpr::MathCall {
                    func: MathFunc::Sqrt,
                    arg: Box::new(g_math),
                };
            }
            drop((
                right_bin,
                group_chain,
                math_chain,
                rc_bin,
                rc_math,
                g_bin,
                g_math,
            ));
        })
        .expect("spawn small-stack drop test thread");

    handle.join().expect("iterative drop panicked");
}
