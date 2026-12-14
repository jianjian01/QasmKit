use super::*;

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Block,
    Gate(usize),
    Init(usize),
}
#[derive(Clone, Copy)]
pub(super) enum Expected {
    Condition,
    Angle,
    Power,
    Init(ClassicalType),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ty {
    Invalid,
    Bool,
    Bits(ClassicalType),
    Int,
    UInt,
    Real,
}

impl Ty {
    fn numeric(self) -> bool {
        matches!(self, Self::Int | Self::UInt | Self::Real)
    }
    fn integer(self) -> bool {
        matches!(self, Self::Int | Self::UInt)
    }
    fn promote(self, other: Self) -> Option<Self> {
        if self == other {
            Some(self)
        } else if self == Self::Real || other == Self::Real {
            Some(Self::Real)
        } else {
            // UInt has no width bound, so it cannot implicitly become i64.
            None
        }
    }

    fn binary(self, op: BinaryOp, rhs: Self) -> Option<Self> {
        use BinaryOp::*;
        let numeric = self.numeric() && rhs.numeric();
        let wide_eq = matches!(
            (self, rhs),
            (
                Self::Bits(ClassicalType::Bit | ClassicalType::BitReg(_)),
                Self::UInt
            ) | (
                Self::UInt,
                Self::Bits(ClassicalType::Bit | ClassicalType::BitReg(_))
            )
        );
        match op {
            Eq | Ne if self == rhs || numeric || wide_eq => Some(Self::Bool),
            Lt | Le | Gt | Ge if numeric => Some(Self::Bool),
            LogicalAnd | LogicalOr if self == Self::Bool && rhs == Self::Bool => Some(Self::Bool),
            Add | Sub | Mul | Div | Rem | Pow if numeric => self.promote(rhs),
            BitAnd | BitOr | BitXor if self == rhs && self != Self::Bool && self != Self::Real => {
                Some(self)
            }
            Shl | Shr
                if matches!(self, Self::Int | Self::Bits(ClassicalType::BitReg(_)))
                    && rhs.integer() =>
            {
                Some(self)
            }
            _ => None,
        }
    }

    fn math(func: MathFunc, args: &[Value], gate: bool) -> Option<Self> {
        use MathFunc::*;
        match (func, args) {
            (
                Popcount,
                [
                    Value {
                        ty: Self::Bits(ClassicalType::BitReg(_)) | Self::UInt,
                        ..
                    },
                ],
            ) if !gate => Some(Self::Int),
            (Abs, [Value { ty: x, .. }]) if x.numeric() && (!gate || *x == Self::Real) => Some(*x),
            (Mod, [Value { ty: x, .. }, Value { ty: y, .. }])
                if x.numeric()
                    && y.numeric()
                    && (!gate || (*x == Self::Real && *y == Self::Real)) =>
            {
                x.promote(*y)
            }
            (
                Sin | Cos | Tan | Exp | Ln | Sqrt | ArcSin | ArcCos | ArcTan | Ceiling | Floor,
                [Value { ty: x, .. }],
            ) if x.numeric() => Some(Self::Real),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Value<'a> {
    ty: Ty,
    constant: Option<numeric::Number<'a>>,
    truth: Option<bool>,
}

const INVALID: Value<'static> = Value {
    ty: Ty::Invalid,
    constant: None,
    truth: None,
};

struct Frame<'a> {
    node: &'a ExprNode,
    base: usize,
    evaluate: bool,
}

// Infer a boolean only to determine which operands are evaluated. The
// verifier must still visit a skipped operand for types, scope and ownership.
fn truth(node: &ExprNode, args: &[Value], allow: bool) -> Result<Option<bool>, ()> {
    use BinaryOp::*;
    let value = match (node, args) {
        (ExprNode::Bool(x, _), []) => Some(*x),
        (
            ExprNode::Unary {
                op: UnaryOp::LogicalNot,
                ..
            },
            [x],
        ) => x.truth.map(|x| !x),
        (ExprNode::Binary { op: LogicalAnd, .. }, [x, y]) => match (x.truth, y.truth) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), y) => y,
            _ => None,
        },
        (ExprNode::Binary { op: LogicalOr, .. }, [x, y]) => match (x.truth, y.truth) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), y) => y,
            _ => None,
        },
        (ExprNode::Binary { op, .. }, [x, y]) => {
            let cmp = if let (Some(a), Some(b)) = (x.constant, y.constant) {
                match a.compare(b, allow) {
                    Some(cmp) => cmp,
                    None if allow => return Ok(Some(*op == Ne)),
                    None => return Err(()),
                }
            } else if let (Some(a), Some(b)) = (x.truth, y.truth) {
                a.cmp(&b)
            } else {
                return Ok(None);
            };
            Some(match op {
                Eq => cmp.is_eq(),
                Ne => cmp.is_ne(),
                Lt => cmp.is_lt(),
                Le => cmp.is_le(),
                Gt => cmp.is_gt(),
                Ge => cmp.is_ge(),
                _ => return Ok(None),
            })
        }
        _ => None,
    };
    Ok(value)
}

impl Check<'_> {
    pub(super) fn expr(&mut self, id: ExprId, span: Span, scope: Scope, expected: Expected) {
        let p = self.p;
        let mut stack: Vec<Frame<'_>> = Vec::new();
        // Each frame owns the suffix starting at base. Invalid children still
        // contribute one result so sibling ownership and diagnostics are preserved.
        let mut values = Vec::new();
        let mut pending = Some((id, span, true));
        loop {
            if let Some((id, at, evaluate)) = pending.take() {
                if values.try_reserve(1).is_err() {
                    self.expr_incomplete = true;
                    self.error("IR001", at, "expression result capacity exceeded");
                    return;
                }
                let Some(node) = p.exprs.get(id.index()) else {
                    self.error("IR005", at, "invalid expression handle");
                    values.push(INVALID);
                    continue;
                };
                if self.seen_expr[id.index()] {
                    self.error("IR007", at, "expression cycle or multiple owners");
                    values.push(INVALID);
                    continue;
                }
                self.seen_expr[id.index()] = true;
                if stack.len() >= self.options.max_expr_depth || stack.try_reserve(1).is_err() {
                    self.expr_incomplete = true;
                    self.error(
                        "IR001",
                        node.span(),
                        "expression depth or capacity exceeded",
                    );
                    return;
                }
                stack.push(Frame {
                    node,
                    base: values.len(),
                    evaluate,
                });
            }
            let Some(frame) = stack.last() else { return };
            if let Some(child) = frame.node.child(values.len() - frame.base) {
                let skipped = match (frame.node, &values[frame.base..]) {
                    (
                        ExprNode::Binary {
                            op: BinaryOp::LogicalAnd,
                            ..
                        },
                        [lhs],
                    ) => lhs.truth == Some(false),
                    (
                        ExprNode::Binary {
                            op: BinaryOp::LogicalOr,
                            ..
                        },
                        [lhs],
                    ) => lhs.truth == Some(true),
                    _ => false,
                };
                pending = Some((child, frame.node.span(), frame.evaluate && !skipped));
                continue;
            }
            let Some(frame) = stack.pop() else { return };
            let is_root = stack.is_empty();
            let args = &values[frame.base..];
            let value = self.infer(frame.node, args, scope, expected, is_root, frame.evaluate);
            values.truncate(frame.base);
            if !is_root {
                values.push(value);
                continue;
            }
            let ty = value.ty;
            if ty == Ty::Invalid {
                return;
            }
            let at = frame.node.span();
            match expected {
                Expected::Condition if ty != Ty::Bool => {
                    self.error("IR014", at, "condition requires a boolean")
                }
                Expected::Angle if !ty.numeric() => {
                    self.error("IR014", at, "gate parameter requires a number")
                }
                Expected::Power if !ty.numeric() => {
                    self.error("IR018", at, "gate power requires a number")
                }
                Expected::Init(t) if ty != Ty::Bits(t) => match (t, frame.node) {
                    (ClassicalType::Bit, _) if ty == Ty::Bool => {}
                    (ClassicalType::BitReg(width), ExprNode::UnsignedInt(value, _))
                        if !value.exceeds_bit_width(width as usize) => {}
                    _ => self.error("IR014", at, "initializer type or width mismatch"),
                },
                _ => {}
            }
            return;
        }
    }

    fn infer<'a>(
        &mut self,
        node: &'a ExprNode,
        args: &[Value<'a>],
        scope: Scope,
        expected: Expected,
        is_root: bool,
        evaluate: bool,
    ) -> Value<'a> {
        if args.iter().any(|v| v.ty == Ty::Invalid) {
            return INVALID;
        }
        let span = node.span();
        let ty = match node {
            ExprNode::Bool(..) => Ty::Bool,
            ExprNode::Int(..) => Ty::Int,
            ExprNode::UnsignedInt(..) => Ty::UInt,
            ExprNode::Pi(_) => Ty::Real,
            ExprNode::Float(x, _) => {
                if !x.is_finite() && !self.options.allow_non_finite_const {
                    let code = if matches!(expected, Expected::Power) {
                        "IR018"
                    } else {
                        "IR017"
                    };
                    self.error(code, span, "non-finite expression literal");
                    return INVALID;
                }
                Ty::Real
            }
            ExprNode::GateParam(id, _) => match scope {
                Scope::Gate(n) if id.index() >= n => {
                    self.error("IR005", span, "invalid formal parameter");
                    return INVALID;
                }
                Scope::Gate(_) => Ty::Real,
                _ => {
                    self.error("IR009", span, "formal parameter outside gate");
                    return INVALID;
                }
            },
            ExprNode::Var(id, _) | ExprNode::Clbit(ClbitRef { var: id, .. }, _) => {
                let Some(var) = self.p.vars.get(id.index()) else {
                    self.error("IR005", span, "invalid variable handle");
                    return INVALID;
                };
                match scope {
                    Scope::Gate(_) => {
                        self.error("IR009", span, "classical read in gate");
                        return INVALID;
                    }
                    Scope::Init(limit) if id.index() >= limit => {
                        self.error(
                            "IR009",
                            span,
                            "initializer refers to current or later variable",
                        );
                        return INVALID;
                    }
                    _ => {}
                }
                if let ExprNode::Clbit(c, _) = node {
                    self.clbit(*c, span);
                    Ty::Bits(ClassicalType::Bit)
                } else {
                    Ty::Bits(var.ty)
                }
            }
            ExprNode::Unary { op, .. } => {
                let [Value { ty: a, .. }] = *args else {
                    return INVALID;
                };
                match op {
                    // UInt has no sign or fixed width for negation or complement.
                    UnaryOp::Neg if matches!(a, Ty::Int | Ty::Real) => a,
                    UnaryOp::BitNot if matches!(a, Ty::Int | Ty::Bits(_)) => a,
                    UnaryOp::LogicalNot if a == Ty::Bool => a,
                    _ => {
                        self.error("IR014", span, "invalid unary operand");
                        return INVALID;
                    }
                }
            }
            ExprNode::Binary { op, .. } => {
                let [a, b] = args else {
                    return INVALID;
                };
                let Some(result) = a.ty.binary(*op, b.ty) else {
                    self.error("IR014", span, "invalid binary operands");
                    return INVALID;
                };
                result
            }
            ExprNode::MathCall { func, .. } => {
                let Some(result) = Ty::math(*func, args, matches!(scope, Scope::Gate(_))) else {
                    self.error("IR022", span, "invalid math function arguments or scope");
                    return INVALID;
                };
                result
            }
        };
        let mut constant = None;
        let allow = self.options.allow_non_finite_const || matches!(scope, Scope::Gate(_));
        if evaluate && ty.numeric() {
            let operands = [
                args.first().and_then(|v| v.constant),
                args.get(1).and_then(|v| v.constant),
            ];
            // Wide population count converts decimal digits to binary limbs.
            // Charge once here, even when the literal is wrapped in abs().
            if matches!(
                node,
                ExprNode::MathCall {
                    func: MathFunc::Popcount,
                    ..
                }
            ) && let Some(numeric::Number::Wide(n)) = operands[0]
            {
                let chunks = n.as_str().len().div_ceil(9);
                let Some(left) = self.work_left.checked_sub(chunks.saturating_mul(chunks)) else {
                    self.error("IR001", span, "verification work limit exceeded");
                    return INVALID;
                };
                self.work_left = left;
            }
            // Type inference above accepts only nullary, unary and binary numeric nodes.
            let result = numeric::fold(node, &operands[..args.len()], allow);
            let code = if matches!(expected, Expected::Power) {
                "IR018"
            } else {
                "IR017"
            };
            match result {
                Err(err) => {
                    self.error(code, span, err.message);
                    return INVALID;
                }
                Ok(value) => constant = value,
            }
            if is_root
                && matches!(expected, Expected::Angle)
                && constant.is_some_and(|x| x.real(allow).is_none())
            {
                self.error(code, span, "non-finite constant angle");
                return INVALID;
            }
        }
        let truth = if evaluate && ty == Ty::Bool {
            let Ok(value) = truth(node, args, allow) else {
                self.error("IR017", span, "non-finite constant comparison operand");
                return INVALID;
            };
            value
        } else {
            None
        };
        Value {
            ty,
            constant,
            truth,
        }
    }
}
