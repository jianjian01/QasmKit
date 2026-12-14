//! Iterative expression substitution, bounded constant folding, and pool transfer
//! for [`crate::inline_gates`].

use std::f64::consts::PI;

use qasmkit_common::Span;

use crate::power::{self, PowerClass};
use crate::{BinaryOp, ExprId, ExprNode, MathFunc, Param, UnaryOp};

use super::{InlineError, InlineLimitKind, Inliner};

/// Evaluated or substituted intermediate parameter value during inlining.
#[derive(Copy, Clone, Debug)]
pub(super) enum EvalVal {
    /// Known real constant.
    Float(f64),
    /// Known exact 64-bit signed integer constant (preserved intact for `Pow`).
    Int(i64),
    /// Expression tree rooted in [`ScratchExprPool`].
    Scratch(ExprId),
}

/// Immutable scratch nodes may share subexpressions. Materialization visits every
/// occurrence independently to produce a strict tree under the output budgets.
///
/// Nodes in this pool never leak into the output program unless explicitly
/// materialized into `out.exprs`, guaranteeing zero unowned expressions (`IR007`).
#[derive(Default)]
pub(super) struct ScratchExprPool {
    pub(super) nodes: Vec<ExprNode>,
    metadata: Vec<ScratchMeta>,
    // Each source read has its own scratch leaf. Sharing it during substitution
    // must still result in exactly one read in the emitted expression trees.
    pub(super) pending_reads: usize,
}

struct ScratchMeta {
    read_emitted: bool,
    depth: usize,
    real: bool,
    magnitude: Option<Magnitude>,
}

// Keep integer bounds exact until evaluation itself promotes an operand.
// Repeated f64 rounding could otherwise hide checked integer overflow.
#[derive(Clone, Copy)]
enum Magnitude {
    Int(i64),
    Real(f64),
}

impl Magnitude {
    fn as_real(self) -> f64 {
        match self {
            Self::Int(n) => n as f64,
            Self::Real(x) => x,
        }
    }
}

impl ScratchExprPool {
    // A gate body cannot write classical storage. Pure, total expressions can
    // therefore be substituted without dropping a possible runtime failure.
    // Compute each bound once, even when the scratch graph shares children.
    fn magnitude(&self, node: &ExprNode) -> Option<Magnitude> {
        use Magnitude::{Int, Real};
        let bound = |id: ExprId| self.metadata.get(id.index())?.magnitude;
        let m = match node {
            ExprNode::Int(n, _) => Int(n.checked_abs()?),
            ExprNode::Float(x, _) => Real(x.abs()),
            ExprNode::MathCall {
                func: MathFunc::Popcount,
                args,
                ..
            } => match self.get(*args.first()?)? {
                ExprNode::Var(..) => Int(i64::from(u32::MAX)),
                ExprNode::UnsignedInt(n, _) => {
                    Int(i64::try_from(n.as_str().len()).ok()?.checked_mul(4)?)
                }
                _ => return None,
            },
            ExprNode::MathCall {
                func: MathFunc::Sin | MathFunc::Cos,
                args,
                ..
            } => {
                bound(*args.first()?)?;
                Real(1.0)
            }
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => bound(*operand)?,
            ExprNode::Binary { op, lhs, rhs, .. } => {
                let a = bound(*lhs)?;
                let b = bound(*rhs)?;
                // Division requires the exact divisor, not just an upper bound.
                if *op == BinaryOp::Div
                    && !matches!(self.get(*rhs)?, ExprNode::Float(..) | ExprNode::Int(..))
                {
                    return None;
                }
                if let (Int(a), Int(b)) = (a, b) {
                    Int(match op {
                        BinaryOp::Add | BinaryOp::Sub => a.checked_add(b)?,
                        BinaryOp::Mul => a.checked_mul(b)?,
                        BinaryOp::Div => a.checked_div(b)?,
                        _ => return None,
                    })
                } else {
                    let (a, b) = (a.as_real(), b.as_real());
                    Real(match op {
                        BinaryOp::Add | BinaryOp::Sub => a + b,
                        BinaryOp::Mul => a * b,
                        BinaryOp::Div => a / b,
                        _ => return None,
                    })
                }
            }
            _ => return None,
        };
        match m {
            Real(x) if !x.is_finite() => None,
            _ => Some(m),
        }
    }

    pub(super) fn can_substitute(&self, value: EvalVal) -> bool {
        match value {
            EvalVal::Scratch(id) => self.metadata[id.index()].magnitude.is_some(),
            _ => true,
        }
    }

    fn is_real(&self, id: ExprId) -> bool {
        self.metadata.get(id.index()).is_some_and(|meta| meta.real)
    }

    // Only numeric roots can be bound to formal gate parameters. For verified
    // numeric expressions, arithmetic, abs and mod propagate real operands.
    fn real_result(&self, node: &ExprNode) -> bool {
        match node {
            ExprNode::Float(..) | ExprNode::Pi(_) | ExprNode::GateParam(..) => true,
            ExprNode::MathCall {
                func: MathFunc::Popcount,
                ..
            } => false,
            ExprNode::MathCall {
                func: MathFunc::Abs | MathFunc::Mod,
                ..
            }
            | ExprNode::Unary {
                op: UnaryOp::Neg, ..
            }
            | ExprNode::Binary {
                op:
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Rem
                    | BinaryOp::Pow,
                ..
            } => node.children().any(|id| self.is_real(id)),
            ExprNode::MathCall { .. } => true,
            _ => false,
        }
    }

    pub(super) fn depth(&self, id: ExprId) -> usize {
        self.metadata.get(id.index()).map_or(1, |meta| meta.depth)
    }

    pub(super) fn get(&self, id: ExprId) -> Option<&ExprNode> {
        self.nodes.get(id.index())
    }
}

impl Inliner<'_> {
    pub(super) fn push_scratch(
        &mut self,
        node: ExprNode,
        depth: usize,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        if depth > self.options.verify.max_expr_depth {
            return Err(InlineError::ResourceLimit {
                kind: InlineLimitKind::ExprDepth,
                limit: self.options.verify.max_expr_depth,
                span: call_span,
                definition_span: def_span,
            });
        }
        self.debit_work(1, call_span, def_span)?;
        self.debit_generated_exprs(1, call_span, def_span)?;

        let idx =
            u32::try_from(self.scratch.nodes.len()).map_err(|_| InlineError::ResourceLimit {
                kind: InlineLimitKind::GeneratedExprs,
                limit: self.options.max_generated_exprs,
                span: call_span,
                definition_span: def_span,
            })?;
        if idx == u32::MAX {
            return Err(InlineError::ResourceLimit {
                kind: InlineLimitKind::GeneratedExprs,
                limit: self.options.max_generated_exprs,
                span: call_span,
                definition_span: def_span,
            });
        }
        self.scratch
            .nodes
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        self.scratch
            .metadata
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        let real = self.scratch.real_result(&node);
        let magnitude = self.scratch.magnitude(&node);
        if matches!(node, ExprNode::Var(..) | ExprNode::Clbit(..)) {
            self.scratch.pending_reads += 1;
        }
        self.scratch.nodes.push(node);
        self.scratch.metadata.push(ScratchMeta {
            read_emitted: false,
            depth,
            real,
            magnitude,
        });
        Ok(ExprId::new(idx))
    }

    pub(super) fn scratch_id(
        &mut self,
        val: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        match val {
            EvalVal::Float(x) => {
                self.push_scratch(ExprNode::Float(x, call_span), 1, call_span, def_span)
            }
            EvalVal::Int(n) => {
                self.push_scratch(ExprNode::Int(n, call_span), 1, call_span, def_span)
            }
            EvalVal::Scratch(sid) => Ok(sid),
        }
    }

    fn try_const_f64(
        &self,
        val: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<Option<f64>, InlineError> {
        match val {
            EvalVal::Float(x) => Ok(Some(x)),
            EvalVal::Int(n) => Ok(Some(n as f64)),
            EvalVal::Scratch(sid) => match self.scratch.get(sid) {
                Some(ExprNode::UnsignedInt(u, _)) => match u.as_str().parse::<f64>() {
                    Ok(v) if v.is_finite() => Ok(Some(v)),
                    _ if self.options.verify.allow_non_finite_const => Ok(Some(f64::INFINITY)),
                    _ => Err(InlineError::NonFiniteConstant {
                        span: call_span,
                        definition_span: def_span,
                    }),
                },
                _ => Ok(None),
            },
        }
    }

    fn check_finite_real(
        &self,
        x: f64,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<f64, InlineError> {
        if !x.is_finite() && !self.options.verify.allow_non_finite_const {
            return Err(InlineError::NonFiniteConstant {
                span: call_span,
                definition_span: def_span,
            });
        }
        Ok(x)
    }

    /// Evaluates or substitutes a source [`Param`] under formal parameter bindings `env`.
    pub(super) fn eval_param_in_env(
        &mut self,
        param: Param,
        env: &[EvalVal],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        match param {
            Param::Float(x) => Ok(EvalVal::Float(
                self.check_finite_real(x, call_span, def_span)?,
            )),
            Param::Expr(id) => self.eval_src_in_env(id, env, call_span, def_span),
        }
    }

    /// Normalizes an [`EvalVal`] for use as a real gate angle argument, validating finiteness.
    pub(super) fn finalize_angle_val(
        &self,
        val: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        match val {
            EvalVal::Float(x) => Ok(EvalVal::Float(
                self.check_finite_real(x, call_span, def_span)?,
            )),
            EvalVal::Int(n) => Ok(EvalVal::Float(n as f64)),
            EvalVal::Scratch(_) => match self.try_const_f64(val, call_span, def_span)? {
                Some(x) => Ok(EvalVal::Float(
                    self.check_finite_real(x, call_span, def_span)?,
                )),
                None => Ok(val),
            },
        }
    }

    /// Iteratively evaluates/substitutes a source expression tree `root` in `self.src.exprs()`
    /// under `env`, folding closed signed integer and real subexpressions and checking finiteness.
    pub(super) fn eval_src_in_env(
        &mut self,
        root: ExprId,
        env: &[EvalVal],
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        enum Task {
            Visit(ExprId),
            Unary(UnaryOp, Span),
            Binary(ExprId, BinaryOp, Span),
            Math(MathFunc, usize, Span),
        }

        let mut tasks = Vec::new();
        let mut vals: Vec<EvalVal> = Vec::new();
        tasks
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        tasks.push(Task::Visit(root));

        while let Some(task) = tasks.pop() {
            match task {
                Task::Visit(id) => {
                    self.debit_work(1, call_span, def_span)?;
                    let Some(node) = self.src.expr(id) else {
                        return Err(InlineError::AllocationFailed { span: call_span });
                    };
                    match node {
                        ExprNode::Float(x, _) => {
                            let x = self.check_finite_real(*x, call_span, def_span)?;
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Float(x));
                        }
                        ExprNode::Pi(_) => {
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Float(PI));
                        }
                        ExprNode::Int(n, _) => {
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Int(*n));
                        }
                        ExprNode::UnsignedInt(u, s) => {
                            self.debit_work(u.as_str().len(), call_span, def_span)?;
                            let cloned = u
                                .try_clone()
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            let sid = self.push_scratch(
                                ExprNode::UnsignedInt(cloned, *s),
                                1,
                                call_span,
                                def_span,
                            )?;
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Scratch(sid));
                        }
                        ExprNode::Bool(b, s) => {
                            let sid =
                                self.push_scratch(ExprNode::Bool(*b, *s), 1, call_span, def_span)?;
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Scratch(sid));
                        }
                        ExprNode::Var(v, s) => {
                            let sid =
                                self.push_scratch(ExprNode::Var(*v, *s), 1, call_span, def_span)?;
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Scratch(sid));
                        }
                        ExprNode::Clbit(c, s) => {
                            let sid =
                                self.push_scratch(ExprNode::Clbit(*c, *s), 1, call_span, def_span)?;
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(EvalVal::Scratch(sid));
                        }
                        ExprNode::GateParam(pid, _) => {
                            let Some(&bound) = env.get(pid.index()) else {
                                return Err(InlineError::AllocationFailed { span: call_span });
                            };
                            let val = match bound {
                                EvalVal::Float(x) => EvalVal::Float(x),
                                EvalVal::Int(n) => EvalVal::Float(n as f64),
                                // Preserve the real type of a formal even when the actual
                                // is a non-folded integer tree (e.g. popcount(c)).
                                EvalVal::Scratch(sid) if !self.scratch.is_real(sid) => {
                                    let lhs = self.push_scratch(
                                        ExprNode::Float(1.0, call_span),
                                        1,
                                        call_span,
                                        def_span,
                                    )?;
                                    let depth = self.scratch.depth(sid).saturating_add(1);
                                    EvalVal::Scratch(self.push_scratch(
                                        ExprNode::Binary {
                                            op: BinaryOp::Mul,
                                            lhs,
                                            rhs: sid,
                                            span: call_span,
                                        },
                                        depth,
                                        call_span,
                                        def_span,
                                    )?)
                                }
                                EvalVal::Scratch(_) => bound,
                            };
                            vals.try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            vals.push(val);
                        }
                        ExprNode::Unary { op, operand, span } => {
                            tasks
                                .try_reserve(2)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::Unary(*op, *span));
                            tasks.push(Task::Visit(*operand));
                        }
                        ExprNode::Binary { op, lhs, rhs, span } => {
                            tasks
                                .try_reserve(3)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::Binary(id, *op, *span));
                            tasks.push(Task::Visit(*rhs));
                            tasks.push(Task::Visit(*lhs));
                        }
                        ExprNode::MathCall { func, args, span } => {
                            tasks
                                .try_reserve(args.len().saturating_add(1))
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::Math(*func, args.len(), *span));
                            for &arg in args.iter().rev() {
                                tasks.push(Task::Visit(arg));
                            }
                        }
                    }
                }
                Task::Unary(op, span) => {
                    let arg = vals
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let res = match (op, arg) {
                        (UnaryOp::Neg, EvalVal::Float(x)) => {
                            EvalVal::Float(self.check_finite_real(-x, call_span, def_span)?)
                        }
                        (UnaryOp::BitNot, EvalVal::Int(n)) => EvalVal::Int(!n),
                        (UnaryOp::Neg, EvalVal::Int(n)) if n != i64::MIN => EvalVal::Int(-n),
                        _ => {
                            let operand = self.scratch_id(arg, call_span, def_span)?;
                            let depth = self.scratch.depth(operand).saturating_add(1);
                            let sid = self.push_scratch(
                                ExprNode::Unary { op, operand, span },
                                depth,
                                call_span,
                                def_span,
                            )?;
                            EvalVal::Scratch(sid)
                        }
                    };
                    vals.push(res);
                }
                Task::Binary(id, op, span) => {
                    let rhs = vals
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let lhs = vals
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let real_arith = matches!(
                        op,
                        BinaryOp::Add
                            | BinaryOp::Sub
                            | BinaryOp::Mul
                            | BinaryOp::Div
                            | BinaryOp::Rem
                            | BinaryOp::Pow
                    ) && (matches!(lhs, EvalVal::Float(_))
                        || matches!(rhs, EvalVal::Float(_)));

                    // Preserve checked integer semantics until the actual is
                    // bound to a real formal, including remainder and power.
                    let folded = if let (EvalVal::Int(a), EvalVal::Int(b)) = (lhs, rhs) {
                        let node = self
                            .src
                            .expr(id)
                            .ok_or(InlineError::UnsupportedArgument { span })?;
                        let args = [Some(&ExprNode::Int(a, span)), Some(&ExprNode::Int(b, span))];
                        match node.fold_numeric(&args) {
                            Ok(Some(ExprNode::Int(value, _))) => Some(EvalVal::Int(value)),
                            _ => return Err(InlineError::UnsupportedArgument { span }),
                        }
                    } else if real_arith {
                        if let (Some(a), Some(b)) = (
                            self.try_const_f64(lhs, call_span, def_span)?,
                            self.try_const_f64(rhs, call_span, def_span)?,
                        ) {
                            let v = match op {
                                BinaryOp::Add => a + b,
                                BinaryOp::Sub => a - b,
                                BinaryOp::Mul => a * b,
                                BinaryOp::Div => a / b,
                                BinaryOp::Rem => a % b,
                                BinaryOp::Pow => a.powf(b),
                                _ => unreachable!(),
                            };
                            Some(EvalVal::Float(
                                self.check_finite_real(v, call_span, def_span)?,
                            ))
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let res = match folded {
                        Some(v) => v,
                        None => {
                            let l = self.scratch_id(lhs, call_span, def_span)?;
                            let r = self.scratch_id(rhs, call_span, def_span)?;
                            let depth = self
                                .scratch
                                .depth(l)
                                .max(self.scratch.depth(r))
                                .saturating_add(1);
                            let sid = self.push_scratch(
                                ExprNode::Binary {
                                    op,
                                    lhs: l,
                                    rhs: r,
                                    span,
                                },
                                depth,
                                call_span,
                                def_span,
                            )?;
                            EvalVal::Scratch(sid)
                        }
                    };
                    vals.push(res);
                }
                Task::Math(func, arity, span) => {
                    let start = vals.len().saturating_sub(arity);
                    let mut folded = None;
                    match func {
                        MathFunc::Sin
                        | MathFunc::Cos
                        | MathFunc::Tan
                        | MathFunc::Exp
                        | MathFunc::Ln
                        | MathFunc::Sqrt
                        | MathFunc::ArcSin
                        | MathFunc::ArcCos
                        | MathFunc::ArcTan
                        | MathFunc::Ceiling
                        | MathFunc::Floor
                            if arity == 1 =>
                        {
                            if let Some(x) = self.try_const_f64(vals[start], call_span, def_span)? {
                                let v = match func {
                                    MathFunc::Sin => x.sin(),
                                    MathFunc::Cos => x.cos(),
                                    MathFunc::Tan => x.tan(),
                                    MathFunc::Exp => x.exp(),
                                    MathFunc::Ln => x.ln(),
                                    MathFunc::Sqrt => x.sqrt(),
                                    MathFunc::ArcSin => x.asin(),
                                    MathFunc::ArcCos => x.acos(),
                                    MathFunc::ArcTan => x.atan(),
                                    MathFunc::Ceiling => x.ceil(),
                                    MathFunc::Floor => x.floor(),
                                    _ => unreachable!(),
                                };
                                folded = Some(EvalVal::Float(
                                    self.check_finite_real(v, call_span, def_span)?,
                                ));
                            }
                        }
                        MathFunc::Abs if arity == 1 => {
                            folded = match vals[start] {
                                EvalVal::Float(x) => Some(EvalVal::Float(x.abs())),
                                EvalVal::Int(n) => n.checked_abs().map(EvalVal::Int),
                                _ => None,
                            };
                        }
                        MathFunc::Mod if arity == 2 => {
                            if let (EvalVal::Int(a), EvalVal::Int(b)) =
                                (vals[start], vals[start + 1])
                            {
                                folded = a.checked_rem(b).map(EvalVal::Int);
                            } else if (matches!(vals[start], EvalVal::Float(_))
                                || matches!(vals[start + 1], EvalVal::Float(_)))
                                && let (Some(a), Some(b)) = (
                                    self.try_const_f64(vals[start], call_span, def_span)?,
                                    self.try_const_f64(vals[start + 1], call_span, def_span)?,
                                )
                            {
                                folded = Some(EvalVal::Float(self.check_finite_real(
                                    a.rem_euclid(b),
                                    call_span,
                                    def_span,
                                )?));
                            }
                        }
                        _ => {}
                    }

                    let res = if let Some(v) = folded {
                        vals.truncate(start);
                        v
                    } else {
                        let mut args = Vec::new();
                        args.try_reserve_exact(arity)
                            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                        let mut max_d = 0usize;
                        for &val in &vals[start..] {
                            let arg = self.scratch_id(val, call_span, def_span)?;
                            max_d = max_d.max(self.scratch.depth(arg));
                            args.push(arg);
                        }
                        vals.truncate(start);
                        let depth = max_d.saturating_add(1);
                        let sid = self.push_scratch(
                            ExprNode::MathCall { func, args, span },
                            depth,
                            call_span,
                            def_span,
                        )?;
                        EvalVal::Scratch(sid)
                    };
                    vals.push(res);
                }
            }
        }

        vals.pop()
            .ok_or(InlineError::AllocationFailed { span: call_span })
    }

    /// Classifies an [`EvalVal`] exponent using the shared [`crate::power`] rules.
    pub(super) fn classify_eval_power(&self, val: EvalVal) -> PowerClass {
        match val {
            EvalVal::Float(x) => power::classify_float(x),
            EvalVal::Int(n) => PowerClass::BoundedInteger(n),
            EvalVal::Scratch(sid) => power::classify_expr_slice(&self.scratch.nodes, sid),
        }
    }

    // ---- Real-valued arithmetic helpers on EvalVal for standard gate decomposition ----

    pub(super) fn param_neg(
        &mut self,
        v: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        match v {
            EvalVal::Float(x) => Ok(EvalVal::Float(
                self.check_finite_real(-x, call_span, def_span)?,
            )),
            EvalVal::Int(n) => Ok(EvalVal::Float(-(n as f64))),
            EvalVal::Scratch(sid) => {
                let operand = sid;
                let depth = self.scratch.depth(operand).saturating_add(1);
                let id = self.push_scratch(
                    ExprNode::Unary {
                        op: UnaryOp::Neg,
                        operand,
                        span: call_span,
                    },
                    depth,
                    call_span,
                    def_span,
                )?;
                Ok(EvalVal::Scratch(id))
            }
        }
    }

    pub(super) fn param_half(
        &mut self,
        v: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        match v {
            EvalVal::Float(x) => Ok(EvalVal::Float(self.check_finite_real(
                x * 0.5,
                call_span,
                def_span,
            )?)),
            EvalVal::Int(n) => Ok(EvalVal::Float((n as f64) * 0.5)),
            EvalVal::Scratch(sid) => {
                let lhs =
                    self.push_scratch(ExprNode::Float(0.5, call_span), 1, call_span, def_span)?;
                let rhs = sid;
                let depth = self.scratch.depth(rhs).saturating_add(1);
                let id = self.push_scratch(
                    ExprNode::Binary {
                        op: BinaryOp::Mul,
                        lhs,
                        rhs,
                        span: call_span,
                    },
                    depth,
                    call_span,
                    def_span,
                )?;
                Ok(EvalVal::Scratch(id))
            }
        }
    }

    pub(super) fn param_neg_half(
        &mut self,
        v: EvalVal,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<EvalVal, InlineError> {
        let half = self.param_half(v, call_span, def_span)?;
        self.param_neg(half, call_span, def_span)
    }

    // ---- Materialization into `self.out.exprs` ----

    fn push_out_expr(
        &mut self,
        node: ExprNode,
        depth: usize,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        if depth > self.options.verify.max_expr_depth {
            return Err(InlineError::ResourceLimit {
                kind: InlineLimitKind::ExprDepth,
                limit: self.options.verify.max_expr_depth,
                span: call_span,
                definition_span: def_span,
            });
        }
        self.debit_work(1, call_span, def_span)?;
        if self.out.exprs.len() >= self.options.verify.max_expr_nodes {
            return Err(InlineError::ResourceLimit {
                kind: InlineLimitKind::GeneratedExprs,
                limit: self.options.verify.max_expr_nodes,
                span: call_span,
                definition_span: def_span,
            });
        }
        let operands = match &node {
            ExprNode::Var(..) | ExprNode::GateParam(..) | ExprNode::Clbit(..) => 1,
            _ => node.child_count(),
        };
        self.debit_operands(operands, call_span, def_span)?;
        let idx = u32::try_from(self.out.exprs.len()).map_err(|_| InlineError::ResourceLimit {
            kind: InlineLimitKind::GeneratedExprs,
            limit: self.options.verify.max_expr_nodes,
            span: call_span,
            definition_span: def_span,
        })?;
        if idx == u32::MAX {
            return Err(InlineError::ResourceLimit {
                kind: InlineLimitKind::GeneratedExprs,
                limit: self.options.verify.max_expr_nodes,
                span: call_span,
                definition_span: def_span,
            });
        }
        self.out
            .exprs
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        self.out.exprs.push(node);
        Ok(ExprId::new(idx))
    }

    /// Copies a verified expression tree from `src` (`self.src.exprs()`) into `self.out.exprs`.
    pub(super) fn copy_src_expr_to_out(
        &mut self,
        root: ExprId,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        self.copy_pool_expr_to_out(true, root, call_span, def_span)
    }

    /// Copies a tree from `self.scratch.nodes` into `self.out.exprs`.
    pub(super) fn copy_scratch_expr_to_out(
        &mut self,
        root: ExprId,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        self.copy_pool_expr_to_out(false, root, call_span, def_span)
    }

    fn copy_pool_expr_to_out(
        &mut self,
        from_src: bool,
        root: ExprId,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<ExprId, InlineError> {
        enum Task {
            Visit(ExprId),
            BuildUnary(UnaryOp, Span),
            BuildBinary(BinaryOp, Span),
            BuildMath(MathFunc, usize, Span),
        }

        let mut tasks = Vec::new();
        let mut results: Vec<(ExprId, usize)> = Vec::new();
        tasks
            .try_reserve(1)
            .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
        tasks.push(Task::Visit(root));

        while let Some(task) = tasks.pop() {
            match task {
                Task::Visit(id) => {
                    self.debit_work(1, call_span, def_span)?;
                    if !from_src {
                        self.debit_generated_exprs(1, call_span, def_span)?;
                    }
                    let pool = if from_src {
                        self.src.exprs()
                    } else {
                        &self.scratch.nodes
                    };
                    let Some(node) = pool.get(id.index()) else {
                        return Err(InlineError::AllocationFailed { span: call_span });
                    };
                    if !from_src && matches!(node, ExprNode::Var(..) | ExprNode::Clbit(..)) {
                        let meta = &mut self.scratch.metadata[id.index()];
                        if meta.read_emitted {
                            return Err(InlineError::UnsupportedArgument { span: call_span });
                        }
                        meta.read_emitted = true;
                        self.scratch.pending_reads -= 1;
                    }
                    match node {
                        ExprNode::Bool(v, s) => {
                            let (v, s) = (*v, *s);
                            let out_id =
                                self.push_out_expr(ExprNode::Bool(v, s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Int(v, s) => {
                            let (v, s) = (*v, *s);
                            let out_id =
                                self.push_out_expr(ExprNode::Int(v, s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Float(v, s) => {
                            let (v, s) = (*v, *s);
                            let out_id =
                                self.push_out_expr(ExprNode::Float(v, s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Pi(s) => {
                            let s = *s;
                            let out_id =
                                self.push_out_expr(ExprNode::Pi(s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Var(v, s) => {
                            let (v, s) = (*v, *s);
                            let out_id =
                                self.push_out_expr(ExprNode::Var(v, s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Clbit(c, s) => {
                            let (c, s) = (*c, *s);
                            let out_id =
                                self.push_out_expr(ExprNode::Clbit(c, s), 1, call_span, def_span)?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::GateParam(p, s) => {
                            let (p, s) = (*p, *s);
                            let out_id = self.push_out_expr(
                                ExprNode::GateParam(p, s),
                                1,
                                call_span,
                                def_span,
                            )?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::UnsignedInt(u, s) => {
                            let (digits, s) = (u.as_str().len(), *s);
                            self.debit_work(digits, call_span, def_span)?;
                            let node = if from_src {
                                self.src.expr(id)
                            } else {
                                self.scratch.get(id)
                            };
                            let Some(ExprNode::UnsignedInt(u, _)) = node else {
                                return Err(InlineError::AllocationFailed { span: call_span });
                            };
                            let cloned = u
                                .try_clone()
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            let out_id = self.push_out_expr(
                                ExprNode::UnsignedInt(cloned, s),
                                1,
                                call_span,
                                def_span,
                            )?;
                            results
                                .try_reserve(1)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            results.push((out_id, 1));
                        }
                        ExprNode::Unary { op, operand, span } => {
                            let (op, operand, span) = (*op, *operand, *span);
                            tasks
                                .try_reserve(2)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::BuildUnary(op, span));
                            tasks.push(Task::Visit(operand));
                        }
                        ExprNode::Binary { op, lhs, rhs, span } => {
                            let (op, lhs, rhs, span) = (*op, *lhs, *rhs, *span);
                            tasks
                                .try_reserve(3)
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::BuildBinary(op, span));
                            tasks.push(Task::Visit(rhs));
                            tasks.push(Task::Visit(lhs));
                        }
                        ExprNode::MathCall { func, args, span } => {
                            let (func, arity, span) = (*func, args.len(), *span);
                            tasks
                                .try_reserve(arity.saturating_add(1))
                                .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                            tasks.push(Task::BuildMath(func, arity, span));
                            for &arg in args.iter().rev() {
                                tasks.push(Task::Visit(arg));
                            }
                        }
                    }
                }
                Task::BuildUnary(op, span) => {
                    let (operand, d) = results
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let depth = d.saturating_add(1);
                    let out_id = self.push_out_expr(
                        ExprNode::Unary { op, operand, span },
                        depth,
                        call_span,
                        def_span,
                    )?;
                    results.push((out_id, depth));
                }
                Task::BuildBinary(op, span) => {
                    let (rhs, dr) = results
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let (lhs, dl) = results
                        .pop()
                        .ok_or(InlineError::AllocationFailed { span: call_span })?;
                    let depth = dl.max(dr).saturating_add(1);
                    let out_id = self.push_out_expr(
                        ExprNode::Binary { op, lhs, rhs, span },
                        depth,
                        call_span,
                        def_span,
                    )?;
                    results.push((out_id, depth));
                }
                Task::BuildMath(func, arity, span) => {
                    let start = results.len().saturating_sub(arity);
                    let mut args = Vec::new();
                    args.try_reserve_exact(arity)
                        .map_err(|_| InlineError::AllocationFailed { span: call_span })?;
                    let mut max_d = 0usize;
                    for &(arg_id, d) in &results[start..] {
                        args.push(arg_id);
                        max_d = max_d.max(d);
                    }
                    results.truncate(start);
                    let depth = max_d.saturating_add(1);
                    let out_id = self.push_out_expr(
                        ExprNode::MathCall { func, args, span },
                        depth,
                        call_span,
                        def_span,
                    )?;
                    results.push((out_id, depth));
                }
            }
        }

        results
            .pop()
            .map(|(id, _)| id)
            .ok_or(InlineError::AllocationFailed { span: call_span })
    }

    /// Materializes an [`EvalVal`] into a final [`Param`] owned by `self.out`.
    pub(super) fn materialize_eval_val(
        &mut self,
        val: EvalVal,
        preserve_int: bool,
        call_span: Span,
        def_span: Option<Span>,
    ) -> Result<Param, InlineError> {
        match val {
            EvalVal::Float(x) => Ok(Param::Float(x)),
            EvalVal::Int(n) => {
                if preserve_int {
                    let id =
                        self.push_out_expr(ExprNode::Int(n, call_span), 1, call_span, def_span)?;
                    Ok(Param::Expr(id))
                } else {
                    Ok(Param::Float(n as f64))
                }
            }
            EvalVal::Scratch(sid) => {
                let out_id = self.copy_scratch_expr_to_out(sid, call_span, def_span)?;
                Ok(Param::Expr(out_id))
            }
        }
    }
}
