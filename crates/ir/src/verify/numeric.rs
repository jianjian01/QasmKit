//! Single-node arithmetic shared by verification and expression consumers.
use super::*;
use qasmkit_common::UnsignedInt;

#[derive(Clone, Copy)]
pub(super) enum Number<'a> {
    Int(i64),
    UInt(u128),
    Wide(&'a UnsignedInt),
    Real(f64),
}

impl<'a> Number<'a> {
    fn literal(node: &'a ExprNode) -> Option<Self> {
        Some(match node {
            ExprNode::Int(x, _) => Self::Int(*x),
            ExprNode::UnsignedInt(x, _) => x.to_u128().map_or(Self::Wide(x), Self::UInt),
            ExprNode::Float(x, _) => Self::Real(*x),
            ExprNode::Pi(_) => Self::Real(std::f64::consts::PI),
            _ => return None,
        })
    }

    pub(super) fn real(self, allow_non_finite: bool) -> Option<f64> {
        let x = match self {
            Self::Int(x) => x as f64,
            Self::UInt(x) => x as f64,
            Self::Wide(x) => x.as_str().parse().ok()?,
            Self::Real(x) => x,
        };
        (allow_non_finite || x.is_finite()).then_some(x)
    }

    /// Compare integral operands without rounding either side to a float.
    pub(super) fn compare(self, rhs: Self, allow: bool) -> Option<std::cmp::Ordering> {
        use Number::*;
        use std::cmp::Ordering::*;
        Some(match (self, rhs) {
            (Real(_), _) | (_, Real(_)) => return self.real(allow)?.partial_cmp(&rhs.real(allow)?),
            (Int(x), Int(y)) => x.cmp(&y),
            (UInt(x), UInt(y)) => x.cmp(&y),
            (Int(x), UInt(y)) => u128::try_from(x).map_or(Less, |x| x.cmp(&y)),
            (UInt(x), Int(y)) => u128::try_from(y).map_or(Greater, |y| x.cmp(&y)),
            (Wide(x), Wide(y)) => x.cmp(y),
            (Wide(_), _) => Greater,
            (_, Wide(_)) => Less,
        })
    }

    fn binary(self, op: BinaryOp, rhs: Self, allow: bool) -> Option<Self> {
        use BinaryOp::*;
        use Number::*;
        Some(match (self, rhs) {
            (Int(x), y) if matches!(op, Shl | Shr) => {
                let count = match y {
                    Int(n) => u32::try_from(n).ok()?,
                    UInt(n) => u32::try_from(n).ok()?,
                    _ => return None,
                };
                if count >= 64 {
                    return None;
                }
                Int(if op == Shl {
                    // `i64::checked_shl` only validates the shift count. Use
                    // the wider type to reject values that lose significant
                    // bits instead of silently wrapping.
                    let shifted = i128::from(x).checked_shl(count)?;
                    i64::try_from(shifted).ok()?
                } else {
                    x.checked_shr(count)?
                })
            }
            (Int(x), Int(y)) => Int(match op {
                Add => x.checked_add(y)?,
                Sub => x.checked_sub(y)?,
                Mul => x.checked_mul(y)?,
                Div => x.checked_div(y)?,
                Rem => x.checked_rem(y)?,
                Pow => x.checked_pow(y.try_into().ok()?)?,
                BitAnd => x & y,
                BitOr => x | y,
                BitXor => x ^ y,
                _ => return None,
            }),
            (UInt(x), UInt(y)) => UInt(match op {
                Add => x.checked_add(y)?,
                Sub => x.checked_sub(y)?,
                Mul => x.checked_mul(y)?,
                Div => x.checked_div(y)?,
                Rem => x.checked_rem(y)?,
                Pow => x.checked_pow(y.try_into().ok()?)?,
                BitAnd => x & y,
                BitOr => x | y,
                BitXor => x ^ y,
                _ => return None,
            }),
            (Real(_), _) | (_, Real(_)) => {
                let (x, y) = (self.real(allow)?, rhs.real(allow)?);
                Real(match op {
                    Add => x + y,
                    Sub => x - y,
                    Mul => x * y,
                    Div => x / y,
                    Rem => x % y,
                    Pow => x.powf(y),
                    _ => return None,
                })
            }
            _ => return None,
        })
    }

    fn math(self, func: MathFunc, allow: bool) -> Option<Self> {
        use MathFunc::*;
        use Number::*;
        match (func, self) {
            (Abs, Int(x)) => return x.checked_abs().map(Int),
            (Abs, UInt(_) | Wide(_)) => return Some(self),
            (Popcount, UInt(x)) => return Some(Int(x.count_ones().into())),
            (Popcount, Wide(x)) => return wide_popcount(x).map(Int),
            _ => {}
        }
        let x = self.real(allow)?;
        Some(Real(match func {
            Sin => x.sin(),
            Cos => x.cos(),
            Tan => x.tan(),
            Exp => x.exp(),
            Ln => x.ln(),
            Sqrt => x.sqrt(),
            ArcSin => x.asin(),
            ArcCos => x.acos(),
            ArcTan => x.atan(),
            Abs => x.abs(),
            Ceiling => x.ceil(),
            Floor => x.floor(),
            Mod | Popcount => return None,
        }))
    }
}

// Convert decimal chunks to base 2^32. Bound quadratic work and stack use.
fn wide_popcount(x: &UnsignedInt) -> Option<i64> {
    let digits = x.as_str().as_bytes();
    if digits.len() > 4096 {
        return None;
    }
    let mut limbs = [0u32; 428];
    let mut len = 0;
    for chunk in digits.chunks(9) {
        let scale = 10u64.pow(chunk.len() as u32);
        let mut carry = chunk.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
        for limb in &mut limbs[..len] {
            carry += u64::from(*limb) * scale;
            *limb = carry as u32;
            carry >>= 32;
        }
        if carry != 0 {
            *limbs.get_mut(len)? = carry as u32;
            len += 1;
        }
    }
    Some(limbs[..len].iter().map(|n| i64::from(n.count_ones())).sum())
}

pub(super) fn fold<'a>(
    node: &'a ExprNode,
    args: &[Option<Number<'a>>],
    allow: bool,
) -> Result<Option<Number<'a>>, IrError> {
    use Number::*;
    let error = || {
        IrError::new(
            "IR017",
            node.span(),
            "invalid, non-finite or unsupported constant arithmetic",
        )
    };
    if args.len() != node.child_count() {
        return Err(error());
    }
    if args.iter().any(Option::is_none) {
        return Ok(None);
    }
    let value = match (node, args) {
        (
            ExprNode::Unary {
                op: UnaryOp::Neg, ..
            },
            [Some(Int(n))],
        ) => n.checked_neg().map(Int),
        (
            ExprNode::Unary {
                op: UnaryOp::Neg, ..
            },
            [Some(Real(x))],
        ) => Some(Real(-x)),
        (
            ExprNode::Unary {
                op: UnaryOp::BitNot,
                ..
            },
            [Some(Int(n))],
        ) => Some(Int(!n)),
        (ExprNode::Binary { op, .. }, [Some(x), Some(y)]) => x.binary(*op, *y, allow),
        (
            ExprNode::MathCall {
                func: MathFunc::Mod,
                ..
            },
            [Some(x), Some(y)],
        ) => {
            // `mod` follows Euclidean remainder for real operands, matching
            // the OpenQASM 3 frontend. Keep integer `%` truncating.
            if matches!(x, Real(_)) || matches!(y, Real(_)) {
                match (x.real(allow), y.real(allow)) {
                    (Some(left), Some(right)) if right != 0.0 => Some(Real(left.rem_euclid(right))),
                    _ => None,
                }
            } else {
                x.binary(BinaryOp::Rem, *y, allow)
            }
        }
        (ExprNode::MathCall { func, .. }, [Some(x)]) => x.math(*func, allow),
        (_, []) => {
            let Some(value) = Number::literal(node) else {
                return Ok(None);
            };
            Some(value)
        }
        _ => None,
    }
    .ok_or_else(error)?;
    if !allow && matches!(value, Real(x) if !x.is_finite()) {
        return Err(error());
    }
    Ok(Some(value))
}

impl ExprNode {
    /// Fold one numeric node from its already folded children, in source order.
    /// Dynamic operands are represented by `None` and propagate to the result.
    /// Returns a literal at this node's span or an error for non-finite results,
    /// invalid arithmetic or unsupported widths. Unsigned arithmetic is checked
    /// within u128, with wider literals supported for promotion and absolute
    /// value, and up to 4096 decimal digits supported for population count.
    pub fn fold_numeric(&self, args: &[Option<&ExprNode>]) -> Result<Option<ExprNode>, IrError> {
        let span = self.span();
        let mut values = [None; 2];
        let inputs = values
            .get_mut(..args.len())
            .ok_or_else(|| IrError::new("IR017", span, "invalid numeric arity"))?;
        for (value, arg) in inputs.iter_mut().zip(args) {
            if let Some(node) = arg {
                *value = Some(
                    Number::literal(node)
                        .ok_or_else(|| IrError::new("IR017", span, "expected numeric literal"))?,
                );
            }
        }
        let Some(value) = fold(self, inputs, false)? else {
            return Ok(None);
        };
        Ok(Some(match value {
            Number::Int(x) => Self::Int(x, span),
            Number::UInt(x) => Self::UnsignedInt(x.into(), span),
            Number::Wide(x) => Self::UnsignedInt(
                x.try_clone()
                    .map_err(|_| IrError::new("IR001", span, "cannot copy integer"))?,
                span,
            ),
            Number::Real(x) => Self::Float(x, span),
        }))
    }
}
