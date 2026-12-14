use super::*;
use Value::*;
use std::f64::consts::TAU;

/// Extents in source order. Only the first `rank` entries are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// Up to seven dimensions.
    pub dims: [usize; 7],
    /// Number of dimensions.
    pub rank: usize,
}

/// Scalar storage type of an array element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarType {
    /// Boolean.
    Bool,
    /// Integer (width, unsigned).
    Integer(Option<usize>, bool),
    /// Floating point precision.
    Float(usize),
    /// Angle precision.
    Angle(Option<usize>),
    /// Complex component precision.
    Complex(Option<usize>),
    /// Bit width and scalar flag.
    Bits(usize, bool),
    /// Timing duration.
    Duration,
}

impl ScalarType {
    /// Value of this type with runtime contents.
    pub fn runtime(self) -> Value {
        match self {
            Self::Bool => Bool(None),
            Self::Integer(None, false) => Int(None),
            Self::Integer(None, true) => UInt(None),
            Self::Integer(Some(width), unsigned) => SizedInt {
                width,
                unsigned,
                value: None,
            },
            Self::Float(32) => Float32(None),
            Self::Float(_) => Real(None),
            Self::Angle(width) => Angle { width, value: None },
            Self::Complex(width) => Complex { width, value: None },
            Self::Bits(width, scalar) => Bits { width, scalar },
            Self::Duration => Duration(None),
        }
    }
}

impl Value {
    /// Element type, excluding aggregate and invalid values.
    pub fn scalar_type(self) -> Option<ScalarType> {
        use ScalarType as S;
        Some(match self {
            Int(_) => S::Integer(None, false),
            UInt(_) => S::Integer(None, true),
            SizedInt {
                width, unsigned, ..
            } => S::Integer(Some(width), unsigned),
            Bool(_) => S::Bool,
            Real(_) => S::Float(64),
            Float32(_) => S::Float(32),
            Angle { width, .. } => S::Angle(width),
            Complex { width, .. } => S::Complex(width),
            BitString { width, scalar, .. } | Bits { width, scalar } => S::Bits(width, scalar),
            Duration(_) => S::Duration,
            _ => return None,
        })
    }
    /// Whether the scalar is known at compile time.
    pub fn is_const(self) -> bool {
        matches!(
            self,
            Int(Some(_))
                | UInt(Some(_))
                | Real(Some(_))
                | Float32(Some(_))
                | Bool(Some(_))
                | SizedInt { value: Some(_), .. }
                | Complex { value: Some(_), .. }
                | Angle { value: Some(_), .. }
                | BitString { .. }
                | Duration(Some(_))
        )
    }
}

pub(super) fn mask(width: usize) -> u128 {
    u128::MAX
        .checked_shr(128usize.saturating_sub(width) as u32)
        .unwrap_or(0)
}

pub(super) fn angle(width: Option<usize>, value: Option<f64>) -> Evaluated {
    if value.is_some_and(|v| !v.is_finite()) {
        return Err("non-finite angle");
    }
    let mut value = value.map(|x| x.rem_euclid(TAU) % TAU);
    if let Some(w) = width {
        if !(1..=53).contains(&w) {
            return Err("unsupported angle precision");
        }
        let scale = (1u64 << w) as f64;
        value = value.map(|x| ((x / TAU * scale).round_ties_even() % scale) / scale * TAU);
    }
    Ok(Angle { width, value })
}

pub(super) fn bit_pattern(v: Value) -> Result<(usize, Option<u128>), &'static str> {
    Ok(match v {
        Bits { width, .. } => (width, None),
        BitString { width, value, .. } => (width, Some(value)),
        SizedInt { width, value, .. } => (width, value.map(|x| x as u128 & mask(width))),
        Angle {
            width: Some(w),
            value,
        } if w <= 53 => (
            w,
            value.map(|x| (x / TAU * (1u64 << w) as f64).round_ties_even() as u128 & mask(w)),
        ),
        _ => return Err("expected a fixed-width bit representation"),
    })
}

pub(super) fn from_pattern(target: Value, n: Option<u128>) -> Evaluated {
    match target {
        Bits { width, scalar } | BitString { width, scalar, .. } => Ok(match n {
            Some(value) => BitString {
                width,
                scalar,
                value,
            },
            None => Bits { width, scalar },
        }),
        Angle { width: Some(w), .. } if w <= 53 => {
            angle(Some(w), n.map(|n| n as f64 / (1u64 << w) as f64 * TAU))
        }
        SizedInt {
            width, unsigned, ..
        } if (1..=128).contains(&width) => {
            if unsigned {
                super::sized_int_u(width, n)
            } else {
                let value = n.map(|n| ((n << (128 - width)) as i128) >> (128 - width));
                sized_int(width, false, value)
            }
        }
        _ => Err("invalid target bit representation"),
    }
}

pub(in super::super) fn convert(target: Value, source: Value, explicit: bool) -> Evaluated {
    if target == Error || source == Error {
        return Ok(Error);
    }
    if target.scalar_type().is_some() && target.scalar_type() == source.scalar_type() {
        return Ok(source);
    }
    let incompatible = "incompatible classical conversion";
    match (target, source.promoted()) {
        (
            Array {
                element: te,
                shape: ts,
            },
            Array {
                element: se,
                shape: ss,
            },
        ) if te == se
            && ts.rank == ss.rank
            && (0..ts.rank)
                .all(|i| ts.dims[i] == ss.dims[i] || ts.dims[i] == 0 || ss.dims[i] == 0) =>
        {
            Ok(source)
        }
        (Duration(_), Stretch) => Ok(Duration(None)),
        (Bool(_), Int(n)) if explicit => Ok(Bool(n.map(|n| n != 0))),
        (Bool(_), UInt(n)) if explicit => Ok(Bool(n.map(|n| n != 0))),
        (Bool(_), Real(n)) if explicit => Ok(Bool(n.map(|n| n != 0.))),
        (Bool(_), Angle { value, .. }) if explicit => Ok(Bool(value.map(|n| n != 0.))),
        (Bool(_), Bits { scalar, .. } | BitString { scalar, .. }) if explicit || scalar => {
            Ok(Bool(bit_pattern(source)?.1.map(|n| n != 0)))
        }
        (Int(_) | UInt(_) | SizedInt { .. }, UInt(u)) => match target {
            SizedInt {
                width,
                unsigned: true,
                ..
            } if explicit => super::sized_int_u(width, u.map(|x| x & mask(width))),
            SizedInt {
                width,
                unsigned: true,
                ..
            } => super::sized_int_u(width, u),
            SizedInt {
                width,
                unsigned: false,
                ..
            } if explicit => from_pattern(
                SizedInt {
                    width,
                    unsigned: false,
                    value: None,
                },
                u.map(|x| x & mask(width)),
            ),
            SizedInt {
                width,
                unsigned: false,
                ..
            } => {
                let n = match u {
                    Some(x) => Some(
                        i128::try_from(x).map_err(|_| "integer result outside declared width")?,
                    ),
                    None => None,
                };
                sized_int(width, false, n)
            }
            UInt(_) => Ok(UInt(u)),
            _ => match u {
                Some(x) => i128::try_from(x)
                    .map(|n| Int(Some(n)))
                    .map_err(|_| "integer overflow"),
                None => Ok(Int(None)),
            },
        },
        (Int(_) | UInt(_) | SizedInt { .. }, v) => {
            let n = match v {
                Int(n) => n,
                Bool(n) => n.map(i128::from),
                Real(n) => {
                    if n.is_some_and(|n| n < i128::MIN as f64 || n >= -(i128::MIN as f64)) {
                        return Err("integer overflow");
                    }
                    n.map(|x| x as i128)
                }
                Bits { width, .. } | BitString { width, .. } if explicit => {
                    if let SizedInt { width: w, .. } = target
                        && w != width
                    {
                        return Err("bit width mismatch");
                    }
                    return from_pattern(
                        SizedInt {
                            width,
                            unsigned: matches!(target, UInt(_) | SizedInt { unsigned: true, .. }),
                            value: None,
                        },
                        bit_pattern(source)?.1,
                    );
                }
                _ => return Err(incompatible),
            };
            match target {
                SizedInt {
                    width, unsigned, ..
                } if explicit && matches!(v, Int(_)) => from_pattern(
                    SizedInt {
                        width,
                        unsigned,
                        value: None,
                    },
                    n.map(|x| x as u128 & mask(width)),
                ),
                SizedInt {
                    width, unsigned, ..
                } => sized_int(width, unsigned, n),
                UInt(_) if n.is_some_and(|x| x < 0) => Err("negative unsigned value"),
                UInt(_) => Ok(UInt(n.map(|x| x as u128))),
                _ => Ok(Int(n)),
            }
        }
        (Real(_) | Float32(_), v) => {
            let n = match v {
                Bool(n) => n.map(|x| f64::from(u8::from(x))),
                Int(n) => n.map(|x| x as f64),
                UInt(n) => n.map(|x| x as f64),
                Real(n) => n,
                _ => return Err(incompatible),
            };
            if matches!(target, Float32(_)) {
                let n = n.map(|x| x as f32);
                if n.is_some_and(|x| !x.is_finite()) {
                    return Err("float[32] overflow");
                }
                Ok(Float32(n))
            } else {
                Ok(Real(n))
            }
        }
        (Complex { width, .. }, v) => complex(
            width,
            match v {
                Complex { value, .. } => value,
                Int(n) => n.map(|x| (x as f64, 0.)),
                Real(n) => n.map(|x| (x, 0.)),
                _ => return Err(incompatible),
            },
        ),
        (Angle { width, .. }, Real(n) | Angle { value: n, .. }) => angle(width, n),
        (Angle { width: Some(w), .. }, Bits { width, .. } | BitString { width, .. })
            if explicit && width == w =>
        {
            from_pattern(target, bit_pattern(source)?.1)
        }
        (Bits { width, scalar }, v) => {
            let n = match v {
                Bool(n) if width == 1 && (explicit || scalar) => n.map(u128::from),
                Int(n) if width == 1 && scalar && !explicit => match n {
                    Some(0) => Some(0),
                    Some(1) => Some(1),
                    None => None,
                    Some(_) => return Err("scalar bit conversion requires 0 or 1"),
                },
                Int(n) if explicit => {
                    if let SizedInt { width: w, .. } = source
                        && w != width
                    {
                        return Err("bit width mismatch");
                    }
                    n.map(|x| x as u128 & mask(width))
                }
                Bits { width: w, .. } | BitString { width: w, .. }
                    if w == width && (explicit || width == 1) =>
                {
                    bit_pattern(source)?.1
                }
                Angle { width: Some(w), .. } if explicit && w == width => bit_pattern(source)?.1,
                _ => return Err(incompatible),
            };
            from_pattern(target, n)
        }
        _ => Err(incompatible),
    }
}
