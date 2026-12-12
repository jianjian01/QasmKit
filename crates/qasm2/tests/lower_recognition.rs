//! Public conversion boundary for trusted qelib1 recognition.
use qasmkit_common::{IncludeResolver, MemoryIncludeResolver, NoopIncludeResolver};
use qasmkit_ir::{self as ir, GateBodyOp, GateDefKind, GateTarget, Param, StandardGate};
use qasmkit_qasm2::{self as q, Qelib1};
use qasmkit_qasm2::{StdlibRecognition, ToIrOptions, UGateConvention, to_ir};

fn recognized(input: &q::VerifiedProgram, convention: UGateConvention) -> ir::VerifiedIr {
    let mut options = ToIrOptions::default();
    options.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    options.u_convention = convention;
    to_ir(input, &options).unwrap()
}

fn analyzed(source: &str, library: Qelib1) -> q::VerifiedProgram {
    q::analyze_with_options(
        "main.qasm",
        source,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::default().with_qelib1(library),
    )
    .into_verified()
    .unwrap()
}

fn body(program: &ir::IrProgram, name: &str) -> Vec<(GateTarget, Vec<Param>, Vec<usize>)> {
    let gate = program.gates.iter().find(|g| g.name == name).unwrap();
    let GateDefKind::Composite { body } = &gate.kind else {
        panic!("expected composite {name}")
    };
    body.iter()
        .map(|op| {
            let GateBodyOp::GateCall {
                target,
                params,
                targets,
                ..
            } = op
            else {
                panic!("expected call")
            };
            (
                *target,
                params.clone(),
                targets.iter().map(|q| q.index()).collect(),
            )
        })
        .collect()
}

fn arguments(program: &ir::IrProgram, param: Param) -> Vec<usize> {
    let mut result = vec![];
    if let Param::Expr(id) = param {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            match program.exprs[id.index()] {
                ir::ExprNode::GateParam(id, _) => result.push(id.index()),
                ir::ExprNode::Unary { operand, .. } => stack.push(operand),
                ir::ExprNode::Binary { lhs, rhs, .. } => stack.extend([lhs, rhs]),
                ir::ExprNode::Float(..) | ir::ExprNode::Int(..) | ir::ExprNode::UnsignedInt(..) => {
                }
                ref other => panic!("unexpected phase node {other:?}"),
            }
        }
    }
    result.sort_unstable();
    result
}

#[test]
fn symbolic_calls_in_user_definitions_keep_local_bindings_and_compensations() {
    use GateTarget::Standard;
    use StandardGate::{Cu, GPhase, Rz};
    use UGateConvention::{Qiskit, SpecSu2};
    for lib in [Qelib1::Spec, Qelib1::QiskitLegacy] {
        let input = analyzed(
            r#"include "qelib1.inc";
            gate wrap(a,b,c) x,y { cu3(c,a,b) y,x; rz(b) y; }"#,
            lib,
        );
        for convention in [Qiskit, SpecSu2] {
            let output = recognized(&input, convention);
            let p = output.program();
            let calls = body(p, "wrap");
            let mut iter = calls.iter();
            let (target, params, wires) = iter.next().unwrap();
            assert_eq!((*target, wires.as_slice()), (Standard(Cu), &[1, 0][..]));
            assert_eq!(params.len(), 4);
            for (&param, index) in params.iter().zip([2, 0, 1]) {
                assert_eq!(arguments(p, param), [index]);
            }
            assert_eq!(params[3], Param::Float(0.));
            if lib == Qelib1::Spec || convention == SpecSu2 {
                // The spec library needs a relative phase on the original
                // control. Legacy SU(2) needs a global phase instead.
                for index in [0, 1] {
                    let (phase, args, targets) = iter.next().unwrap();
                    if lib == Qelib1::Spec {
                        assert_eq!(*phase, Standard(StandardGate::P));
                        assert_eq!(targets, &[1]);
                    } else {
                        assert_eq!(*phase, Standard(GPhase));
                        assert!(targets.is_empty());
                    }
                    assert_eq!(arguments(p, args[0]), [index]);
                }
            }
            let (target, params, wires) = iter.next().unwrap();
            assert_eq!((*target, wires.as_slice()), (Standard(Rz), &[1][..]));
            assert_eq!(arguments(p, params[0]), [1]);
            if convention == Qiskit {
                let (phase, args, targets) = iter.next().unwrap();
                assert_eq!(*phase, Standard(GPhase));
                assert!(targets.is_empty());
                assert_eq!(arguments(p, args[0]), [1]);
            }
            assert!(iter.next().is_none());
        }
    }
}

fn assert_user_h(input: &q::VerifiedProgram) {
    let output = recognized(input, UGateConvention::Qiskit);
    let p = output.program();
    let GateTarget::User(id) = body(p, "wrap")[0].0 else {
        panic!("untrusted h replaced")
    };
    assert_eq!(p.gates[id.index()].name, "h");
}

#[test]
fn user_resolvers_cannot_issue_trust_even_for_the_same_id_and_text() {
    let mut resolver = MemoryIncludeResolver::new();
    let file = q::Qelib1Resolver::new(Qelib1::Spec)
        .resolve("qelib1.inc", None)
        .unwrap();
    resolver
        .insert_resolved("alias.inc", file.clone())
        .insert_resolved("qelib1.inc", file);
    let options =
        q::AnalyzeOptions::default().with_qelib1_precedence(q::Qelib1Precedence::UserFirst);
    for path in ["alias.inc", "qelib1.inc"] {
        let src = format!(r#"include "{path}"; gate wrap q {{ h q; }}"#);
        let input = q::analyze_with_options("main.qasm", &src, &resolver, &options)
            .into_verified()
            .unwrap();
        assert_user_h(&input);
    }
    resolver.insert("qelib1.inc", "gate h q { U(0,0,0) q; }");
    let input = q::analyze_with_options(
        "main.qasm",
        r#"include "qelib1.inc"; gate wrap q { h q; }"#,
        &resolver,
        &options,
    )
    .into_verified()
    .unwrap();
    assert_user_h(&input);
}

#[test]
fn public_ast_analysis_never_inherits_embedded_trust() {
    let src = format!(
        "{}\ngate wrap q {{ h q; }}",
        q::qelib1_source(Qelib1::Spec).unwrap()
    );
    let ast = q::parse_include(&src);
    assert!(!ast.has_errors());
    let input = q::analyze_program(None, &ast.statements, &Default::default())
        .into_verified()
        .unwrap();
    assert_user_h(&input);
}

#[test]
fn compacted_gate_ids_cover_opaque_multicontrol_and_user_calls() {
    let input = analyzed(
        r#"opaque before q;
        include "qelib1.inc";
        opaque after q;
        gate wrap a,b,c,d,e { before a; h b; c4x a,b,c,d,e; after e; }
        qreg q[5]; wrap q[0],q[1],q[2],q[3],q[4];"#,
        Qelib1::QiskitLegacy,
    );
    let plain = to_ir(&input, &Default::default()).unwrap();
    assert!(
        plain
            .program()
            .gates
            .iter()
            .map(|g| g.name.as_str())
            .eq(input.gates().iter().map(q::GateSymbol::name))
    );
    let output = recognized(&input, UGateConvention::Qiskit);
    let p = output.program();
    assert!(!p.gates.iter().any(|g| g.name == "h"));
    let calls = body(p, "wrap");
    assert_eq!(calls[1].0, GateTarget::Standard(StandardGate::H));
    for (i, name) in [(0, "before"), (2, "c4x"), (3, "after")] {
        let GateTarget::User(id) = calls[i].0 else {
            panic!("expected {name}")
        };
        let gate = &p.gates[id.index()];
        assert_eq!(gate.name, name);
        assert_eq!(matches!(gate.kind, GateDefKind::Opaque), name != "c4x");
    }
    let [
        ir::Op::GateCall {
            target: GateTarget::User(id),
            ..
        },
    ] = p.blocks[p.entry.index()].ops.as_slice()
    else {
        panic!("expected wrap")
    };
    assert_eq!(id.index(), p.gates.len() - 1);
    assert_eq!(p.gates[id.index()].name, "wrap");
}

#[test]
fn unused_legacy_definitions_do_not_charge_the_emission_budget() {
    let input = analyzed(
        r#"include "qelib1.inc"; qreg q[1]; h q;"#,
        Qelib1::QiskitLegacy,
    );
    let mut opts = ToIrOptions::default();
    opts.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    opts.max_expanded_ops = 1;
    let out = to_ir(&input, &opts).unwrap();
    assert!(out.gates().is_empty());
    assert_eq!(out.blocks()[0].ops.len(), 1);
}

#[test]
fn recognized_u0_preserves_nonfinite_and_work_checks_across_modes() {
    use qasmkit_common::DiagnosticPolicy;
    use qasmkit_qasm2::{ConversionLimitKind, ToIrError};

    // 1. Strict source with u0(1.0e400) inside a user gate body must fail identically
    //    under both None and VerifiedQelib1, for both UGateConventions, and succeed
    //    identically when allow_non_finite_const is enabled.
    let strict_cases = [
        r#"OPENQASM 2.0; include "qelib1.inc"; gate f a { u0(1.0e400) a; } qreg q[1]; f q[0];"#,
        r#"OPENQASM 2.0; include "qelib1.inc"; gate f(p) a { u0(p + 1.0e400) a; } qreg q[1]; f(0.5) q[0];"#,
    ];
    for src in strict_cases {
        let input = q::analyze_with_options(
            "u0.qasm",
            src,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict().with_qelib1(Qelib1::QiskitLegacy),
        )
        .into_verified()
        .unwrap();
        for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
            for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1] {
                let mut opts = ToIrOptions::default();
                opts.u_convention = convention;
                opts.recognize_stdlib = recognition;
                assert!(
                    matches!(
                        to_ir(&input, &opts),
                        Err(ToIrError::NonFiniteConstant { .. })
                    ),
                    "expected NonFiniteConstant for {convention:?}/{recognition:?} on {src}"
                );
                opts.verify.allow_non_finite_const = true;
                to_ir(&input, &opts).unwrap();
            }
        }
    }

    // 2. Zero-length broadcast of top-level u0(1.0 / 0.0) under relaxed non-finite policy.
    let sem = q::SemanticOptions::relaxed().with_non_finite_expr(DiagnosticPolicy::Warn);
    let opts_qasm = q::AnalyzeOptions::relaxed()
        .with_qelib1(Qelib1::QiskitLegacy)
        .with_semantic(sem);
    let zero_src = r#"include "qelib1.inc"; qreg zero[0]; u0(1.0 / 0.0) zero;"#;
    let zero_prog = q::analyze_with_options("z.qasm", zero_src, &NoopIncludeResolver, &opts_qasm)
        .into_verified()
        .unwrap();
    for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1] {
        let mut opts = ToIrOptions::default();
        opts.recognize_stdlib = recognition;
        assert!(matches!(
            to_ir(&zero_prog, &opts),
            Err(ToIrError::NonFiniteConstant { .. })
        ));
        opts.verify.allow_non_finite_const = true;
        to_ir(&zero_prog, &opts).unwrap();
    }

    // 3. Long ignored expression inside gate body must still charge max_work.
    fn balanced_sum(depth: u32) -> String {
        if depth == 0 {
            "1.0".into()
        } else {
            let half = balanced_sum(depth - 1);
            format!("({half}+{half})")
        }
    }
    let small_prog = analyzed(
        r#"OPENQASM 2.0; include "qelib1.inc"; gate f a { u0(1.0) a; } qreg q[1]; f q[0];"#,
        Qelib1::QiskitLegacy,
    );
    // Depth 10 -> 1,024 leaves + 1,023 additions = 2,047 nodes (well within max_expr_depth=256).
    let long_expr = balanced_sum(10);
    let heavy_src = format!(
        r#"OPENQASM 2.0; include "qelib1.inc"; gate f a {{ u0({long_expr}) a; }} qreg q[1]; f q[0];"#
    );
    let heavy_prog = analyzed(&heavy_src, Qelib1::QiskitLegacy);
    let mut work_opts = ToIrOptions::default();
    work_opts.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    // Enough work for qelib1 recognition + small u0(1.0), but not for a 2,047-node ignored expr.
    work_opts.max_work = 2_500;
    to_ir(&small_prog, &work_opts).unwrap();
    let err = to_ir(&heavy_prog, &work_opts).unwrap_err();
    assert!(
        matches!(
            err,
            ToIrError::ResourceLimit {
                kind: ConversionLimitKind::Work,
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn u0_checks_deferred_arithmetic_when_binding_parameters() {
    for expr in ["1/0", "p/0", "1/(p-1)", "sqrt(-p)"] {
        let input = analyzed(
            &format!(
                r#"OPENQASM 2.0; include "qelib1.inc"; gate f(p) a {{ u0({expr}) a; }} qreg q[1]; f(1) q;"#
            ),
            Qelib1::QiskitLegacy,
        );
        for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1] {
            let mut opts = ToIrOptions::default();
            opts.recognize_stdlib = recognition;
            let lowered = to_ir(&input, &opts).unwrap();
            assert!(
                matches!(
                    ir::inline_gates(&lowered, &ir::InlineOptions::default()),
                    Err(ir::InlineError::NonFiniteConstant { .. })
                ),
                "{expr} {recognition:?}"
            );
        }
    }
}
