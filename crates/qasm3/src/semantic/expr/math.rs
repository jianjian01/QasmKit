//! Complex, register, angle, and built-in classical operations.
use super::conversion::{angle, bit_pattern, convert, from_pattern, mask};
use super::{Evaluated, Value, binary, finite};
use std::f64::consts::TAU;

pub(super) fn complex(width: Option<usize>, value: Option<(f64, f64)>) -> Evaluated {
    if !matches!(width, None | Some(32 | 64)) {
        return Err("unsupported complex precision");
    }
    let value = match value {
        Some((r, i)) => {
            if !r.is_finite() || !i.is_finite() {
                return Err("non-finite complex constant");
            }
            if width == Some(32) {
                let (r32, i32) = (r as f32, i as f32);
                if !r32.is_finite() || !i32.is_finite() {
                    return Err("complex[float[32]] overflow");
                }
                Some((f64::from(r32), f64::from(i32)))
            } else {
                Some((r, i))
            }
        }
        None => None,
    };
    Ok(Value::Complex { width, value })
}

type ComplexParts = (Option<usize>, bool, Option<(f64, f64)>);

fn as_complex(value: Value) -> Result<ComplexParts, &'static str> {
    match value {
        Value::Complex { width, value } => Ok((width, true, value)),
        Value::Real(n) => Ok((Some(64), false, n.map(|x| (x, 0.0)))),
        Value::Float32(n) => Ok((Some(32), false, n.map(|x| (f64::from(x), 0.0)))),
        other => match other.promoted() {
            Value::Int(n) => Ok((None, false, n.map(|x| (x as f64, 0.0)))),
            _ => Err("incompatible complex operand"),
        },
    }
}

pub(super) fn complex_binary(op: &str, left: Value, right: Value) -> Evaluated {
    let (w1, is_c1, v1) = as_complex(left)?;
    let (w2, is_c2, v2) = as_complex(right)?;
    let eff = |w: Option<usize>, is_c: bool| match (w, is_c) {
        (Some(n), _) => Some(n),
        (None, true) => Some(64),
        (None, false) => None,
    };
    let width = match (w1, is_c1, w2, is_c2) {
        (None, true, Some(32) | None, _) | (Some(32) | None, _, None, true) => None,
        _ => match (eff(w1, is_c1), eff(w2, is_c2)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        },
    };
    match op {
        "==" | "!=" => Ok(Value::Bool(
            v1.zip(v2)
                .map(|(a, b)| if op == "==" { a == b } else { a != b }),
        )),
        "+" | "-" | "*" | "/" | "**" => {
            if op == "/" && v2 == Some((0.0, 0.0)) {
                return Err("division by zero");
            }
            let res = match (v1, v2) {
                (Some((ar, ai)), Some((br, bi))) => Some(match op {
                    "+" => (ar + br, ai + bi),
                    "-" => (ar - br, ai - bi),
                    "*" => (ar * br - ai * bi, ar * bi + ai * br),
                    "/" => {
                        if br == 0.0 && bi == 0.0 {
                            return Err("division by zero");
                        }
                        if br.abs() >= bi.abs() {
                            let r = bi / br;
                            let d = br + bi * r;
                            if d == 0.0 || !d.is_finite() {
                                return Err("complex division overflow or division by zero");
                            }
                            ((ar + ai * r) / d, (ai - ar * r) / d)
                        } else {
                            let r = br / bi;
                            let d = bi + br * r;
                            if d == 0.0 || !d.is_finite() {
                                return Err("complex division overflow or division by zero");
                            }
                            ((ar * r + ai) / d, (ai * r - ar) / d)
                        }
                    }
                    "**" => {
                        if ar == 0.0 && ai == 0.0 {
                            if bi == 0.0 && br == 0.0 {
                                (1.0, 0.0)
                            } else if bi == 0.0 && br > 0.0 {
                                (0.0, 0.0)
                            } else {
                                return Err("complex zero power with non-positive exponent");
                            }
                        } else {
                            let ln_r = ar.hypot(ai).ln();
                            let arg = ai.atan2(ar);
                            let lr = ln_r * br - arg * bi;
                            let li = ln_r * bi + arg * br;
                            let mag = lr.exp();
                            (mag * li.cos(), mag * li.sin())
                        }
                    }
                    _ => unreachable!(),
                }),
                _ => None,
            };
            complex(width, res)
        }
        _ => Err("unsupported complex operation"),
    }
}

fn bit_value(value: Value) -> Option<(usize, bool, Option<u128>)> {
    match value {
        Value::Bits { width, scalar } => Some((width, scalar, None)),
        Value::BitString {
            width,
            value,
            scalar,
        } => Some((width, scalar, Some(value))),
        _ => None,
    }
}

fn compare_u128(op: &str, left: Option<u128>, right: Option<u128>) -> Value {
    Value::Bool(left.zip(right).map(|(a, b)| match op {
        "==" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        _ => a >= b,
    }))
}

fn compare_f64(op: &str, left: Option<f64>, right: Option<f64>) -> Value {
    Value::Bool(left.zip(right).map(|(a, b)| match op {
        "==" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        _ => a >= b,
    }))
}

pub(super) fn register_binary(op: &str, left: Value, right: Value, comparison: bool) -> Evaluated {
    use Value::*;
    // Angle operations.
    if matches!(left, Angle { .. }) || matches!(right, Angle { .. }) {
        return angle_binary(op, left, right, comparison);
    }

    // Scalar bit logical operations (&&, ||).
    if matches!(op, "&&" | "||") {
        let to_bool = |v: Value| match v {
            Bool(b) => Some(b),
            Bits { scalar: true, .. } => Some(None),
            BitString {
                scalar: true,
                value,
                ..
            } => Some(Some(value != 0)),
            _ => None,
        };
        if let (Some(a), Some(b)) = (to_bool(left), to_bool(right)) {
            return Ok(Bool(a.zip(b).map(
                |(x, y)| {
                    if op == "&&" { x && y } else { x || y }
                },
            )));
        }
        return Err("logical operators require bool or scalar bit");
    }

    // Bit / BitString vs Bit / BitString.
    if let (Some((lw, ls, lv)), Some((rw, rs, rv))) = (bit_value(left), bit_value(right)) {
        if lw != rw || ls != rs {
            return Err("bit operand width or shape mismatch");
        }
        if comparison {
            return Ok(compare_u128(op, lv, rv));
        }
        if matches!(op, "&" | "|" | "^") {
            let res = lv.zip(rv).map(|(a, b)| match op {
                "&" => a & b,
                "|" => a | b,
                _ => a ^ b,
            });
            return from_pattern(left, res);
        }
        return Err("unsupported bit operation");
    }

    // Bit / BitString shifts.
    if matches!(op, "<<" | ">>")
        && let Some((w, _s, v)) = bit_value(left)
        && let Int(shift) = right.promoted()
    {
        if shift.is_some_and(|n| n < 0 || n >= w as i128) {
            return Err("shift outside declared width");
        }
        let res = v.zip(shift).map(|(bits, n)| {
            if op == "<<" {
                bits.wrapping_shl(n as u32) & mask(w)
            } else {
                bits.wrapping_shr(n as u32)
            }
        });
        return from_pattern(left, res);
    }

    // Bit / BitString comparison with integer.
    if comparison {
        let pair = match (bit_value(left), right.promoted()) {
            (Some((w, _, lv)), Int(rv)) => Some((w, lv, rv, false)),
            _ => match (left.promoted(), bit_value(right)) {
                (Int(lv), Some((w, _, rv))) => Some((w, rv, lv, true)),
                _ => None,
            },
        };
        if let Some((w, bv, iv, swapped)) = pair {
            if let Some(n) = iv {
                let fits = n >= 0 && (w >= 127 || n < (1i128 << w));
                if !fits {
                    return Err("integer outside bit register range");
                }
            }
            let iu = iv.map(|n| n as u128);
            let (a, b) = if swapped { (iu, bv) } else { (bv, iu) };
            return Ok(compare_u128(op, a, b));
        }
    }

    Err("incompatible operands for binary operator")
}

fn angle_binary(op: &str, left: Value, right: Value, comparison: bool) -> Evaluated {
    use Value::*;
    match (left, right) {
        (
            Angle {
                width: w1,
                value: v1,
            },
            Angle {
                width: w2,
                value: v2,
            },
        ) => {
            if comparison {
                return Ok(compare_f64(op, v1, v2));
            }
            let w = match (w1, w2) {
                (Some(a), Some(b)) => Some(a.max(b)),
                _ => None,
            };
            match op {
                "+" => angle(w, v1.zip(v2).map(|(a, b)| a + b)),
                "-" => angle(w, v1.zip(v2).map(|(a, b)| a - b)),
                "/" => {
                    if v2 == Some(0.0) {
                        return Err("division by zero");
                    }
                    let ratio = match (v1, v2) {
                        (Some(a), Some(b)) => {
                            let r = (a / b).trunc();
                            if !r.is_finite() || r < 0.0 || r >= i128::MAX as f64 {
                                return Err("angle division overflow");
                            }
                            Some(r as i128)
                        }
                        _ => None,
                    };
                    Ok(UInt(ratio))
                }
                "&" | "|" | "^" => {
                    let (bw1, p1) = bit_pattern(left)?;
                    let (bw2, p2) = bit_pattern(right)?;
                    if bw1 != bw2 {
                        return Err("angle bitwise operations require matching explicit widths");
                    }
                    let res = p1.zip(p2).map(|(a, b)| match op {
                        "&" => a & b,
                        "|" => a | b,
                        _ => a ^ b,
                    });
                    from_pattern(left, res)
                }
                _ => Err("unsupported angle operation"),
            }
        }
        (Angle { width, value }, Real(r)) => {
            if comparison {
                return Ok(compare_f64(op, value, r));
            }
            match op {
                "+" => angle(width, value.zip(r).map(|(a, b)| a + b)),
                "-" => angle(width, value.zip(r).map(|(a, b)| a - b)),
                "*" => angle(width, value.zip(r).map(|(a, b)| a * b)),
                "/" => {
                    if r == Some(0.0) {
                        return Err("division by zero");
                    }
                    angle(width, value.zip(r).map(|(a, b)| a / b))
                }
                _ => Err("incompatible angle operand"),
            }
        }
        (Real(r), Angle { width, value }) => {
            if comparison {
                return Ok(compare_f64(op, r, value));
            }
            match op {
                "+" => angle(width, r.zip(value).map(|(a, b)| a + b)),
                "-" => angle(width, r.zip(value).map(|(a, b)| a - b)),
                "*" => angle(width, r.zip(value).map(|(a, b)| a * b)),
                "/" => {
                    if value == Some(0.0) {
                        return Err("division by zero");
                    }
                    angle(width, r.zip(value).map(|(a, b)| a / b))
                }
                _ => Err("incompatible angle operand"),
            }
        }
        (Angle { width, value }, Float32(r)) => angle_binary(
            op,
            Angle { width, value },
            Real(r.map(f64::from)),
            comparison,
        ),
        (Float32(r), Angle { width, value }) => angle_binary(
            op,
            Real(r.map(f64::from)),
            Angle { width, value },
            comparison,
        ),
        (Angle { width, value }, other) if matches!(op, "*" | "/" | "<<" | ">>") => {
            let Int(k) = other.promoted() else {
                return Err("incompatible angle operand");
            };
            match op {
                "*" => angle(width, value.zip(k).map(|(a, n)| a * n as f64)),
                "/" => {
                    if k == Some(0) {
                        return Err("division by zero");
                    }
                    angle(width, value.zip(k).map(|(a, n)| a / n as f64))
                }
                "<<" | ">>" => {
                    let (w, pat) = bit_pattern(left)?;
                    if k.is_some_and(|n| n < 0 || n >= w as i128) {
                        return Err("shift outside declared width");
                    }
                    let res = pat.zip(k).map(|(bits, n)| {
                        if op == "<<" {
                            bits.wrapping_shl(n as u32) & mask(w)
                        } else {
                            bits.wrapping_shr(n as u32)
                        }
                    });
                    from_pattern(left, res)
                }
                _ => unreachable!(),
            }
        }
        (other, Angle { width, value }) if op == "*" => {
            let Int(k) = other.promoted() else {
                return Err("incompatible angle operand");
            };
            angle(width, value.zip(k).map(|(a, n)| n as f64 * a))
        }
        _ => Err("incompatible angle operands"),
    }
}

fn as_real(value: Value) -> Result<(bool, Option<f64>), &'static str> {
    match value {
        Value::Float32(v) => Ok((true, v.map(f64::from))),
        Value::Real(v) => Ok((false, v)),
        Value::Angle { value, .. } => Ok((false, value)),
        other => match other.promoted() {
            Value::Int(n) => Ok((false, n.map(|x| x as f64))),
            _ => Err("expected numeric argument"),
        },
    }
}

pub(super) fn builtin(name: &str, a: Value, b: Option<Value>) -> Evaluated {
    if a == Value::Error || b == Some(Value::Error) {
        return Ok(Value::Error);
    }
    match name {
        "sin" | "cos" | "tan" | "arcsin" | "arccos" | "arctan" | "exp" | "log" | "sqrt"
        | "ceiling" | "floor" => {
            if b.is_some() {
                return Err("builtin expects one argument");
            }
            if matches!(name, "exp" | "sqrt")
                && let Value::Complex { width, value } = a
            {
                let res = value.map(|(ar, ai)| match name {
                    "exp" => {
                        let mag = ar.exp();
                        (mag * ai.cos(), mag * ai.sin())
                    }
                    "sqrt" => {
                        let r = ar.hypot(ai);
                        let re = ((r + ar) * 0.5).max(0.0).sqrt();
                        let im_mag = ((r - ar) * 0.5).max(0.0).sqrt();
                        let im = if ai == 0.0 && ar < 0.0 {
                            im_mag
                        } else {
                            im_mag.copysign(ai)
                        };
                        (re, im)
                    }
                    _ => unreachable!(),
                });
                return complex(width, res);
            }
            let (is_f32, val) = as_real(a)?;
            let out = match val {
                Some(x) => {
                    let y = match name {
                        "sin" => x.sin(),
                        "cos" => x.cos(),
                        "tan" => x.tan(),
                        "arcsin" => {
                            if !(-1.0..=1.0).contains(&x) {
                                return Err("arcsin argument outside [-1, 1]");
                            }
                            x.asin()
                        }
                        "arccos" => {
                            if !(-1.0..=1.0).contains(&x) {
                                return Err("arccos argument outside [-1, 1]");
                            }
                            x.acos()
                        }
                        "arctan" => x.atan(),
                        "exp" => x.exp(),
                        "log" => {
                            if x <= 0.0 {
                                return Err("log argument must be positive");
                            }
                            x.ln()
                        }
                        "sqrt" => {
                            if x < 0.0 {
                                return Err("sqrt argument must be non-negative");
                            }
                            x.sqrt()
                        }
                        "ceiling" => x.ceil(),
                        "floor" => x.floor(),
                        _ => unreachable!(),
                    };
                    let Value::Real(Some(y)) = finite(y)? else {
                        unreachable!()
                    };
                    Some(y)
                }
                None => None,
            };
            if is_f32 {
                convert(Value::Float32(None), Value::Real(out), false)
            } else {
                Ok(Value::Real(out))
            }
        }
        "real" | "imag" => {
            if b.is_some() {
                return Err("builtin expects one argument");
            }
            let (width, _, val) = as_complex(a)?;
            let comp = val.map(|(r, i)| if name == "real" { r } else { i });
            if width == Some(32) {
                convert(Value::Float32(None), Value::Real(comp), false)
            } else {
                Ok(Value::Real(comp))
            }
        }
        "popcount" => {
            if b.is_some() {
                return Err("popcount expects one argument");
            }
            match a {
                Value::Bits { .. }
                | Value::BitString { .. }
                | Value::SizedInt { unsigned: true, .. } => {
                    let (_, pat) = bit_pattern(a)?;
                    Ok(Value::UInt(pat.map(|n| i128::from(n.count_ones()))))
                }
                Value::UInt(n) => {
                    let count = n.map(|v| i128::from((v as u128).count_ones()));
                    Ok(Value::UInt(count))
                }
                _ => Err("popcount requires bit register or unsigned integer"),
            }
        }
        "mod" => {
            let Some(rhs) = b else {
                return Err("mod expects two arguments");
            };
            match (a.promoted(), rhs.promoted()) {
                (Value::Int(_), Value::Int(_)) => binary("%", a, rhs),
                (Value::Real(_) | Value::Int(_), Value::Real(_) | Value::Int(_)) => {
                    let (_, x) = as_real(a)?;
                    let (_, y) = as_real(rhs)?;
                    if y == Some(0.0) {
                        return Err("division by zero");
                    }
                    let res = x.zip(y).map(|(l, r)| l.rem_euclid(r));
                    if let Some(v) = res {
                        finite(v)
                    } else {
                        Ok(Value::Real(None))
                    }
                }
                _ => Err("incompatible arguments for mod"),
            }
        }
        "pow" => {
            let Some(rhs) = b else {
                return Err("pow expects two arguments");
            };
            binary("**", a, rhs)
        }
        "rotl" | "rotr" => {
            let Some(rhs) = b else {
                return Err("rotate expects two arguments");
            };
            let (w, pat) = match a {
                Value::Bits { scalar: false, .. }
                | Value::BitString { scalar: false, .. }
                | Value::SizedInt { unsigned: true, .. } => bit_pattern(a)?,
                _ => return Err("rotate requires a bit register or sized unsigned integer"),
            };
            let Value::Int(shift) = rhs.promoted() else {
                return Err("rotate distance must be an integer");
            };
            let res = pat.zip(shift).map(|(bits, n)| {
                let w_i128 = w as i128;
                let k = n.rem_euclid(w_i128) as u32;
                let k = if name == "rotl" {
                    k
                } else {
                    (w as u32 - k) % (w as u32)
                };
                if k == 0 {
                    bits
                } else {
                    ((bits << k) | (bits >> (w as u32 - k))) & mask(w)
                }
            });
            from_pattern(a, res)
        }
        _ => {
            let _ = TAU;
            Err("unknown builtin function")
        }
    }
}
