//! Self-contained OpenQASM 2.0 gate synthesis for IR [`StandardGate`]s.
//!
//! Every synthesized gate body uses only OpenQASM 2.0 primitives (`U` and `CX`)
//! so lifted programs never depend on `include "qelib1.inc";` or extra helper
//! declarations that could collide with user symbols.

use crate::{Argument, BinaryOp, CxGateOp, Expr, GateDecl, GateOp, Ident, UGateOp, UnaryOp};
use qasmkit_common::Span;
use qasmkit_ir::StandardGate;

use super::{
    Budget, UGateConvention,
    lift::{LiftResult, copy_text, reserved},
};

struct Names<'a> {
    work: &'a mut Budget,
    span: Span,
}

impl Names<'_> {
    fn id(&mut self, name: &str) -> LiftResult<Ident> {
        Ok(Ident::new(copy_text(self.work, name, self.span)?, DUMMY))
    }

    fn list(&mut self, names: &[&str]) -> LiftResult<Vec<Ident>> {
        let mut ids = reserved(names.len(), self.span)?;
        for name in names {
            ids.push(self.id(name)?);
        }
        Ok(ids)
    }
}

fn items<T, const N: usize>(array: [T; N], span: Span) -> LiftResult<Vec<T>> {
    let mut v = reserved(N, span)?;
    v.extend(array);
    Ok(v)
}

const DUMMY: Span = Span::DUMMY;

fn reg(name: &str, names: &mut Names<'_>) -> LiftResult<Argument> {
    Ok(Argument::Register {
        name: names.id(name)?,
        span: DUMMY,
    })
}

fn pi() -> Expr {
    Expr::Pi(DUMMY)
}

fn int(n: u64) -> Expr {
    Expr::int(n)
}

fn var(name: &str, names: &mut Names<'_>) -> LiftResult<Expr> {
    Ok(Expr::Ident(names.id(name)?))
}

fn neg(e: Expr) -> Expr {
    Expr::Unary {
        op: UnaryOp::Neg,
        operand: Box::new(e),
        span: DUMMY,
    }
}

fn mul(lhs: Expr, rhs: Expr) -> Expr {
    Expr::Binary {
        op: BinaryOp::Mul,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        span: DUMMY,
    }
}

fn div(lhs: Expr, rhs: Expr) -> Expr {
    Expr::Binary {
        op: BinaryOp::Div,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        span: DUMMY,
    }
}

fn pi_div(d: u64) -> Expr {
    div(pi(), int(d))
}

fn pi_mul_div(n: u64, d: u64) -> Expr {
    div(mul(int(n), pi()), int(d))
}

fn u(theta: Expr, phi: Expr, lambda: Expr, q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    Ok(GateOp::UGate(UGateOp {
        params: items([theta, phi, lambda], names.span)?,
        target: reg(q, names)?,
        span: DUMMY,
    }))
}

fn cx(c: &str, t: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    Ok(GateOp::CxGate(CxGateOp {
        control: reg(c, names)?,
        target: reg(t, names)?,
        span: DUMMY,
    }))
}

fn u_h(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(pi_div(2), int(0), pi(), q, names)
}

fn u_x(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(pi(), int(0), pi(), q, names)
}

fn u_s(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(int(0), int(0), pi_div(2), q, names)
}

fn u_sdg(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(int(0), int(0), neg(pi_div(2)), q, names)
}

fn u_t(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(int(0), int(0), pi_div(4), q, names)
}

fn u_tdg(q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(int(0), int(0), neg(pi_div(4)), q, names)
}

fn u_p(angle: Expr, q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(int(0), int(0), angle, q, names)
}

fn u_rx(angle: Expr, q: &str, names: &mut Names<'_>) -> LiftResult<GateOp> {
    u(angle, neg(pi_div(2)), pi_div(2), q, names)
}

/// Emits exact `R_Z(angle) q` under the chosen `UGateConvention` (0 global phase error in both).
fn push_rz(
    body: &mut Vec<GateOp>,
    angle: impl Fn(&mut Names<'_>) -> LiftResult<Expr>,
    q: &str,
    convention: UGateConvention,
    names: &mut Names<'_>,
) -> LiftResult<()> {
    match convention {
        UGateConvention::Qiskit => {
            // Keep pi separate from the angle so large rotations cannot round it away.
            let half = div(angle(names)?, int(2));
            body.push(u(pi(), int(0), int(0), q, names)?);
            body.push(u(
                neg(pi()),
                half,
                neg(div(angle(names)?, int(2))),
                q,
                names,
            )?);
        }
        UGateConvention::SpecSu2 => {
            // U_SpecSu2(0, 0, phi) = diag(e^{-i phi/2}, e^{i phi/2}) = R_Z(phi).
            body.push(u(int(0), int(0), angle(names)?, q, names)?);
        }
    }
    Ok(())
}

fn push_ccx(
    body: &mut Vec<GateOp>,
    a: &str,
    b: &str,
    c: &str,
    names: &mut Names<'_>,
) -> LiftResult<()> {
    body.extend([
        u_h(c, names)?,
        cx(b, c, names)?,
        u_tdg(c, names)?,
        cx(a, c, names)?,
        u_t(c, names)?,
        cx(b, c, names)?,
        u_tdg(c, names)?,
        cx(a, c, names)?,
        u_t(b, names)?,
        u_t(c, names)?,
        u_h(c, names)?,
        cx(a, b, names)?,
        u_t(a, names)?,
        u_tdg(b, names)?,
        cx(a, b, names)?,
    ]);
    Ok(())
}

/// Synthesizes a self-contained `gate` declaration for any non-primitive [`StandardGate`].
///
/// Returns `None` for `U`, `Cx` (OpenQASM 2.0 primitives) and `GPhase`.
/// Under [`UGateConvention::Qiskit`], every synthesized gate matches the exact
/// IR unitary matrix with zero global phase error. Under [`UGateConvention::SpecSu2`],
/// each synthesized gate matches `e^{i phi_nat} * G_IR` where `-phi_nat` is
/// accounted for by [`super::lift_phase::standard_gate_residual_phase`].
pub(super) fn synthesize_standard_gate(
    gate: StandardGate,
    convention: UGateConvention,
    work: &mut Budget,
    span: Span,
) -> LiftResult<Option<GateDecl>> {
    let names = &mut Names { work, span };
    use StandardGate::*;
    let (params, qubits, body): (&[&str], &[&str], Vec<GateOp>) = match gate {
        GPhase | U | Cx => return Ok(None),
        Id => (
            &[],
            &["a"],
            items([u(int(0), int(0), int(0), "a", names)?], span)?,
        ),
        X => (&[], &["a"], items([u_x("a", names)?], span)?),
        Y => (
            &[],
            &["a"],
            items([u(pi(), pi_div(2), pi_div(2), "a", names)?], span)?,
        ),
        Z => (
            &[],
            &["a"],
            items([u(int(0), int(0), pi(), "a", names)?], span)?,
        ),
        H => (&[], &["a"], items([u_h("a", names)?], span)?),
        S => (&[], &["a"], items([u_s("a", names)?], span)?),
        Sdg => (&[], &["a"], items([u_sdg("a", names)?], span)?),
        T => (&[], &["a"], items([u_t("a", names)?], span)?),
        Tdg => (&[], &["a"], items([u_tdg("a", names)?], span)?),
        Sx => match convention {
            UGateConvention::Qiskit => (
                &[],
                &["a"],
                items(
                    [
                        u(pi(), neg(pi_mul_div(3, 4)), pi_mul_div(3, 4), "a", names)?,
                        u(pi_div(2), pi_div(2), int(0), "a", names)?,
                    ],
                    span,
                )?,
            ),
            UGateConvention::SpecSu2 => (
                &[],
                &["a"],
                items(
                    [u_sdg("a", names)?, u_h("a", names)?, u_sdg("a", names)?],
                    span,
                )?,
            ),
        },
        Sxdg => match convention {
            UGateConvention::Qiskit => (
                &[],
                &["a"],
                items(
                    [
                        u(pi(), pi_mul_div(3, 4), neg(pi_mul_div(3, 4)), "a", names)?,
                        u(pi_div(2), neg(pi_div(2)), int(0), "a", names)?,
                    ],
                    span,
                )?,
            ),
            UGateConvention::SpecSu2 => (
                &[],
                &["a"],
                items([u_s("a", names)?, u_h("a", names)?, u_s("a", names)?], span)?,
            ),
        },
        P => (
            &["lambda"],
            &["a"],
            items([u_p(var("lambda", names)?, "a", names)?], span)?,
        ),
        Rx => (
            &["theta"],
            &["a"],
            items([u_rx(var("theta", names)?, "a", names)?], span)?,
        ),
        Ry => (
            &["theta"],
            &["a"],
            items([u(var("theta", names)?, int(0), int(0), "a", names)?], span)?,
        ),
        Rz => {
            let mut body = reserved(2, span)?;
            push_rz(&mut body, |names| var("phi", names), "a", convention, names)?;
            (&["phi"], &["a"], body)
        }
        Cy => (
            &[],
            &["a", "b"],
            items(
                [u_sdg("b", names)?, cx("a", "b", names)?, u_s("b", names)?],
                span,
            )?,
        ),
        Cz => (
            &[],
            &["a", "b"],
            items(
                [u_h("b", names)?, cx("a", "b", names)?, u_h("b", names)?],
                span,
            )?,
        ),
        Ch => {
            let mut body = items(
                [
                    u_h("b", names)?,
                    u_sdg("b", names)?,
                    cx("a", "b", names)?,
                    u_h("b", names)?,
                    u_t("b", names)?,
                    cx("a", "b", names)?,
                    u_t("b", names)?,
                    u_h("b", names)?,
                    u_s("b", names)?,
                    u_x("b", names)?,
                ],
                span,
            )?;
            body.try_reserve(2)
                .map_err(|_| super::FromIrError::AllocationFailed { span })?;
            match convention {
                UGateConvention::Qiskit => {
                    // Replace trailing `S a` with `e^{-i pi/4} S a = R_Z(pi/2) a` to cancel
                    // the +pi/4 global phase of qelib1's `ch` decomposition.
                    push_rz(
                        &mut body,
                        |_| Ok(pi_div(2)),
                        "a",
                        UGateConvention::Qiskit,
                        names,
                    )?;
                }
                UGateConvention::SpecSu2 => {
                    body.push(u_s("a", names)?);
                }
            }
            (&[], &["a", "b"], body)
        }
        Csx => (
            &[],
            &["a", "b"],
            items(
                [
                    u_h("b", names)?,
                    u_t("a", names)?,
                    cx("a", "b", names)?,
                    u_tdg("b", names)?,
                    cx("a", "b", names)?,
                    u_t("b", names)?,
                    u_h("b", names)?,
                ],
                span,
            )?,
        ),
        Swap => (
            &[],
            &["a", "b"],
            items(
                [
                    cx("a", "b", names)?,
                    cx("b", "a", names)?,
                    cx("a", "b", names)?,
                ],
                span,
            )?,
        ),
        Crx => (
            &["theta"],
            &["a", "b"],
            items(
                [
                    u_s("b", names)?,
                    cx("a", "b", names)?,
                    u(
                        neg(div(var("theta", names)?, int(2))),
                        int(0),
                        int(0),
                        "b",
                        names,
                    )?,
                    cx("a", "b", names)?,
                    u(
                        div(var("theta", names)?, int(2)),
                        neg(pi_div(2)),
                        int(0),
                        "b",
                        names,
                    )?,
                ],
                span,
            )?,
        ),
        Cry => (
            &["theta"],
            &["a", "b"],
            items(
                [
                    u(
                        div(var("theta", names)?, int(2)),
                        int(0),
                        int(0),
                        "b",
                        names,
                    )?,
                    cx("a", "b", names)?,
                    u(
                        neg(div(var("theta", names)?, int(2))),
                        int(0),
                        int(0),
                        "b",
                        names,
                    )?,
                    cx("a", "b", names)?,
                ],
                span,
            )?,
        ),
        Crz => (
            &["lambda"],
            &["a", "b"],
            items(
                [
                    u_p(div(var("lambda", names)?, int(2)), "b", names)?,
                    cx("a", "b", names)?,
                    u_p(neg(div(var("lambda", names)?, int(2))), "b", names)?,
                    cx("a", "b", names)?,
                ],
                span,
            )?,
        ),
        Cp => (
            &["lambda"],
            &["a", "b"],
            items(
                [
                    u_p(div(var("lambda", names)?, int(2)), "a", names)?,
                    cx("a", "b", names)?,
                    u_p(neg(div(var("lambda", names)?, int(2))), "b", names)?,
                    cx("a", "b", names)?,
                    u_p(div(var("lambda", names)?, int(2)), "b", names)?,
                ],
                span,
            )?,
        ),
        Cu => (
            &["theta", "phi", "lambda", "gamma"],
            &["c", "t"],
            items(
                [
                    u_p(var("gamma", names)?, "c", names)?,
                    // Keep each phase separate. Even halving before adding would
                    // lose the smaller rotation for widely separated magnitudes.
                    u_p(div(var("lambda", names)?, int(2)), "c", names)?,
                    u_p(div(var("phi", names)?, int(2)), "c", names)?,
                    u_p(div(var("lambda", names)?, int(2)), "t", names)?,
                    u_p(neg(div(var("phi", names)?, int(2))), "t", names)?,
                    cx("c", "t", names)?,
                    u_p(neg(div(var("phi", names)?, int(2))), "t", names)?,
                    u(
                        neg(div(var("theta", names)?, int(2))),
                        int(0),
                        neg(div(var("lambda", names)?, int(2))),
                        "t",
                        names,
                    )?,
                    cx("c", "t", names)?,
                    u(
                        div(var("theta", names)?, int(2)),
                        var("phi", names)?,
                        int(0),
                        "t",
                        names,
                    )?,
                ],
                span,
            )?,
        ),
        Rxx => {
            let mut body = items(
                [u_h("a", names)?, u_h("b", names)?, cx("a", "b", names)?],
                span,
            )?;
            body.try_reserve(5)
                .map_err(|_| super::FromIrError::AllocationFailed { span })?;
            push_rz(
                &mut body,
                |names| var("theta", names),
                "b",
                convention,
                names,
            )?;
            body.extend([cx("a", "b", names)?, u_h("a", names)?, u_h("b", names)?]);
            (&["theta"], &["a", "b"], body)
        }
        Ryy => {
            let mut body = items(
                [
                    u_rx(pi_div(2), "a", names)?,
                    u_rx(pi_div(2), "b", names)?,
                    cx("a", "b", names)?,
                ],
                span,
            )?;
            body.try_reserve(5)
                .map_err(|_| super::FromIrError::AllocationFailed { span })?;
            push_rz(
                &mut body,
                |names| var("theta", names),
                "b",
                convention,
                names,
            )?;
            body.extend([
                cx("a", "b", names)?,
                u_rx(neg(pi_div(2)), "a", names)?,
                u_rx(neg(pi_div(2)), "b", names)?,
            ]);
            (&["theta"], &["a", "b"], body)
        }
        Rzz => {
            let mut body = items([cx("a", "b", names)?], span)?;
            body.try_reserve(3)
                .map_err(|_| super::FromIrError::AllocationFailed { span })?;
            push_rz(
                &mut body,
                |names| var("theta", names),
                "b",
                convention,
                names,
            )?;
            body.push(cx("a", "b", names)?);
            (&["theta"], &["a", "b"], body)
        }
        Ccx => {
            let mut body = reserved(15, span)?;
            push_ccx(&mut body, "a", "b", "c", names)?;
            (&[], &["a", "b", "c"], body)
        }
        Cswap => {
            let mut body = reserved(17, span)?;
            body.push(cx("c", "b", names)?);
            push_ccx(&mut body, "a", "b", "c", names)?;
            body.push(cx("c", "b", names)?);
            (&[], &["a", "b", "c"], body)
        }
        _ => return Ok(None),
    };

    Ok(Some(GateDecl {
        name: names.id(gate.canonical_name())?,
        params: names.list(params)?,
        has_param_parens: !params.is_empty(),
        qubits: names.list(qubits)?,
        body,
        span: DUMMY,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{ConversionLimitKind, FromIrError};

    #[test]
    fn synthesized_names_charge_every_occurrence() {
        // rz(phi) a, two U targets a, and two copies of phi.
        for (convention, cost) in [
            (UGateConvention::Qiskit, 14),
            (UGateConvention::SpecSu2, 10),
        ] {
            let synthesize = |work| {
                synthesize_standard_gate(
                    StandardGate::Rz,
                    convention,
                    &mut Budget::new(ConversionLimitKind::Work, work),
                    DUMMY,
                )
            };
            assert!(synthesize(cost).unwrap().is_some());
            assert!(matches!(
                synthesize(cost - 1),
                Err(FromIrError::ResourceLimit {
                    kind: ConversionLimitKind::Work,
                    ..
                })
            ));
        }
    }
}
