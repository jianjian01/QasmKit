//! Shared static power classification for capabilities, verification, and inlining.

use crate::{ExprNode, IrProgram, Param, UnaryOp};

/// Largest magnitude where IEEE-754 `f64` represents every integer exactly (`2^53`).
const MAX_EXACT_F64_INT: f64 = (1u64 << 53) as f64;

/// Classification of a `Modifier::Pow` exponent without lossy float-to-int casts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum PowerClass {
    /// Exact integer representable in `i64` (including `i64::MIN`).
    BoundedInteger(i64),
    /// Exact mathematical integer outside exact host integer bounds
    /// (for example, `1e300`, `|f64| > 2^53`, `UnsignedInt > i64::MAX`, or `-i64::MIN`).
    LargeInteger,
    /// Finite static real that is not an integer (for example, `0.5` or `pi`).
    NonInteger,
    /// Non-literal expression (runtime variables, formal gate params, or compound arithmetic).
    Dynamic,
    /// Non-finite constant (`NaN` or `±inf`).
    Invalid,
}

impl PowerClass {
    /// Returns `true` when the exponent is a bounded static integer that does not
    /// require `IrCapabilities::GENERAL_POWER`.
    pub(crate) const fn is_bounded_integer(self) -> bool {
        matches!(self, Self::BoundedInteger(_))
    }

    /// Splits a bounded integer exponent into `(invert, magnitude)` without overflowing
    /// on `i64::MIN`.
    pub(crate) const fn bounded_repetition(self) -> Option<(bool, u64)> {
        match self {
            Self::BoundedInteger(n) => Some((n < 0, n.unsigned_abs())),
            _ => None,
        }
    }
}

pub(crate) fn classify_float(x: f64) -> PowerClass {
    if !x.is_finite() {
        PowerClass::Invalid
    } else if x.fract() != 0.0 {
        PowerClass::NonInteger
    } else if x.abs() <= MAX_EXACT_F64_INT {
        // Guaranteed finite, integral, and strictly inside `[-2^53, 2^53] ⊂ (i64::MIN, i64::MAX)`.
        PowerClass::BoundedInteger(x as i64)
    } else {
        PowerClass::LargeInteger
    }
}

/// Classifies an expression handle rooted in `exprs` iteratively without recursion.
pub(crate) fn classify_expr_slice(exprs: &[ExprNode], mut id: crate::ExprId) -> PowerClass {
    let mut neg_count: usize = 0;
    let limit = exprs.len();
    let mut steps = 0usize;
    loop {
        let Some(node) = exprs.get(id.index()) else {
            return PowerClass::Invalid;
        };
        match node {
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => {
                if steps >= limit {
                    return PowerClass::Invalid;
                }
                steps += 1;
                neg_count += 1;
                id = *operand;
            }
            ExprNode::Float(x, _) => {
                return classify_float(if neg_count % 2 == 1 { -*x } else { *x });
            }
            ExprNode::Int(n, _) => {
                return if neg_count == 0 {
                    PowerClass::BoundedInteger(*n)
                } else if *n == i64::MIN {
                    // Negating `i64::MIN` exceeds signed 64-bit range.
                    PowerClass::LargeInteger
                } else if neg_count % 2 == 1 {
                    PowerClass::BoundedInteger(-*n)
                } else {
                    PowerClass::BoundedInteger(*n)
                };
            }
            ExprNode::UnsignedInt(u, _) => {
                let Ok(mag) = u.as_str().parse::<u64>() else {
                    return PowerClass::LargeInteger;
                };
                return if neg_count.is_multiple_of(2) {
                    match i64::try_from(mag) {
                        Ok(v) => PowerClass::BoundedInteger(v),
                        Err(_) => PowerClass::LargeInteger,
                    }
                } else if mag == i64::MIN.unsigned_abs() {
                    PowerClass::BoundedInteger(i64::MIN)
                } else {
                    match i64::try_from(mag) {
                        Ok(v) => PowerClass::BoundedInteger(-v),
                        Err(_) => PowerClass::LargeInteger,
                    }
                };
            }
            ExprNode::Pi(_) => return PowerClass::NonInteger,
            _ => return PowerClass::Dynamic,
        }
    }
}

/// Classifies a `Modifier::Pow` exponent iteratively without recursion.
pub(crate) fn classify_power(p: &IrProgram, power: Param) -> PowerClass {
    match power {
        Param::Float(x) => classify_float(x),
        Param::Expr(id) => classify_expr_slice(&p.exprs, id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExprId, ExprNode, IrProgram};
    use qasmkit_common::{Span, UnsignedInt};

    const S: Span = Span::DUMMY;

    #[test]
    fn float_boundaries_and_special_values() {
        let p = IrProgram::default();
        assert_eq!(
            classify_power(&p, Param::Float(0.0)),
            PowerClass::BoundedInteger(0)
        );
        assert_eq!(
            classify_power(&p, Param::Float(-0.0)),
            PowerClass::BoundedInteger(0)
        );
        assert_eq!(
            classify_power(&p, Param::Float(MAX_EXACT_F64_INT)),
            PowerClass::BoundedInteger(1i64 << 53)
        );
        assert_eq!(
            classify_power(&p, Param::Float(-MAX_EXACT_F64_INT)),
            PowerClass::BoundedInteger(-(1i64 << 53))
        );
        assert_eq!(
            classify_power(&p, Param::Float(MAX_EXACT_F64_INT + 2.0)),
            PowerClass::LargeInteger
        );
        assert_eq!(
            classify_power(&p, Param::Float(1e300)),
            PowerClass::LargeInteger
        );
        assert_eq!(
            classify_power(&p, Param::Float(0.5)),
            PowerClass::NonInteger
        );
        assert_eq!(
            classify_power(&p, Param::Float(f64::NAN)),
            PowerClass::Invalid
        );
        assert_eq!(
            classify_power(&p, Param::Float(f64::INFINITY)),
            PowerClass::Invalid
        );
    }

    #[test]
    fn signed_unsigned_and_negated_integer_literals() {
        let huge = UnsignedInt::from_decimal_str(&format!("1{}", "0".repeat(500))).unwrap();
        let i64_max_plus_one =
            UnsignedInt::from_decimal_str(&(i64::MAX as u64 + 1).to_string()).unwrap();
        let p = IrProgram {
            exprs: vec![
                ExprNode::Int(2, S),
                ExprNode::Unary {
                    op: UnaryOp::Neg,
                    operand: ExprId::new(0),
                    span: S,
                },
                ExprNode::Int(i64::MIN, S),
                ExprNode::Unary {
                    op: UnaryOp::Neg,
                    operand: ExprId::new(2),
                    span: S,
                },
                ExprNode::UnsignedInt(huge, S),
                ExprNode::UnsignedInt(i64_max_plus_one, S),
                ExprNode::UnsignedInt(UnsignedInt::from(i64::MAX as u64), S),
                ExprNode::Pi(S),
            ],
            ..Default::default()
        };

        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(1))),
            PowerClass::BoundedInteger(-2)
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(1))).bounded_repetition(),
            Some((true, 2))
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(2))),
            PowerClass::BoundedInteger(i64::MIN)
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(2))).bounded_repetition(),
            Some((true, 1u64 << 63))
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(3))),
            PowerClass::LargeInteger
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(4))),
            PowerClass::LargeInteger
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(5))),
            PowerClass::LargeInteger
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(6))),
            PowerClass::BoundedInteger(i64::MAX)
        );
        assert_eq!(
            classify_power(&p, Param::Expr(ExprId::new(7))),
            PowerClass::NonInteger
        );
    }
}
