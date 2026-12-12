//! Check resolved definitions against an isolated analysis of the embedded header.

use std::sync::LazyLock;

use crate::{
    AnalyzeOptions, GateExpr, GateKind, GateSymbol, Qelib1, ResolvedGateOp as Op, VerifiedProgram,
    analyze_with_options,
};
use qasmkit_common::{NoopIncludeResolver, Span};

#[cfg(test)]
use super::ConversionLimitKind;
use super::{Budget, ToIrError, debit};

fn reference(version: Qelib1) -> Option<&'static VerifiedProgram> {
    fn load(version: Qelib1) -> Option<VerifiedProgram> {
        analyze_with_options(
            "reference.qasm",
            r#"OPENQASM 2.0; include "qelib1.inc";"#,
            &NoopIncludeResolver,
            &AnalyzeOptions::default().with_qelib1(version),
        )
        .into_verified()
        .ok()
    }
    static SPEC: LazyLock<Option<VerifiedProgram>> = LazyLock::new(|| load(Qelib1::Spec));
    static LEGACY: LazyLock<Option<VerifiedProgram>> = LazyLock::new(|| load(Qelib1::QiskitLegacy));
    match version {
        Qelib1::Spec => SPEC.as_ref(),
        Qelib1::QiskitLegacy => LEGACY.as_ref(),
        _ => None,
    }
}

pub(super) fn recognize(
    p: &VerifiedProgram,
    work: &mut Budget,
) -> Result<Vec<Option<Qelib1>>, ToIrError> {
    // Verified calls bind only to earlier declarations. A single forward pass
    // therefore proves the entire closure, even for heavily shared callees.
    let mut proven = super::reserved(p.gates().len().min(work.left), Span::DUMMY)?;
    for gate in p.gates() {
        debit(work, 1, gate.span())?;
        let mut result = None;
        if let Some(version) = gate.embedded_qelib1()
            && let Some(lib) = reference(version)
            && let Some(expected) = lib.gate_by_name(gate.name())
            && matches_definition(gate, expected, work, |actual, canonical| {
                proven.get(actual.index()) == Some(&Some(version))
                    && p.gate(actual).map(GateSymbol::name)
                        == lib.gate(canonical).map(GateSymbol::name)
            })?
        {
            result = Some(version);
        }
        super::push(&mut proven, result, gate.span())?;
    }
    Ok(proven)
}

fn matches_definition(
    gate: &GateSymbol,
    expected: &GateSymbol,
    work: &mut Budget,
    bound: impl Fn(crate::GateId, crate::GateId) -> bool,
) -> Result<bool, ToIrError> {
    let (
        GateKind::User { body, .. },
        GateKind::User {
            body: reference, ..
        },
    ) = (gate.kind(), expected.kind())
    else {
        return Ok(false);
    };
    if gate.num_params() != expected.num_params()
        || gate.num_qubits() != expected.num_qubits()
        || body.len() != reference.len()
    {
        return Ok(false);
    }
    for (op, canonical) in body.iter().zip(reference) {
        let span = op.span();
        debit(work, 1, span)?;
        let same = match (op, canonical) {
            (
                Op::UGate {
                    theta,
                    phi,
                    lambda,
                    target,
                    ..
                },
                Op::UGate {
                    theta: a,
                    phi: b,
                    lambda: c,
                    target: q,
                    ..
                },
            ) => {
                target == q
                    && matches_expr(theta, a, work, span)?
                    && matches_expr(phi, b, work, span)?
                    && matches_expr(lambda, c, work, span)?
            }
            (
                Op::CxGate {
                    control, target, ..
                },
                Op::CxGate {
                    control: a,
                    target: b,
                    ..
                },
            ) => control == a && target == b,
            (
                Op::GateCall {
                    gate,
                    params,
                    qubits,
                    ..
                },
                Op::GateCall {
                    gate: callee,
                    params: args,
                    qubits: targets,
                    ..
                },
            ) => {
                if !bound(*gate, *callee) || qubits != targets || params.len() != args.len() {
                    return Ok(false);
                }
                for (actual, expected) in params.iter().zip(args) {
                    if !matches_expr(actual, expected, work, span)? {
                        return Ok(false);
                    }
                }
                true
            }
            _ => false,
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

fn matches_expr(
    actual: &GateExpr,
    expected: &GateExpr,
    work: &mut Budget,
    span: Span,
) -> Result<bool, ToIrError> {
    use GateExpr::*;
    let mut stack = vec![(actual, expected)];
    while let Some((left, right)) = stack.pop() {
        debit(work, 1, span)?;
        match (left, right) {
            (Real(a), Real(b)) if a == b => {}
            (Int(a), Int(b)) if a == b => {}
            (Pi, Pi) => {}
            (Param(a), Param(b)) if a == b => {}
            (
                Unary { op, operand },
                Unary {
                    op: other,
                    operand: arg,
                },
            ) if op == other => stack.push((operand, arg)),
            (
                MathCall { func, arg },
                MathCall {
                    func: other,
                    arg: operand,
                },
            ) if func == other => stack.push((arg, operand)),
            (
                Binary { op, lhs, rhs },
                Binary {
                    op: other,
                    lhs: a,
                    rhs: b,
                },
            ) if op == other => {
                stack
                    .try_reserve(2)
                    .map_err(|_| ToIrError::AllocationFailed { span })?;
                stack.push((rhs, b));
                stack.push((lhs, a));
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_both_closures_with_shifted_gate_ids() {
        for version in [Qelib1::Spec, Qelib1::QiskitLegacy] {
            let program = analyze_with_options(
                "main.qasm",
                r#"OPENQASM 2.0; gate local q { U(0,0,0) q; } include "qelib1.inc";"#,
                &NoopIncludeResolver,
                &AnalyzeOptions::default().with_qelib1(version),
            )
            .into_verified()
            .unwrap();
            let mut work = Budget::new(ConversionLimitKind::Work, usize::MAX);
            let proven = recognize(&program, &mut work).unwrap();
            assert_eq!(proven[0], None);
            assert_eq!(proven.len(), program.gates().len());
            assert!(proven.len() > 1);
            assert!(proven[1..].iter().all(|v| *v == Some(version)));
        }
    }

    #[test]
    fn rejects_a_rebound_dependency_and_changed_parameter_order() {
        let lib = reference(Qelib1::Spec).unwrap();
        let h = lib.gate_by_name("h").unwrap();
        let mut work = Budget::new(ConversionLimitKind::Work, usize::MAX);
        assert!(!matches_definition(h, h, &mut work, |_, _| false).unwrap());
        let changed = crate::analyze(
            "main.qasm",
            "OPENQASM 2.0; gate u3(a,b,c) q { U(a,c,b) q; }",
        )
        .into_verified()
        .unwrap();
        assert!(
            !matches_definition(
                changed.gate_by_name("u3").unwrap(),
                lib.gate_by_name("u3").unwrap(),
                &mut work,
                |_, _| true,
            )
            .unwrap()
        );
    }
}
