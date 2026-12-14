use super::*;
mod conversion;
mod math;
mod selection;
pub(super) use conversion::convert;
pub use conversion::{ScalarType, Shape};
use conversion::{angle, bit_pattern, from_pattern, mask};
use math::{builtin, complex, complex_binary};

/// Classical values in the core subset. A missing numeric or boolean
/// payload denotes a runtime expression, even for an initialized variable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    /// Unsized unsigned integer.
    UInt(Option<u128>),
    /// IEEE binary32 value.
    Float32(Option<f32>),
    /// Angle in radians, reduced modulo one turn.
    Angle {
        /// Explicit precision, if specified.
        width: Option<usize>,
        /// Constant value in radians.
        value: Option<f64>,
    },
    /// Complex scalar.
    Complex {
        /// Explicit component precision.
        width: Option<usize>,
        /// Constant real and imaginary components.
        value: Option<(f64, f64)>,
    },
    /// Constant bit pattern, least significant bit at index zero.
    BitString {
        /// Number of bits.
        width: usize,
        /// Constant unsigned representation.
        value: u128,
        /// Single bit rather than a register.
        scalar: bool,
    },
    /// Array or subarray.
    Array {
        /// Scalar element type.
        element: ScalarType,
        /// Dimensions after selection.
        shape: Shape,
    },
    /// Checked integer constant or runtime integer.
    Int(Option<i128>),
    /// Integer with an explicit bit width. The supported constant domain
    /// is restricted to values representable by i128.
    SizedInt {
        /// Declared width in bits.
        width: usize,
        /// True for uint.
        unsigned: bool,
        /// Known value, or None for runtime storage.
        value: Option<i128>,
    },
    /// Finite floating-point constant or runtime real.
    Real(Option<f64>),
    /// Boolean constant or runtime predicate.
    Bool(Option<bool>),
    /// A classical bit or bit register.
    Bits {
        /// Number of bits in the value.
        width: usize,
        /// Distinguishes a single bit from a length-one register.
        scalar: bool,
    },
    /// Time duration (`ns`, `us`, `ms`, `s`, `dt`).
    Duration(Option<DurationValue>),
    /// Stretchable timing placeholder solved by a scheduler.
    Stretch,
    /// A diagnostic has already been issued.
    Error,
}

impl Value {
    // Apply only after width-sensitive operations have been handled.
    pub(super) fn promoted(self) -> Self {
        match self {
            Self::SizedInt {
                unsigned: true,
                value,
                ..
            } => match value {
                Some(v) if v < 0 => Self::UInt(Some(v as u128)),
                _ => Self::Int(value),
            },
            Self::SizedInt { value, .. } => Self::Int(value),
            Self::UInt(Some(u)) if u <= i128::MAX as u128 => Self::Int(Some(u as i128)),
            Self::UInt(u) => Self::UInt(u),
            Self::Float32(value) => Self::Real(value.map(f64::from)),
            _ => self,
        }
    }

    /// Strips any compile-time constant payload while preserving type and shape.
    pub(super) fn runtime_only(self) -> Self {
        match self {
            Self::UInt(_) => Self::UInt(None),
            Self::Float32(_) => Self::Float32(None),
            Self::Angle { width, .. } => Self::Angle { width, value: None },
            Self::Complex { width, .. } => Self::Complex { width, value: None },
            Self::BitString { width, scalar, .. } => Self::Bits { width, scalar },
            Self::Int(_) => Self::Int(None),
            Self::SizedInt {
                width, unsigned, ..
            } => Self::SizedInt {
                width,
                unsigned,
                value: None,
            },
            Self::Real(_) => Self::Real(None),
            Self::Bool(_) => Self::Bool(None),
            Self::Duration(_) => Self::Duration(None),
            other => other,
        }
    }
}

type Evaluated = Result<Value, &'static str>;

fn integer(text: &str) -> Evaluated {
    let (digits, radix) = match text.as_bytes() {
        [b'0', b'b' | b'B', ..] => (&text[2..], 2),
        [b'0', b'o', ..] => (&text[2..], 8),
        [b'0', b'x' | b'X', ..] => (&text[2..], 16),
        _ => (text, 10),
    };
    if let Ok(n) = i128::from_str_radix(digits, radix) {
        Ok(Value::Int(Some(n)))
    } else if let Ok(u) = u128::from_str_radix(digits, radix) {
        Ok(Value::UInt(Some(u)))
    } else {
        Err("integer literal exceeds supported precision")
    }
}

fn uint_binary(op: &str, left: Option<u128>, right: Option<u128>) -> Evaluated {
    match (op, right) {
        ("/" | "%", Some(0)) => return Err("division by zero"),
        ("<<" | ">>", Some(n)) if n >= 128 => return Err("invalid shift count"),
        ("**", Some(n)) if u32::try_from(n).is_err() => return Err("unsupported integer exponent"),
        ("+" | "-" | "*" | "/" | "%" | "**" | "&" | "|" | "^" | "<<" | ">>", _) => {}
        _ => return Err("unsupported integer operation"),
    }
    let (Some(a), Some(b)) = (left, right) else {
        return Ok(Value::UInt(None));
    };
    let result = match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "/" => a.checked_div(b),
        "%" => a.checked_rem(b),
        "**" => a.checked_pow(b as u32),
        "&" => Some(a & b),
        "|" => Some(a | b),
        "^" => Some(a ^ b),
        "<<" => a.checked_shl(b as u32).filter(|x| x >> b == a),
        ">>" => a.checked_shr(b as u32),
        _ => None,
    };
    result
        .map(|x| Value::UInt(Some(x)))
        .ok_or("integer overflow")
}

fn finite(number: f64) -> Evaluated {
    if number.is_finite() {
        Ok(Value::Real(Some(number)))
    } else {
        Err("non-finite real constant")
    }
}

fn int_binary(op: &str, left: Option<i128>, right: Option<i128>) -> Evaluated {
    match (op, right) {
        ("/" | "%", Some(0)) => return Err("division by zero"),
        ("<<" | ">>", Some(n)) if !(0..128).contains(&n) => return Err("invalid shift count"),
        ("**", Some(n)) if u32::try_from(n).is_err() => return Err("unsupported integer exponent"),
        ("+" | "-" | "*" | "/" | "%" | "**" | "&" | "|" | "^" | "<<" | ">>", _) => {}
        _ => return Err("unsupported integer operation"),
    }
    let (Some(a), Some(b)) = (left, right) else {
        return Ok(Value::Int(None));
    };
    let result = match op {
        "+" => a.checked_add(b),
        "-" => a.checked_sub(b),
        "*" => a.checked_mul(b),
        "/" => a.checked_div(b),
        "%" => a.checked_rem(b),
        "**" => a.checked_pow(b as u32),
        "&" => Some(a & b),
        "|" => Some(a | b),
        "^" => Some(a ^ b),
        // checked_shl alone permits loss of high bits.
        "<<" => a.checked_shl(b as u32).filter(|x| x >> b == a),
        ">>" => a.checked_shr(b as u32),
        _ => None,
    };
    result
        .map(|x| Value::Int(Some(x)))
        .ok_or("integer overflow")
}

fn real_binary(op: &str, left: Option<f64>, right: Option<f64>) -> Evaluated {
    if !matches!(op, "+" | "-" | "*" | "/" | "**") {
        return Err("unsupported real operation");
    }
    if op == "/" && right == Some(0.0) {
        return Err("division by zero");
    }
    let (Some(a), Some(b)) = (left, right) else {
        return Ok(Value::Real(None));
    };
    finite(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => a / b,
        _ => a.powf(b),
    })
}

fn compare<T: PartialOrd>(op: &str, left: Option<T>, right: Option<T>) -> Value {
    Value::Bool(left.zip(right).map(|(a, b)| match op {
        "==" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        _ => a >= b,
    }))
}

fn compare_u128_val(op: &str, left: Option<u128>, right: Option<u128>) -> Value {
    Value::Bool(left.zip(right).map(|(a, b)| match op {
        "==" => a == b,
        "!=" => a != b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        _ => a >= b,
    }))
}

fn common_sized_int(left: Value, right: Value) -> Option<(usize, bool)> {
    use Value::*;
    match (left, right) {
        (
            SizedInt {
                width: w1,
                unsigned: u1,
                ..
            },
            SizedInt {
                width: w2,
                unsigned: u2,
                ..
            },
        ) => {
            if u1 == u2 {
                Some((w1.max(w2), u1))
            } else {
                let (wu, ws) = if u1 { (w1, w2) } else { (w2, w1) };
                if wu >= ws {
                    Some((wu, true))
                } else {
                    Some((ws, false))
                }
            }
        }
        _ => None,
    }
}

fn sized_int_binary(
    op: &str,
    width: usize,
    unsigned: bool,
    left: Option<i128>,
    right: Option<i128>,
    comparison: bool,
) -> Evaluated {
    let m = mask(width);
    if comparison {
        return if unsigned {
            Ok(compare_u128_val(
                op,
                left.map(|x| x as u128 & m),
                right.map(|x| x as u128 & m),
            ))
        } else {
            let sign_ext = |x: i128| {
                let bits = (x as u128) & m;
                ((bits << (128 - width)) as i128) >> (128 - width)
            };
            Ok(compare(op, left.map(sign_ext), right.map(sign_ext)))
        };
    }
    match (op, right) {
        ("/" | "%", Some(0)) => return Err("division by zero"),
        ("**", Some(n)) if u32::try_from(n).is_err() => return Err("unsupported integer exponent"),
        ("+" | "-" | "*" | "/" | "%" | "**" | "&" | "|" | "^", _) => {}
        _ => return Err("unsupported integer operation"),
    }
    let target = Value::SizedInt {
        width,
        unsigned,
        value: None,
    };
    let (Some(a), Some(b)) = (left, right) else {
        return Ok(target);
    };
    let au = (a as u128) & m;
    let bu = (b as u128) & m;
    let bits = match op {
        "+" => au.wrapping_add(bu) & m,
        "-" => au.wrapping_sub(bu) & m,
        "*" => au.wrapping_mul(bu) & m,
        "&" => (au & bu) & m,
        "|" => (au | bu) & m,
        "^" => (au ^ bu) & m,
        "/" => {
            if unsigned {
                if bu == 0 {
                    return Err("division by zero");
                }
                (au / bu) & m
            } else {
                let sa = ((au << (128 - width)) as i128) >> (128 - width);
                let sb = ((bu << (128 - width)) as i128) >> (128 - width);
                if sb == 0 {
                    return Err("division by zero");
                }
                (sa.wrapping_div(sb) as u128) & m
            }
        }
        "%" => {
            if unsigned {
                if bu == 0 {
                    return Err("division by zero");
                }
                (au % bu) & m
            } else {
                let sa = ((au << (128 - width)) as i128) >> (128 - width);
                let sb = ((bu << (128 - width)) as i128) >> (128 - width);
                if sb == 0 {
                    return Err("division by zero");
                }
                (sa.wrapping_rem(sb) as u128) & m
            }
        }
        "**" => {
            let mut base = au;
            let mut exp = b as u32;
            let mut acc = 1u128 & m;
            while exp > 0 {
                if exp & 1 == 1 {
                    acc = acc.wrapping_mul(base) & m;
                }
                base = base.wrapping_mul(base) & m;
                exp >>= 1;
            }
            acc
        }
        _ => return Err("unsupported integer operation"),
    };
    from_pattern(target, Some(bits))
}

pub(super) fn binary(op: &str, left: Value, right: Value) -> Evaluated {
    use Value::*;
    let equality = matches!(op, "==" | "!=");
    let comparison = equality || matches!(op, "<" | "<=" | ">" | ">=");
    if left == Error || right == Error {
        return Ok(Error);
    }
    if matches!(left, Complex { .. }) || matches!(right, Complex { .. }) {
        return complex_binary(op, left, right);
    }
    if matches!(left, Bits { .. } | BitString { .. } | Angle { .. })
        || matches!(right, Bits { .. } | BitString { .. } | Angle { .. })
    {
        return math::register_binary(op, left, right, comparison);
    }
    if matches!(
        (left, right),
        (Float32(_), Float32(_) | Int(_) | UInt(_) | SizedInt { .. })
            | (Int(_) | UInt(_) | SizedInt { .. }, Float32(_))
    ) {
        let result = binary(op, left.promoted(), right.promoted())?;
        return if comparison {
            Ok(result)
        } else {
            convert(Float32(None), result, false)
        };
    }
    if matches!(op, "<<" | ">>")
        && let SizedInt {
            width,
            unsigned,
            value,
        } = left
        && let Int(count) = right.promoted()
    {
        if count.is_some_and(|n| n < 0 || n >= width as i128) {
            return Err("shift outside declared width");
        }
        let m = mask(width);
        let target = SizedInt {
            width,
            unsigned,
            value: None,
        };
        let bits = value.zip(count).map(|(v, n)| {
            if op == "<<" {
                ((v as u128) & m).wrapping_shl(n as u32) & m
            } else if unsigned {
                ((v as u128) & m).wrapping_shr(n as u32) & m
            } else {
                let sv = (((v as u128) & m) << (128 - width)) as i128 >> (128 - width);
                (sv.wrapping_shr(n as u32) as u128) & m
            }
        });
        return from_pattern(target, bits);
    }
    if let Some((width, unsigned)) = common_sized_int(left, right) {
        let (SizedInt { value: a, .. }, SizedInt { value: b, .. }) = (left, right) else {
            return Err("incompatible operands for binary operator");
        };
        return sized_int_binary(op, width, unsigned, a, b, comparison);
    }
    let (left, right) = (left.promoted(), right.promoted());
    match (left, right) {
        (Error, _) | (_, Error) => Ok(Error),
        (Int(a), Int(b)) if comparison => Ok(compare(op, a, b)),
        (UInt(a), UInt(b)) if comparison => Ok(compare_u128_val(op, a, b)),
        (UInt(a), Int(b)) if comparison => Ok(Bool(a.zip(b).map(|(x, y)| {
            let ord = if y < 0 {
                std::cmp::Ordering::Greater
            } else {
                x.cmp(&(y as u128))
            };
            match op {
                "==" => ord.is_eq(),
                "!=" => ord.is_ne(),
                "<" => ord.is_lt(),
                "<=" => ord.is_le(),
                ">" => ord.is_gt(),
                _ => ord.is_ge(),
            }
        }))),
        (Int(a), UInt(b)) if comparison => Ok(Bool(a.zip(b).map(|(x, y)| {
            let ord = if x < 0 {
                std::cmp::Ordering::Less
            } else {
                (x as u128).cmp(&y)
            };
            match op {
                "==" => ord.is_eq(),
                "!=" => ord.is_ne(),
                "<" => ord.is_lt(),
                "<=" => ord.is_le(),
                ">" => ord.is_gt(),
                _ => ord.is_ge(),
            }
        }))),
        (Int(_) | UInt(_), Int(_) | UInt(_)) if matches!(op, "<<" | ">>" | "&" | "^" | "|") => {
            Err("integer bit operations require matching explicit widths")
        }
        (Int(a), Int(b)) => int_binary(op, a, b),
        (UInt(a), UInt(b)) => uint_binary(op, a, b),
        (UInt(a), Int(b)) => {
            let b_u = match b {
                Some(n) if n >= 0 => Some(n as u128),
                Some(_) => return Err("integer overflow"),
                None => None,
            };
            uint_binary(op, a, b_u)
        }
        (Int(a), UInt(b)) => {
            let a_u = match a {
                Some(n) if n >= 0 => Some(n as u128),
                Some(_) => return Err("integer overflow"),
                None => None,
            };
            uint_binary(op, a_u, b)
        }
        (Int(a), Real(_)) => binary(op, Real(a.map(|n| n as f64)), right),
        (Real(_), Int(b)) => binary(op, left, Real(b.map(|n| n as f64))),
        (UInt(a), Real(_)) => binary(op, Real(a.map(|n| n as f64)), right),
        (Real(_), UInt(b)) => binary(op, left, Real(b.map(|n| n as f64))),
        (Real(a), Real(b)) if comparison => Ok(compare(op, a, b)),
        (Real(a), Real(b)) => real_binary(op, a, b),
        (Bool(a), Bool(b)) if equality => Ok(compare(op, a, b)),
        (Bool(a), Bool(b)) if matches!(op, "&&" | "||") => Ok(Bool(
            a.zip(b)
                .map(|(a, b)| if op == "&&" { a && b } else { a || b }),
        )),
        _ => Err("incompatible operands for binary operator"),
    }
}

pub(super) fn sized_int_u(width: usize, value: Option<u128>) -> Evaluated {
    if !(1..=128).contains(&width) {
        return Err("unsupported integer width");
    }
    if let Some(u) = value
        && width < 128
        && u >= (1u128 << width)
    {
        return Err("integer result outside declared width");
    }
    Ok(Value::SizedInt {
        width,
        unsigned: true,
        value: value.map(|u| u as i128),
    })
}

pub(super) fn sized_int(width: usize, unsigned: bool, value: Option<i128>) -> Evaluated {
    if !(1..=128).contains(&width) {
        return Err("unsupported integer width");
    }
    if let Some(n) = value {
        let fits = if unsigned {
            n >= 0 && (width >= 127 || n < (1i128 << width))
        } else {
            width == 128 || (-(1i128 << (width - 1))..(1i128 << (width - 1))).contains(&n)
        };
        if !fits {
            return Err("integer result outside declared width");
        }
    }
    Ok(Value::SizedInt {
        width,
        unsigned,
        value,
    })
}

fn unary(op: &str, value: Value) -> Evaluated {
    use Value::*;
    match (op, value) {
        (_, Error) => Ok(Error),
        ("-", Int(Some(n))) => n
            .checked_neg()
            .map(|n| Int(Some(n)))
            .ok_or("integer overflow"),
        ("-", Int(None)) => Ok(value),
        ("-", UInt(Some(u))) => {
            if u == (1u128 << 127) {
                Ok(Int(Some(i128::MIN)))
            } else if let Ok(n) = i128::try_from(u) {
                n.checked_neg()
                    .map(|n| Int(Some(n)))
                    .ok_or("integer overflow")
            } else {
                Err("integer overflow")
            }
        }
        ("-", UInt(None)) => Ok(Int(None)),
        ("-", Angle { width, value }) => angle(width, value.map(|x| -x)),
        ("-", Complex { width, value }) => complex(width, value.map(|(x, y)| (-x, -y))),
        ("-", Float32(n)) => Ok(Float32(n.map(|x| -x))),
        ("-", Real(n)) => Ok(Real(n.map(|x| -x))),
        ("!", Bool(n)) => Ok(Bool(n.map(|x| !x))),
        ("!", Bits { scalar: true, .. }) => Ok(Bool(None)),
        (
            "~",
            SizedInt {
                width,
                unsigned,
                value,
            },
        ) => {
            if unsigned {
                let m = mask(width);
                sized_int_u(width, value.map(|x| !(x as u128) & m))
            } else {
                sized_int(width, false, value.map(|x| !x))
            }
        }
        (
            "-",
            SizedInt {
                width,
                unsigned,
                value,
            },
        ) => {
            let Int(result) = unary("-", Int(value))? else {
                return Err("invalid negation");
            };
            sized_int(width, unsigned, result)
        }
        (
            "!",
            BitString {
                scalar: true,
                value,
                ..
            },
        ) => Ok(Bool(Some(value == 0))),
        ("~", Bits { .. } | BitString { .. } | Angle { .. }) => {
            let (w, n) = bit_pattern(value)?;
            from_pattern(value, n.map(|x| !x & mask(w)))
        }
        _ => Err("invalid operand for unary operator"),
    }
}

fn numeric_literal(expr: &Expr, raw: &str) -> Evaluated {
    let mut clean = String::new();
    let text = if raw.contains('_') {
        clean
            .try_reserve(raw.len())
            .map_err(|_| "literal allocation failed")?;
        clean.extend(raw.chars().filter(|&c| c != '_'));
        &clean[..]
    } else {
        raw
    };
    match expr {
        Expr::Imaginary(_) => {
            let n = text
                .strip_suffix("im")
                .ok_or("invalid imaginary literal")?
                .trim_end();
            complex(
                None,
                Some((0., n.parse().map_err(|_| "invalid imaginary literal")?)),
            )
        }
        Expr::Integer(_) => integer(text),
        Expr::Float(_) => finite(text.parse().map_err(|_| "invalid real literal")?),
        _ => Err("invalid classical literal"),
    }
}

impl Checker<'_> {
    pub(super) fn eval_inner(&mut self, id: ExprId) -> Value {
        let node = &self.program.exprs[id.0];
        let span = node.span;
        if !self.spend(span, 1) {
            return Value::Error;
        }
        if self.depth >= 48 {
            self.issue(span, "Q3R001", "expression depth limit exceeded");
            return Value::Error;
        }
        self.depth += 1;
        let result = self.eval_node(id, &node.kind, span);
        self.depth -= 1;
        result.unwrap_or_else(|msg| {
            self.error(span, msg);
            Value::Error
        })
    }

    fn parse_wide_bitstring(&mut self, raw: &str, span: Span) -> Option<UnsignedInt> {
        let mut digits: Vec<u8> = Vec::new();
        if !self.allocate(span, digits.try_reserve(1)) {
            return None;
        }
        digits.push(0);
        let mut all_zero = true;
        for b in raw.bytes() {
            if !matches!(b, b'0' | b'1') {
                continue;
            }
            if b == b'1' {
                all_zero = false;
            }
            if all_zero {
                continue;
            }
            if !self.spend(span, digits.len().max(1)) {
                return None;
            }
            let mut carry = b - b'0';
            for d in &mut digits {
                let v = (*d) * 2 + carry;
                *d = v % 10;
                carry = v / 10;
            }
            if carry != 0 {
                if !self.allocate(span, digits.try_reserve(1)) {
                    return None;
                }
                digits.push(carry);
            }
        }
        if all_zero {
            return Some(UnsignedInt::from(0u64));
        }
        let mut text = String::new();
        if !self.allocate(span, text.try_reserve(digits.len())) {
            return None;
        }
        for &d in digits.iter().rev() {
            text.push(char::from(b'0' + d));
        }
        UnsignedInt::from_decimal_str(&text)
    }

    fn eval_node(&mut self, id: ExprId, expr: &Expr, span: Span) -> Evaluated {
        use std::f64::consts::{E, PI, TAU};
        match expr {
            Expr::Integer(raw) | Expr::Float(raw) | Expr::Imaginary(raw) | Expr::BitString(raw) => {
                if !self.spend(span, raw.len()) {
                    return Ok(Value::Error);
                }
                if matches!(expr, Expr::BitString(_)) {
                    let width = raw.bytes().filter(|b| matches!(b, b'0' | b'1')).count();
                    if width > self.options.max_width {
                        self.issue(span, "Q3R001", "bit string width limit exceeded");
                        return Ok(Value::Error);
                    }
                    if width <= 128 {
                        let value = raw
                            .bytes()
                            .filter(|b| matches!(b, b'0' | b'1'))
                            .fold(0u128, |n, b| n * 2 + u128::from(b - b'0'));
                        return Ok(Value::BitString {
                            width,
                            value,
                            scalar: false,
                        });
                    }
                    if let Some(wide) = self.parse_wide_bitstring(raw, span) {
                        let r = self.resolved.wide_bitstrings.try_reserve(1);
                        if self.allocate(span, r) {
                            self.resolved
                                .wide_bitstrings
                                .insert((self.instance, id), wide);
                        }
                    }
                    return Ok(Value::Bits {
                        width,
                        scalar: false,
                    });
                }
                numeric_literal(expr, raw)
            }
            Expr::Duration(raw) => {
                if !self.spend(span, raw.len()) {
                    return Ok(Value::Error);
                }
                self.resolved.timing_used = true;
                timing::parse_duration_literal(raw).map(|d| Value::Duration(Some(d)))
            }
            Expr::DurationOf(body) => Ok(self.durationof_expr(body, span)),
            Expr::Bool(x) => Ok(Value::Bool(Some(*x))),
            Expr::Ident(name) => Ok(match name.as_str() {
                "pi" | "π" => Value::Real(Some(PI)),
                "tau" | "τ" => Value::Real(Some(TAU)),
                "euler" | "ℇ" => Value::Real(Some(E)),
                _ => self.lookup_value(name, span),
            }),
            Expr::Paren(inner) => Ok(self.eval(*inner)),
            Expr::Unary { op, value } => {
                let v = self.eval(*value);
                if matches!(v, Value::Duration(_) | Value::Stretch) {
                    self.timing_unary(op, v, span)
                } else {
                    unary(op, v)
                }
            }
            Expr::Binary { op, left, right } => {
                let l = self.eval(*left);
                let r = self.eval(*right);
                if op == "++" {
                    return self.concat_values(l, r, span);
                }
                if matches!(l, Value::Duration(_) | Value::Stretch)
                    || matches!(r, Value::Duration(_) | Value::Stretch)
                {
                    return self.timing_binary(op, l, r, span);
                }
                let result = binary(op, l, r)?;
                if let Value::Bits { width, .. } | Value::BitString { width, .. } = result
                    && width > self.options.max_width
                {
                    self.issue(span, "Q3R001", "bit expression width limit exceeded");
                    return Ok(Value::Error);
                }
                Ok(result)
            }
            Expr::Index { base, selection } => {
                let base = self.eval(*base);
                Ok(self.index_value(base, std::slice::from_ref(selection), span))
            }
            Expr::MultiIndex { base, selections } => {
                let base = self.eval(*base);
                Ok(self.index_value(base, selections, span))
            }
            Expr::Array(_) => Err("array literal requires an array initializer"),
            Expr::Cast { ty, value } => {
                let target = self.declared_type(ty);
                convert(target, self.eval(*value), true)
            }
            Expr::Call { name, args } => {
                if name.text == "sizeof" {
                    return self.sizeof(args);
                }
                let is_builtin = matches!(
                    name.text.as_str(),
                    "sin"
                        | "cos"
                        | "tan"
                        | "arcsin"
                        | "arccos"
                        | "arctan"
                        | "exp"
                        | "log"
                        | "sqrt"
                        | "ceiling"
                        | "floor"
                        | "mod"
                        | "pow"
                        | "real"
                        | "imag"
                        | "popcount"
                        | "rotl"
                        | "rotr"
                );
                if !is_builtin {
                    return Ok(self.call_routine_expr(name, args).unwrap_or(Value::Error));
                }
                let [first, rest @ ..] = args.as_slice() else {
                    return Err("expected builtin argument");
                };
                let a = self.eval(*first);
                let b = match rest {
                    [] => None,
                    [id] => Some(self.eval(*id)),
                    _ => return Err("too many builtin arguments"),
                };
                builtin(&name.text, a, b)
            }
            Expr::Measure(_) => Err("measurement requires a direct assignment or initializer"),
            Expr::Hardware(_) => Err("physical qubit used as a classical value"),
            Expr::Error => Err("invalid classical expression"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Value::*;
    use super::*;

    #[test]
    fn integers_remain_exact_until_real_promotion() {
        assert_eq!(integer("0B101"), Ok(Int(Some(5))));
        assert_eq!(integer("0o17"), Ok(Int(Some(15))));
        assert_eq!(integer("0Xff"), Ok(Int(Some(255))));
        assert_eq!(binary("/", Int(Some(1)), Int(Some(2))), Ok(Int(Some(0))));
        assert_eq!(
            binary("/", Int(Some(1)), Real(Some(2.0))),
            Ok(Real(Some(0.5)))
        );
        let n = 1_i128 << 100;
        assert_eq!(
            binary(">", Int(Some(n + 1)), Int(Some(n))),
            Ok(Bool(Some(true)))
        );
        assert_eq!(binary("*", Real(None), Int(Some(0))), Ok(Real(None)));
    }

    #[test]
    fn invalid_constants_do_not_wrap_or_panic() {
        for (op, a, b) in [
            ("+", i128::MAX, 1),
            ("/", i128::MIN, -1),
            ("%", i128::MIN, -1),
            ("**", 2, 127),
            ("**", 2, -1),
            ("<<", 1, 127),
            (">>", 1, 128),
            ("<<", 0, -1),
        ] {
            assert!(binary(op, Int(Some(a)), Int(Some(b))).is_err());
        }
        assert!(unary("-", Int(Some(i128::MIN))).is_err());
        assert!(binary("/", Real(None), Real(Some(-0.0))).is_err());
        assert!(binary("*", Real(Some(f64::MAX)), Int(Some(2))).is_err());
        assert!(convert(Int(None), Real(Some(f64::MAX)), true).is_err());
    }

    #[test]
    fn register_predicates_check_shape_and_width() {
        let reg = Bits {
            width: 1,
            scalar: false,
        };
        let bit = Bits {
            width: 1,
            scalar: true,
        };
        assert_eq!(convert(Bool(None), reg, true), Ok(Bool(None)));
        assert_eq!(binary("!=", reg, Int(Some(1))), Ok(Bool(None)));
        assert!(binary("==", Int(Some(2)), reg).is_err());
        assert!(binary("&", bit, reg).is_err());
        assert!(binary("+", bit, bit).is_err());
        assert!(binary("&&", reg, reg).is_err());
        assert_eq!(binary("&&", bit, Bool(Some(true))), Ok(Bool(None)));
    }

    #[test]
    fn expression_errors_keep_their_locations_and_analysis_continues() {
        let source = "OPENQASM 3; qubit[1/0] a; qubit[2**127] b;";
        let result = crate::analyze("bad.qasm", source);
        assert!(result.verified().is_none());
        for expression in ["1/0", "2**127"] {
            assert!(
                result.diagnostics.iter().any(|d| d
                    .primary_span()
                    .is_some_and(|s| &source[s.byte_range()] == expression)),
                "{:?}",
                result.diagnostics
            );
        }
    }

    #[test]
    fn bit_string_width_ignores_separators_and_obeys_budget() {
        let source = r#"OPENQASM 3; if (bool("0_1")) {}"#;
        for max_width in [0, 1, 2, usize::MAX] {
            let options = AnalyzeOptions {
                max_width,
                ..AnalyzeOptions::default()
            };
            let result =
                crate::analyze_with_options("bits.qasm", source, &NoopIncludeResolver, &options);
            assert_eq!(
                result.verified().is_some(),
                max_width >= 2,
                "{:?}",
                result.diagnostics
            );
            if max_width < 2 {
                assert!(result.diagnostics.iter().any(|d| {
                    d.primary_span()
                        .is_some_and(|s| &source[s.byte_range()] == r#""0_1""#)
                }));
            }
        }
    }

    #[test]
    fn arithmetic_and_feedback_in_a_program() {
        let result = crate::analyze(
            "ok.qasm",
            r#"OPENQASM 3;
            qubit[0b1_0 + 1/2] q;
            bit[2] c;
            if (bool(c) && (c != "0_1")) { U(π/2, tau, ℇ) q[1]; }
        "#,
        );
        assert!(result.verified().is_some(), "{:?}", result.diagnostics);
    }
}
