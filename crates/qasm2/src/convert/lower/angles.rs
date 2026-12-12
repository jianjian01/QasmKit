//! Lower each use into a fresh expression tree. No recursive clone or evaluation.
use super::{Lower, Result, debit, fixed, narrow, push};
use crate as q;
use crate::convert::{ConversionLimitKind, ToIrError, reduce_phase};
use qasmkit_common::Span;
use qasmkit_ir::{self as ir, ExprId, ExprNode, Param};

#[derive(Clone, Copy)]
pub(super) enum Angle<'a> {
    Constant(&'a q::ConstAngle),
    Formal(&'a q::GateExpr),
}

enum Task<'a> {
    Formal(&'a q::GateExpr),
    Constant(&'a q::ResolvedConstExpr),
    Neg,
    Binary(q::BinaryOp),
    Math(q::MathFunc),
}

impl Lower<'_> {
    pub(super) fn node(&mut self, node: ExprNode) -> Result<ExprId> {
        let span = node.span();
        debit(&mut self.work, 1, span)?;
        let index = self.out.exprs.len();
        if index >= self.options.verify.max_expr_nodes {
            return Err(ToIrError::ResourceLimit {
                kind: ConversionLimitKind::ExprNodes,
                limit: self.options.verify.max_expr_nodes,
                span,
            });
        }
        let operands = match &node {
            ExprNode::Var(..) | ExprNode::GateParam(..) | ExprNode::Clbit(..) => 1,
            _ => node.child_count(),
        };
        debit(&mut self.operands, operands, span)?;
        let id = ExprId::new(narrow(index, span)?);
        push(&mut self.out.exprs, node, span)?;
        Ok(id)
    }

    pub(super) fn angle(&mut self, arg: Angle<'_>, span: Span) -> Result<Param> {
        match arg {
            Angle::Constant(c) => match c.value {
                Some(x) => Ok(Param::Float(x)),
                None if self.options.verify.allow_non_finite_const => {
                    self.tree(Task::Constant(&c.expr), c.span).map(Param::Expr)
                }
                None => Err(ToIrError::NonFiniteConstant { span: c.span }),
            },
            Angle::Formal(expr) => self.tree(Task::Formal(expr), span).map(Param::Expr),
        }
    }

    pub(super) fn linear(
        &mut self,
        args: &[Angle<'_>],
        terms: &[(usize, f64)],
        span: Span,
    ) -> Result<Param> {
        let mut sum = None;
        for &(i, k) in terms {
            let term = match self.angle(args[i], span)? {
                Param::Float(x) => Param::Float(k * x),
                Param::Expr(rhs) => {
                    let lhs = self.node(ExprNode::Float(k, span))?;
                    Param::Expr(self.node(ExprNode::Binary {
                        op: ir::BinaryOp::Mul,
                        lhs,
                        rhs,
                        span,
                    })?)
                }
            };
            sum = Some(match (sum, term) {
                (None, t) => t,
                (Some(Param::Float(a)), Param::Float(b)) => {
                    Param::Float(reduce_phase(a) + reduce_phase(b))
                }
                (Some(a), term) => {
                    let lhs = self.as_expr(a, span)?;
                    let rhs = self.as_expr(term, span)?;
                    Param::Expr(self.node(ExprNode::Binary {
                        op: ir::BinaryOp::Add,
                        lhs,
                        rhs,
                        span,
                    })?)
                }
            });
        }
        sum.ok_or(ToIrError::InternalInvariant {
            detail: "empty linear angle combination",
            span,
        })
    }
    fn as_expr(&mut self, p: Param, span: Span) -> Result<ExprId> {
        match p {
            Param::Expr(id) => Ok(id),
            Param::Float(x) => self.node(ExprNode::Float(x, span)),
        }
    }

    fn real(&mut self, raw: &str, span: Span) -> Result<ExprNode> {
        debit(&mut self.work, raw.len(), span)?;
        let value = raw
            .parse::<f64>()
            .map_err(|_| ToIrError::NonFiniteConstant { span })?;
        if !value.is_finite() && !self.options.verify.allow_non_finite_const {
            return Err(ToIrError::NonFiniteConstant { span });
        }
        Ok(ExprNode::Float(value, span))
    }

    fn tree(&mut self, root: Task<'_>, span: Span) -> Result<ExprId> {
        let mut tasks = fixed([root], span)?;
        let mut values = Vec::new();
        // Both frontend trees have identical arithmetic. Integer literals in
        // angle expressions are real-valued (in particular 1/2 is not zero).
        macro_rules! visit {
            ($value:expr, $kind:ident, $ty:ident $(, $extra:pat => $node:expr)?) => {{
                match $value {
                    $($extra => $node,)?
                    $ty::Real(raw) => self.real(raw, span)?,
                    $ty::Int(n) => self.real(n.as_str(), span)?,
                    $ty::Pi => ExprNode::Pi(span),
                    $ty::Unary { op, operand } => {
                        if *op == q::UnaryOp::Neg {
                            tasks.push(Task::Neg);
                        }
                        tasks.push(Task::$kind(operand));
                        continue;
                    }
                    $ty::Binary { op, lhs, rhs } => {
                        tasks.push(Task::Binary(*op));
                        tasks.push(Task::$kind(rhs));
                        tasks.push(Task::$kind(lhs));
                        continue;
                    }
                    $ty::MathCall { func, arg } => {
                        tasks.push(Task::Math(*func));
                        tasks.push(Task::$kind(arg));
                        continue;
                    }
                }
            }};
        }
        use q::{GateExpr, ResolvedConstExpr};
        while let Some(task) = tasks.pop() {
            debit(&mut self.work, 1, span)?;
            tasks
                .try_reserve(3)
                .map_err(|_| ToIrError::AllocationFailed { span })?;
            let node = match task {
                Task::Formal(expr) => {
                    visit!(expr, Formal, GateExpr,
                        GateExpr::Param(id) => ExprNode::GateParam(ir::GateParamId::new(id.as_u32()), span)
                    )
                }
                Task::Constant(expr) => visit!(expr, Constant, ResolvedConstExpr),
                Task::Neg => ExprNode::Unary {
                    op: ir::UnaryOp::Neg,
                    operand: values.pop().ok_or(ToIrError::InternalInvariant {
                        detail: "missing operand for unary negation",
                        span,
                    })?,
                    span,
                },
                Task::Binary(op) => {
                    let rhs = values.pop().ok_or(ToIrError::InternalInvariant {
                        detail: "missing rhs operand for binary expression",
                        span,
                    })?;
                    let lhs = values.pop().ok_or(ToIrError::InternalInvariant {
                        detail: "missing lhs operand for binary expression",
                        span,
                    })?;
                    let op = match op {
                        q::BinaryOp::Add => ir::BinaryOp::Add,
                        q::BinaryOp::Sub => ir::BinaryOp::Sub,
                        q::BinaryOp::Mul => ir::BinaryOp::Mul,
                        q::BinaryOp::Div => ir::BinaryOp::Div,
                        q::BinaryOp::Pow => ir::BinaryOp::Pow,
                    };
                    ExprNode::Binary { op, lhs, rhs, span }
                }
                Task::Math(f) => {
                    let func = match f {
                        q::MathFunc::Sin => ir::MathFunc::Sin,
                        q::MathFunc::Cos => ir::MathFunc::Cos,
                        q::MathFunc::Tan => ir::MathFunc::Tan,
                        q::MathFunc::Exp => ir::MathFunc::Exp,
                        q::MathFunc::Ln => ir::MathFunc::Ln,
                        q::MathFunc::Sqrt => ir::MathFunc::Sqrt,
                    };
                    ExprNode::MathCall {
                        func,
                        args: fixed(
                            [values.pop().ok_or(ToIrError::InternalInvariant {
                                detail: "missing argument for math call",
                                span,
                            })?],
                            span,
                        )?,
                        span,
                    }
                }
            };
            push(&mut values, self.node(node)?, span)?;
        }
        values.pop().ok_or(ToIrError::InternalInvariant {
            detail: "empty expression result stack",
            span,
        })
    }
}
