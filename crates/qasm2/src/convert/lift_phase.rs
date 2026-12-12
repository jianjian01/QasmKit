//! Iterative same-scope global phase accumulation and symbolic/numeric cancellation.
//!
//! Each scope (entry block, `Op::If` `then_block`, or `GateDef` body) maintains an
//! independent [`PhaseScope`] so phases never cancel across classical branch or
//! gate boundaries.

use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, PI, TAU};

use qasmkit_common::Span;
use qasmkit_ir::{BinaryOp, ExprId, ExprNode, Param, StandardGate, UnaryOp, VerifiedIr};

use super::lift::{FromIrError, LiftResult};
use super::reduce_phase;
use super::{Budget, ConversionLimitKind, UGateConvention};

const PHASE_TOL: f64 = 1e-12;

/// Residual phase of a single scope represented as `constant + sum_k coeff_k * term_k`.
#[derive(Default)]
pub(super) struct PhaseScope {
    constant: f64,
    terms: HashMap<String, f64>,
    first_span: Option<Span>,
}

/// Residual phase left in the caller's scope when emitting a [`StandardGate`]
/// under [`UGateConvention::SpecSu2`].
pub(super) enum ResidualSpec {
    Zero,
    Fixed(f64),
    Linear(&'static [(usize, f64)]),
}

/// Returns the residual global phase needed to match exact `StandardGate` semantics
/// after emitting its OpenQASM 2.0 representation under `convention`.
pub(super) fn standard_gate_residual_phase(
    gate: StandardGate,
    convention: UGateConvention,
) -> ResidualSpec {
    use ResidualSpec::*;
    use StandardGate::*;
    if convention == UGateConvention::Qiskit {
        // Every synthesized StandardGate (and primitive U/CX) is exact under Qiskit U.
        return Zero;
    }
    match gate {
        U => Linear(&[(1, 0.5), (2, 0.5)]),
        P => Linear(&[(0, 0.5)]),
        X | Y | Z | H => Fixed(FRAC_PI_2),
        S | Sx | Ch => Fixed(FRAC_PI_4),
        Sdg => Fixed(-FRAC_PI_4),
        T => Fixed(FRAC_PI_8),
        Tdg => Fixed(-FRAC_PI_8),
        Sxdg => Fixed(3.0 * FRAC_PI_4),
        Cz => Fixed(PI),
        Ccx | Cswap | Csx => Fixed(9.0 * FRAC_PI_8),
        Cp => Linear(&[(0, 0.25)]),
        Cu => Linear(&[(1, 0.25), (2, 0.25), (3, 0.5)]),
        // SU(2^k) gates have zero phase deficit under SpecSu2.
        GPhase | Id | Rx | Ry | Rz | Cx | Cy | Swap | Crx | Cry | Crz | Rxx | Ryy | Rzz => Zero,
        _ => Zero,
    }
}

fn debit_lift(budget: &mut Budget, n: usize, span: Span) -> LiftResult<()> {
    budget.left = budget
        .left
        .checked_sub(n)
        .ok_or(FromIrError::ResourceLimit {
            kind: budget.kind,
            limit: budget.limit,
            span,
        })?;
    Ok(())
}

impl PhaseScope {
    pub(super) fn add_fixed(&mut self, value: f64, span: Span) -> LiftResult<()> {
        if !value.is_finite() {
            return Err(FromIrError::NonFiniteConstant { span });
        }
        if value != 0.0 && self.first_span.is_none() {
            self.first_span = Some(span);
        }
        self.constant = reduce_phase(self.constant + reduce_phase(value));
        Ok(())
    }

    pub(super) fn add_scaled_param(
        &mut self,
        ir: &VerifiedIr,
        scale: f64,
        param: Param,
        span: Span,
        work: &mut Budget,
    ) -> LiftResult<()> {
        if scale == 0.0 {
            return Ok(());
        }
        if !scale.is_finite() {
            return Err(FromIrError::NonFiniteConstant { span });
        }
        if self.first_span.is_none() {
            self.first_span = Some(span);
        }
        match param {
            Param::Float(x) => {
                if !x.is_finite() {
                    return Err(FromIrError::NonFiniteConstant { span });
                }
                self.add_fixed(scale * x, span)
            }
            Param::Expr(root) => {
                // Evaluate closed expressions in their original order. For a
                // formal argument, keep sums and products intact: distributing
                // across a rounded addition can falsely prove cancellation.
                if let Some(value) = eval_const_expr(ir, root, work, span, None)? {
                    return self.add_fixed(scale * value, span);
                }
                let mut id = root;
                let mut coeff = scale;
                loop {
                    debit_lift(work, 1, span)?;
                    match ir.expr(id) {
                        Some(ExprNode::Unary {
                            op: UnaryOp::Neg,
                            operand,
                            ..
                        }) => {
                            coeff = -coeff;
                            id = *operand;
                        }
                        Some(ExprNode::Binary {
                            op: BinaryOp::Mul,
                            lhs,
                            rhs,
                            ..
                        }) => {
                            // Only strip the exact binary scale factors used
                            // by the source convention and recognition recipes.
                            let factor = |id| match ir.expr(id) {
                                Some(ExprNode::Float(x, _))
                                    if matches!(x.abs(), 0.5 | 0.25 | 1.0) =>
                                {
                                    Some(*x)
                                }
                                _ => None,
                            };
                            let Some((k, arg)) = factor(*lhs)
                                .map(|k| (k, *rhs))
                                .or_else(|| factor(*rhs).map(|k| (k, *lhs)))
                            else {
                                break;
                            };
                            if (coeff * k).abs() < 0.25 {
                                break;
                            }
                            coeff *= k;
                            id = arg;
                        }
                        _ => break,
                    }
                }
                self.add_term(ir, id, coeff, work, span)
            }
        }
    }

    fn add_term(
        &mut self,
        ir: &VerifiedIr,
        id: ExprId,
        coeff: f64,
        work: &mut Budget,
        span: Span,
    ) -> LiftResult<()> {
        let key = canonical_expr_key(ir, id, work, span)?;
        if let Some(entry) = self.terms.get_mut(&key) {
            *entry += coeff;
        } else {
            self.terms
                .try_reserve(1)
                .map_err(|_| FromIrError::AllocationFailed { span })?;
            self.terms.insert(key, coeff);
        }
        Ok(())
    }

    /// Returns `None` when the scope's residual phase cancels identically to `0 (mod 2*pi)`,
    /// or `Some(first_span)` when a non-zero global phase remains.
    pub(super) fn residual_span(&self) -> Option<Span> {
        let has_symbolic = self.terms.values().any(|&c| c != 0.0);
        let rem = self.constant.rem_euclid(TAU);
        let const_nonzero = !self.constant.is_finite() || rem.min(TAU - rem) > PHASE_TOL;
        if has_symbolic || const_nonzero {
            Some(self.first_span.unwrap_or(Span::DUMMY))
        } else {
            None
        }
    }
}

/// Iteratively evaluates a closed real constant subexpression (`GateParam`/`Var`/`Clbit` -> `Ok(None)`).
pub(super) fn eval_const_expr(
    ir: &VerifiedIr,
    root: ExprId,
    work: &mut Budget,
    span: Span,
    mut integers: Option<&mut HashMap<ExprId, ExprNode>>,
) -> LiftResult<Option<f64>> {
    use super::lift::push;
    let mut stack = Vec::new();
    let mut values: Vec<Option<ExprNode>> = Vec::new();
    push(&mut stack, (root, false), span)?;
    while let Some((id, visited)) = stack.pop() {
        debit_lift(work, 1, span)?;
        let node = ir.expr(id).ok_or(FromIrError::InternalInvariant {
            detail: "missing constant node",
            span,
        })?;
        let span = node.span();
        let children = match node {
            ExprNode::Unary { operand, .. } => std::slice::from_ref(operand),
            ExprNode::Binary { lhs, rhs, .. } => &[*lhs, *rhs][..],
            ExprNode::MathCall { args, .. } => args.as_slice(),
            _ => &[],
        };
        if !visited && !children.is_empty() {
            push(&mut stack, (id, true), span)?;
            for &child in children.iter().rev() {
                push(&mut stack, (child, false), span)?;
            }
            continue;
        }
        let mut args = [None; 2];
        let start =
            values
                .len()
                .checked_sub(children.len())
                .ok_or(FromIrError::InternalInvariant {
                    detail: "missing constant operands",
                    span,
                })?;
        let args = args
            .get_mut(..children.len())
            .ok_or(FromIrError::UnsupportedFeature {
                feature: "math_func",
                span,
            })?;
        for (arg, value) in args.iter_mut().zip(&values[start..]) {
            *arg = value.as_ref();
            if let Some(ExprNode::UnsignedInt(n, _)) = arg {
                debit_lift(work, n.as_str().len(), span)?;
            }
        }
        if let ExprNode::UnsignedInt(n, _) = node {
            debit_lift(work, n.as_str().len(), span)?;
        }
        let value = node.fold_numeric(args).map_err(|e| {
            if e.code == "IR001" {
                FromIrError::AllocationFailed { span }
            } else {
                FromIrError::NonFiniteConstant { span }
            }
        })?;
        values.truncate(start);
        if visited
            && let Some(map) = integers.as_deref_mut()
            && let Some(v) = &value
        {
            let literal = match v {
                ExprNode::Int(n, _) => Some(ExprNode::Int(*n, span)),
                ExprNode::UnsignedInt(n, _) => {
                    debit_lift(work, n.as_str().len(), span)?;
                    Some(ExprNode::UnsignedInt(
                        n.try_clone()
                            .map_err(|_| FromIrError::AllocationFailed { span })?,
                        span,
                    ))
                }
                _ => None,
            };
            if let Some(literal) = literal {
                map.try_reserve(1)
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                map.insert(id, literal);
            }
        }
        push(&mut values, value, span)?;
    }
    let angle = match values.pop().flatten() {
        Some(ExprNode::Int(n, _)) => n as f64,
        Some(ExprNode::UnsignedInt(n, _)) => n
            .as_str()
            .parse()
            .map_err(|_| FromIrError::NonFiniteConstant { span })?,
        Some(ExprNode::Float(x, _)) => x,
        _ => return Ok(None),
    };
    if !angle.is_finite() {
        return Err(FromIrError::NonFiniteConstant { span });
    }
    Ok(Some(angle))
}

/// Builds a canonical string key for an atomic symbolic expression iteratively.
fn canonical_expr_key(
    ir: &VerifiedIr,
    root: ExprId,
    work: &mut Budget,
    span: Span,
) -> LiftResult<String> {
    use std::fmt::Write as _;

    enum Item {
        Expr(ExprId),
        Text(&'static str),
    }

    let mut out = String::new();
    let mut stack = Vec::new();
    stack
        .try_reserve(1)
        .map_err(|_| FromIrError::AllocationFailed { span })?;
    stack.push(Item::Expr(root));

    while let Some(item) = stack.pop() {
        debit_lift(work, 1, span)?;
        match item {
            Item::Text(s) => {
                out.try_reserve(s.len())
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                out.push_str(s);
            }
            Item::Expr(id) => {
                let Some(node) = ir.expr(id) else {
                    return Err(FromIrError::InternalInvariant {
                        detail: "missing expression node during canonicalization",
                        span,
                    });
                };
                out.try_reserve(64)
                    .map_err(|_| FromIrError::AllocationFailed { span })?;
                match node {
                    ExprNode::GateParam(p, _) => {
                        let _ = write!(out, "p{}", p.as_u32());
                    }
                    ExprNode::Float(x, _) => {
                        let norm = if *x == 0.0 { 0.0 } else { *x };
                        let _ = write!(out, "f{:x}", norm.to_bits());
                    }
                    ExprNode::Int(n, _) => {
                        let _ = write!(out, "i{n}");
                    }
                    ExprNode::UnsignedInt(u, s) => {
                        debit_lift(work, u.as_str().len(), *s)?;
                        out.try_reserve(u.as_str().len().saturating_add(1))
                            .map_err(|_| FromIrError::AllocationFailed { span: *s })?;
                        let _ = write!(out, "u{}", u.as_str());
                    }
                    ExprNode::Pi(_) => out.push_str("pi"),
                    ExprNode::Unary { op, operand, .. } => {
                        let _ = write!(out, "({op:?} ");
                        stack
                            .try_reserve(2)
                            .map_err(|_| FromIrError::AllocationFailed { span })?;
                        stack.push(Item::Text(")"));
                        stack.push(Item::Expr(*operand));
                    }
                    ExprNode::Binary { op, lhs, rhs, .. } => {
                        let _ = write!(out, "({op:?} ");
                        stack
                            .try_reserve(4)
                            .map_err(|_| FromIrError::AllocationFailed { span })?;
                        stack.push(Item::Text(")"));
                        stack.push(Item::Expr(*rhs));
                        stack.push(Item::Text(" "));
                        stack.push(Item::Expr(*lhs));
                    }
                    ExprNode::MathCall { func, args, .. } => {
                        let _ = write!(out, "({func:?}");
                        stack
                            .try_reserve(args.len().saturating_mul(2) + 1)
                            .map_err(|_| FromIrError::AllocationFailed { span })?;
                        stack.push(Item::Text(")"));
                        for &arg in args.iter().rev() {
                            stack.push(Item::Expr(arg));
                            stack.push(Item::Text(" "));
                        }
                    }
                    other => {
                        let _ = write!(out, "{other:?}");
                    }
                }
            }
        }
        if out.len() > work.limit {
            return Err(FromIrError::ResourceLimit {
                kind: ConversionLimitKind::Work,
                limit: work.limit,
                span,
            });
        }
    }
    Ok(out)
}
