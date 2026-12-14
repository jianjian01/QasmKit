//! Timing types (`duration`, `stretch`), `delay`, `box`, `durationof`,
//! directives (`pragma`, annotations), and calibration boundaries (`defcalgrammar`, `cal`, `defcal`).
use super::*;

/// Dimensional unit for a compile-time duration value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DurationUnit {
    /// SI time normalized to seconds (`ns`, `us`, `µs`, `ms`, `s`).
    Si,
    /// Backend-dependent device cycles (`dt`).
    Dt,
}

/// Exact reduced rational duration (`num / den` in `unit`, with `den > 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DurationValue {
    /// Time dimension (`Si` seconds or `Dt` device cycles).
    pub unit: DurationUnit,
    /// Signed numerator.
    pub num: i128,
    /// Positive denominator.
    pub den: i128,
}

impl DurationValue {
    /// Constructs a reduced rational duration.
    pub fn new(unit: DurationUnit, num: i128, den: i128) -> Option<Self> {
        if den == 0 {
            return None;
        }
        let (num, den) = if den < 0 {
            (num.checked_neg()?, den.checked_neg()?)
        } else {
            (num, den)
        };
        let g = gcd(num.unsigned_abs(), den.unsigned_abs()) as i128;
        Some(Self {
            unit,
            num: num / g,
            den: den / g,
        })
    }

    /// Returns true if the duration is strictly negative.
    pub fn is_negative(self) -> bool {
        self.num < 0
    }

    /// Returns true if the duration is zero.
    pub fn is_zero(self) -> bool {
        self.num == 0
    }

    /// Negates the duration.
    pub fn checked_neg(self) -> Option<Self> {
        Self::new(self.unit, self.num.checked_neg()?, self.den)
    }

    /// Adds two durations with the same unit.
    pub fn checked_add(self, other: Self) -> Option<Self> {
        if self.unit != other.unit {
            return None;
        }
        let g = gcd(self.den.unsigned_abs(), other.den.unsigned_abs()) as i128;
        let a = self.num.checked_mul(other.den / g)?;
        let b = other.num.checked_mul(self.den / g)?;
        let den = (self.den / g).checked_mul(other.den)?;
        Self::new(self.unit, a.checked_add(b)?, den)
    }

    /// Subtracts two durations with the same unit.
    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.checked_add(other.checked_neg()?)
    }

    /// Scales a duration by an integer.
    pub fn scale_int(self, k: i128) -> Option<Self> {
        Self::new(self.unit, self.num.checked_mul(k)?, self.den)
    }

    /// Divides a duration by a non-zero integer.
    pub fn div_int(self, k: i128) -> Option<Self> {
        if k == 0 {
            return None;
        }
        Self::new(self.unit, self.num, self.den.checked_mul(k)?)
    }

    /// Scales a duration by a finite floating-point factor.
    pub fn scale_real(self, factor: f64) -> Option<Self> {
        if !factor.is_finite() {
            return None;
        }
        if factor == 0.0 || self.num == 0 {
            return Self::new(self.unit, 0, 1);
        }
        let (fn_num, fn_den) = f64_to_rational(factor)?;
        let g1 = gcd(self.num.unsigned_abs(), fn_den.unsigned_abs()) as i128;
        let g2 = gcd(fn_num.unsigned_abs(), self.den.unsigned_abs()) as i128;
        let num = (self.num / g1).checked_mul(fn_num / g2)?;
        let den = (self.den / g2).checked_mul(fn_den / g1)?;
        Self::new(self.unit, num, den)
    }

    /// Divides a duration by a non-zero finite floating-point divisor.
    pub fn div_real(self, divisor: f64) -> Option<Self> {
        if !divisor.is_finite() || divisor == 0.0 {
            return None;
        }
        if self.num == 0 {
            return Self::new(self.unit, 0, 1);
        }
        let (dn_num, dn_den) = f64_to_rational(divisor)?;
        let g1 = gcd(self.num.unsigned_abs(), dn_num.unsigned_abs()) as i128;
        let g2 = gcd(dn_den.unsigned_abs(), self.den.unsigned_abs()) as i128;
        let num = (self.num / g1).checked_mul(dn_den / g2)?;
        let den = (self.den / g2).checked_mul(dn_num / g1)?;
        Self::new(self.unit, num, den)
    }

    /// Ratio of two durations with the same unit (`self / other`), as finite `f64`.
    pub fn ratio(self, other: Self) -> Option<f64> {
        if self.unit != other.unit || other.num == 0 {
            return None;
        }
        let val = (self.num as f64 * other.den as f64) / (self.den as f64 * other.num as f64);
        val.is_finite().then_some(val)
    }

    /// Compares two durations with the same unit.
    pub fn cmp_same_unit(self, other: Self) -> Option<std::cmp::Ordering> {
        if self.unit != other.unit {
            return None;
        }
        let left = self.num.checked_mul(other.den)?;
        let right = other.num.checked_mul(self.den)?;
        Some(left.cmp(&right))
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a.max(1)
}

fn f64_to_rational(x: f64) -> Option<(i128, i128)> {
    if !x.is_finite() {
        return None;
    }
    if x == 0.0 {
        return Some((0, 1));
    }
    let mut scale = 1i128;
    for _ in 0..=12 {
        let scaled = x * scale as f64;
        if scaled.is_finite() && scaled.abs() < (i128::MAX / 2) as f64 {
            let rounded = scaled.round();
            if (rounded / scale as f64) == x {
                let n = rounded as i128;
                let g = gcd(n.unsigned_abs(), scale.unsigned_abs()) as i128;
                return Some((n / g, scale / g));
            }
        }
        scale = scale.checked_mul(10)?;
    }
    // Fallback: represent using a bounded denominator while preserving sign.
    let den = 1_000_000_000i128;
    let scaled = x * den as f64;
    if !scaled.is_finite() || scaled.abs() >= (i128::MAX / 2) as f64 {
        return None;
    }
    let mut n = scaled.round() as i128;
    if n == 0 {
        n = if x.is_sign_negative() { -1 } else { 1 };
    }
    let g = gcd(n.unsigned_abs(), den.unsigned_abs()) as i128;
    Some((n / g, den / g))
}

/// Parses a timing literal such as `100dt`, `50ns`, `1.5us`, `2µs`, `3ms`, `0.1s`, `1e-3s`.
pub(super) fn parse_duration_literal(raw: &str) -> Result<DurationValue, &'static str> {
    let (num_part, unit, unit_exp10): (&str, DurationUnit, i32) =
        if let Some(s) = raw.strip_suffix("dt") {
            (s, DurationUnit::Dt, 0)
        } else if let Some(s) = raw.strip_suffix("ns") {
            (s, DurationUnit::Si, -9)
        } else if let Some(s) = raw.strip_suffix("us") {
            (s, DurationUnit::Si, -6)
        } else if let Some(s) = raw.strip_suffix("µs") {
            (s, DurationUnit::Si, -6)
        } else if let Some(s) = raw.strip_suffix("ms") {
            (s, DurationUnit::Si, -3)
        } else if let Some(s) = raw.strip_suffix('s') {
            (s, DurationUnit::Si, 0)
        } else {
            return Err("invalid duration unit");
        };
    let trimmed = num_part.trim_end_matches([' ', '\t']);
    let mut clean = String::new();
    clean
        .try_reserve(trimmed.len())
        .map_err(|_| "duration literal allocation failed")?;
    for c in trimmed.chars() {
        if c != '_' {
            clean.push(c);
        }
    }
    let (mantissa, exp_part) = match clean.split_once(['e', 'E']) {
        Some((m, e)) => (
            m,
            e.parse::<i32>().map_err(|_| "invalid duration exponent")?,
        ),
        None => (clean.as_str(), 0),
    };
    let (int_digits, frac_digits) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };
    let mut digits = String::new();
    digits
        .try_reserve(int_digits.len().saturating_add(frac_digits.len()))
        .map_err(|_| "duration literal allocation failed")?;
    digits.push_str(int_digits);
    digits.push_str(frac_digits);
    if digits.is_empty() {
        return Err("invalid duration literal");
    }
    let significand = digits
        .parse::<i128>()
        .map_err(|_| "duration literal exceeds supported precision")?;
    let total_exp = exp_part
        .checked_sub(i32::try_from(frac_digits.len()).map_err(|_| "duration precision overflow")?)
        .and_then(|e| e.checked_add(unit_exp10))
        .ok_or("duration exponent overflow")?;

    let (num, den) = if total_exp >= 0 {
        let scale = 10i128
            .checked_pow(u32::try_from(total_exp).map_err(|_| "duration exponent overflow")?)
            .ok_or("duration value overflow")?;
        (
            significand
                .checked_mul(scale)
                .ok_or("duration value overflow")?,
            1i128,
        )
    } else {
        let scale = 10i128
            .checked_pow(total_exp.unsigned_abs())
            .ok_or("duration precision overflow")?;
        (significand, scale)
    };
    DurationValue::new(unit, num, den).ok_or("duration normalization overflow")
}

/// Kind of opaque calibration item preserved for tooling and downstream rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CalibrationKind {
    /// `defcalgrammar "<dialect>";`
    Grammar(String),
    /// Shared `cal { ... }` block.
    Cal,
    /// `defcal ... { ... }` definition.
    Defcal,
}

/// Opaque calibration entry retained without interpreting dialect internals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpaqueCalibration {
    /// Source occurrence.
    pub instance: usize,
    /// Location of the calibration statement.
    pub span: Span,
    /// Calibration construct kind.
    pub kind: CalibrationKind,
}

/// Pragma or annotation directive retained for emit and downstream rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpaqueDirective {
    /// Source occurrence.
    pub instance: usize,
    /// Location of the pragma or annotation.
    pub span: Span,
    /// True for `pragma`, false for `@annotation`.
    pub is_pragma: bool,
}

/// Stretch lower-bound / scheduling constraint bound to a declared `stretch` symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StretchConstraint {
    /// Source occurrence.
    pub instance: usize,
    /// Declared `stretch` symbol.
    pub symbol: SymbolId,
    /// Initializer expression defining the stretch relation.
    pub expr: ExprId,
    /// Declaration span.
    pub span: Span,
}

impl Checker<'_> {
    pub(super) fn timing_unary(
        &mut self,
        op: &str,
        value: Value,
        span: Span,
    ) -> Result<Value, &'static str> {
        match (op, value) {
            ("-", Value::Duration(d)) => {
                self.resolved.timing_used = true;
                match d {
                    Some(v) => Ok(Value::Duration(Some(
                        v.checked_neg().ok_or("duration overflow")?,
                    ))),
                    None => Ok(Value::Duration(None)),
                }
            }
            ("-", Value::Stretch) => {
                self.resolved.timing_used = true;
                self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
                Ok(Value::Stretch)
            }
            _ => Err("invalid unary operator for timing value"),
        }
    }

    pub(super) fn timing_binary(
        &mut self,
        op: &str,
        left: Value,
        right: Value,
        span: Span,
    ) -> Result<Value, &'static str> {
        use Value::*;
        self.resolved.timing_used = true;
        let is_cmp = matches!(op, "==" | "!=" | "<" | "<=" | ">" | ">=");

        // Stretch linear expressions.
        if matches!(left, Stretch) || matches!(right, Stretch) {
            if is_cmp {
                return Err("stretch values cannot be compared");
            }
            match (op, left, right) {
                ("+" | "-", Stretch, Stretch)
                | ("+" | "-", Stretch, Duration(_))
                | ("+" | "-", Duration(_), Stretch) => {
                    self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
                    return Ok(Stretch);
                }
                ("*", Stretch, other) | ("*", other, Stretch) => match other.promoted() {
                    Real(Some(k)) if !k.is_finite() => {
                        return Err("non-finite stretch scale factor");
                    }
                    Int(_) | Real(_) => {
                        self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
                        return Ok(Stretch);
                    }
                    Error => return Ok(Error),
                    _ => return Err("stretch can only be scaled by a numeric value"),
                },
                ("/", Stretch, other) => match other.promoted() {
                    Int(Some(0)) | Real(Some(0.0)) => {
                        return Err("division by zero");
                    }
                    Real(Some(k)) if !k.is_finite() => {
                        return Err("non-finite stretch divisor");
                    }
                    Int(_) | Real(_) => {
                        self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
                        return Ok(Stretch);
                    }
                    Error => return Ok(Error),
                    _ => return Err("stretch can only be divided by a numeric value"),
                },
                _ => return Err("unsupported stretch expression"),
            }
        }

        // Duration operations.
        match (op, left, right) {
            ("+" | "-", Duration(a), Duration(b)) => match (a, b) {
                (Some(da), Some(db)) if da.unit == db.unit => {
                    let res = if op == "+" {
                        da.checked_add(db)
                    } else {
                        da.checked_sub(db)
                    }
                    .ok_or("duration arithmetic overflow")?;
                    Ok(Duration(Some(res)))
                }
                (Some(da), Some(db)) if da.unit != db.unit => {
                    self.runtime_check(span, RuntimeCheckKind::DeviceCycle);
                    Ok(Duration(None))
                }
                _ => Ok(Duration(None)),
            },
            ("/", Duration(a), Duration(b)) => {
                if b.is_some_and(DurationValue::is_zero) {
                    return Err("division by zero duration");
                }
                match (a, b) {
                    (Some(da), Some(db)) if da.unit == db.unit => {
                        let r = da.ratio(db).ok_or("duration ratio overflow")?;
                        Ok(Real(Some(r)))
                    }
                    (Some(da), Some(db)) if da.unit != db.unit => {
                        self.runtime_check(span, RuntimeCheckKind::DeviceCycle);
                        Ok(Real(None))
                    }
                    _ => Ok(Real(None)),
                }
            }
            (op, Duration(a), Duration(b)) if is_cmp => match (a, b) {
                (Some(da), Some(db)) if da.unit == db.unit => {
                    let ord = da.cmp_same_unit(db).ok_or("duration comparison overflow")?;
                    let res = match op {
                        "==" => ord.is_eq(),
                        "!=" => ord.is_ne(),
                        "<" => ord.is_lt(),
                        "<=" => ord.is_le(),
                        ">" => ord.is_gt(),
                        _ => ord.is_ge(),
                    };
                    Ok(Bool(Some(res)))
                }
                (Some(da), Some(db)) if da.unit != db.unit => {
                    self.runtime_check(span, RuntimeCheckKind::DeviceCycle);
                    Ok(Bool(None))
                }
                _ => Ok(Bool(None)),
            },
            ("*", Duration(d), other) | ("*", other, Duration(d)) => match other.promoted() {
                Int(k) => match (d, k) {
                    (Some(dv), Some(kv)) => Ok(Duration(Some(
                        dv.scale_int(kv).ok_or("duration multiplication overflow")?,
                    ))),
                    _ => Ok(Duration(None)),
                },
                Real(k) => match (d, k) {
                    (Some(dv), Some(kv)) => {
                        if !kv.is_finite() {
                            return Err("non-finite duration multiplier");
                        }
                        if let Some(scaled) = dv.scale_real(kv) {
                            Ok(Duration(Some(scaled)))
                        } else {
                            Err("duration multiplication overflow")
                        }
                    }
                    _ => Ok(Duration(None)),
                },
                Error => Ok(Error),
                _ => Err("duration can only be scaled by a numeric value"),
            },
            ("/", Duration(d), other) => match other.promoted() {
                Int(Some(0)) | Real(Some(0.0)) => Err("division by zero"),
                Int(k) => match (d, k) {
                    (Some(dv), Some(kv)) => Ok(Duration(Some(
                        dv.div_int(kv).ok_or("duration division overflow")?,
                    ))),
                    _ => Ok(Duration(None)),
                },
                Real(k) => match (d, k) {
                    (Some(dv), Some(kv)) => {
                        if !kv.is_finite() {
                            return Err("non-finite duration divisor");
                        }
                        if let Some(scaled) = dv.div_real(kv) {
                            Ok(Duration(Some(scaled)))
                        } else {
                            Err("duration division overflow")
                        }
                    }
                    _ => Ok(Duration(None)),
                },
                Error => Ok(Error),
                _ => Err("duration can only be divided by a numeric value or duration"),
            },
            _ => Err("incompatible operands for duration operator"),
        }
    }

    fn stretch_is_strictly_negative(&self, id: ExprId, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match &self.program.exprs[id.0].kind {
            Expr::Paren(inner) => self.stretch_is_strictly_negative(*inner, depth + 1),
            Expr::Unary { op, value } if op == "-" => {
                !self.stretch_is_strictly_negative(*value, depth + 1)
                    && matches!(
                        self.resolved.values.get(&(self.instance, *value)),
                        Some(Value::Stretch)
                    )
            }
            Expr::Binary { op, left, right } if op == "*" => {
                let lv = self.resolved.values.get(&(self.instance, *left)).copied();
                let rv = self.resolved.values.get(&(self.instance, *right)).copied();
                let is_neg_scalar = |v: Option<Value>| match v.map(Value::promoted) {
                    Some(Value::Int(Some(k))) => k < 0,
                    Some(Value::Real(Some(k))) => k < 0.0,
                    _ => false,
                };
                (is_neg_scalar(lv)
                    && matches!(rv, Some(Value::Stretch))
                    && !self.stretch_is_strictly_negative(*right, depth + 1))
                    || (is_neg_scalar(rv)
                        && matches!(lv, Some(Value::Stretch))
                        && !self.stretch_is_strictly_negative(*left, depth + 1))
            }
            Expr::Binary { op, left, right } if op == "/" => {
                let lv = self.resolved.values.get(&(self.instance, *left)).copied();
                let rv = self.resolved.values.get(&(self.instance, *right)).copied();
                let is_neg_scalar = match rv.map(Value::promoted) {
                    Some(Value::Int(Some(k))) => k < 0,
                    Some(Value::Real(Some(k))) => k < 0.0,
                    _ => false,
                };
                is_neg_scalar
                    && matches!(lv, Some(Value::Stretch))
                    && !self.stretch_is_strictly_negative(*left, depth + 1)
            }
            _ => false,
        }
    }

    pub(super) fn check_duration_arg(&mut self, id: ExprId, allow_stretch: bool) {
        self.resolved.timing_used = true;
        let span = self.program.exprs[id.0].span;
        match self.eval(id) {
            Value::Duration(Some(d)) if d.is_negative() => {
                self.error(span, "duration must be non-negative");
            }
            Value::Duration(_) => {}
            Value::Stretch if allow_stretch => {
                if self.stretch_is_strictly_negative(id, 0) {
                    self.error(span, "stretch duration cannot be negative");
                } else {
                    self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
                }
            }
            Value::Stretch => {
                self.error(span, "stretch duration is not allowed here");
            }
            Value::Error => {}
            _ => {
                self.error(
                    span,
                    if allow_stretch {
                        "expected a duration or stretch expression"
                    } else {
                        "expected a duration expression"
                    },
                );
            }
        }
    }

    pub(super) fn delay_stmt(&mut self, duration: ExprId, operands: &[ExprId], span: Span) {
        self.mark_side_effect();
        self.check_duration_arg(duration, true);
        let mut seen: HashMap<Place, Span> = HashMap::new();
        let mut any_dynamic = false;
        let mut valid_count = 0usize;
        for &op in operands {
            let op_span = self.program.exprs[op.0].span;
            if !self.spend(op_span, 1) {
                return;
            }
            let Some(v) = self.view(op, true) else {
                continue;
            };
            valid_count += 1;
            if v.is_dynamic() {
                any_dynamic = true;
                continue;
            }
            let mut reported = false;
            for k in 0..v.len() {
                if !self.spend(op_span, 1) {
                    return;
                }
                if let Some(p) = v.get(k) {
                    if let Some(&first_span) = seen.get(&p) {
                        if !reported {
                            self.report(
                                Diagnostic::error("duplicate qubit in delay statement")
                                    .with_code("Q3B001")
                                    .with_primary_label(op_span, "reuses qubit")
                                    .with_secondary_label(first_span, "first used here"),
                            );
                            reported = true;
                        }
                    } else {
                        if !self.allocate(op_span, seen.try_reserve(1)) {
                            return;
                        }
                        seen.insert(p, op_span);
                    }
                }
            }
        }
        if any_dynamic && valid_count > 1 {
            self.runtime_check(span, RuntimeCheckKind::Distinct);
        }
    }

    pub(super) fn box_stmt(&mut self, duration: Option<ExprId>, body: &Block) {
        self.resolved.timing_used = true;
        if let Some(d) = duration {
            self.check_duration_arg(d, false);
        }
        self.block(body);
    }

    pub(super) fn durationof_expr(&mut self, body: &Block, span: Span) -> Value {
        self.resolved.timing_used = true;
        self.runtime_check(span, RuntimeCheckKind::TimingSchedule);
        let saved_dur = self.in_durationof;
        let saved_loop = self.loop_depth;
        self.in_durationof = true;
        self.loop_depth = 0;
        self.block(body);
        self.in_durationof = saved_dur;
        self.loop_depth = saved_loop;
        Value::Duration(None)
    }

    pub(super) fn record_directive(&mut self, span: Span, is_pragma: bool) {
        let r = self.resolved.directives.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.directives.push(OpaqueDirective {
                instance: self.instance,
                span,
                is_pragma,
            });
        }
    }

    pub(super) fn defcalgrammar_stmt(&mut self, grammar: &str, span: Span) {
        if self.scopes.len() != 1 {
            self.issue(span, "Q3S003", "defcalgrammar requires global scope");
            return;
        }
        let r = self.resolved.calibrations.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.calibrations.push(OpaqueCalibration {
                instance: self.instance,
                span,
                kind: CalibrationKind::Grammar(grammar.to_owned()),
            });
        }
    }

    pub(super) fn cal_stmt(&mut self, span: Span) {
        if self.scopes.len() != 1 {
            self.issue(span, "Q3S003", "cal requires global scope");
            return;
        }
        let r = self.resolved.calibrations.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.calibrations.push(OpaqueCalibration {
                instance: self.instance,
                span,
                kind: CalibrationKind::Cal,
            });
        }
    }

    pub(super) fn defcal_stmt(
        &mut self,
        target: &DefcalTarget,
        args: &[DefcalArg],
        operands: &[ExprId],
        return_type: Option<&Type>,
        span: Span,
    ) {
        if self.scopes.len() != 1 {
            self.issue(span, "Q3S003", "defcal requires global scope");
            return;
        }
        if !self.spend(
            span,
            args.len().saturating_add(operands.len()).saturating_add(1),
        ) {
            return;
        }
        if let DefcalTarget::Delay = target
            && args.len() != 1
        {
            self.error(
                span,
                "defcal delay requires a duration parameter or expression",
            );
        }
        // Check header arguments in an isolated scope so parameter names don't pollute global scope.
        let r = self.scopes.try_reserve(1);
        if !self.allocate(span, r) {
            return;
        }
        self.scopes.push(HashMap::new());
        for arg in args {
            match arg {
                DefcalArg::Param(p) => match &p.ty {
                    ParamType::Scalar(ty) => {
                        let v = self.declared_type(ty);
                        if v != Value::Error {
                            self.define(&p.name, Binding::Value(v));
                        }
                    }
                    ParamType::ArrayRef { .. } => {
                        self.error(p.span, "defcal does not support array reference parameters");
                    }
                },
                DefcalArg::Expr(id) => {
                    self.eval(*id);
                }
            }
        }
        let mut seen_phys = HashSet::new();
        for &op in operands {
            let op_span = self.program.exprs[op.0].span;
            match &self.program.exprs[op.0].kind {
                Expr::Hardware(raw) => {
                    if let Ok(addr) = raw[1..].parse::<u64>() {
                        if !self.allocate(op_span, seen_phys.try_reserve(1)) {
                            self.scopes.pop();
                            return;
                        }
                        if !seen_phys.insert(addr) {
                            self.error(op_span, "duplicate physical qubit in defcal header");
                        }
                        self.resolved.physical_qubits.insert(addr);
                        self.record_type(
                            op,
                            ExpressionType::Quantum {
                                width: 1,
                                scalar: true,
                            },
                        );
                    } else {
                        self.error(op_span, "invalid physical qubit address");
                    }
                }
                Expr::Ident(name) => {
                    // Formal qubit parameter in defcal header.
                    let n = Name {
                        text: name.clone(),
                        span: op_span,
                    };
                    let view = View::whole(SymbolId(self.resolved.symbols.len()), 1, true);
                    if self.define(&n, Binding::Quantum(view)).is_some() {
                        self.record_type(
                            op,
                            ExpressionType::Quantum {
                                width: 1,
                                scalar: true,
                            },
                        );
                    }
                }
                _ => {
                    self.error(
                        op_span,
                        "defcal operand must be a physical qubit or formal qubit identifier",
                    );
                }
            }
        }
        if let Some(ty) = return_type {
            let v = self.declared_type(ty);
            if matches!(v, Value::Array { .. } | Value::Stretch) {
                self.error(ty.name.span, "unsupported defcal return type");
            }
        }
        self.scopes.pop();

        let r = self.resolved.calibrations.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.calibrations.push(OpaqueCalibration {
                instance: self.instance,
                span,
                kind: CalibrationKind::Defcal,
            });
        }
    }
}
