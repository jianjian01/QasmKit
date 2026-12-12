//! Ergonomic synthetic AST builders for OpenQASM 2 programs.
//!
//! Every node constructed by this module carries [`Span::DUMMY`]. Builders do
//! not perform implicit syntax or semantic validation:
//! - Passing malformed raw fields (such as `"BadName"`, `"01"`, or `"NaN"`) directly
//!   to [`crate::analyze_program`] returns `has_errors() == false` with empty
//!   diagnostics and `verified() == None` (`into_verified()` returns `Err(vec![])`).
//!   Call [`crate::emit_program`] first when you want structured [`crate::EmitError`]
//!   diagnostics for synthetic AST fields.
//! - [`Expr`] (along with [`crate::resolved::ResolvedConstExpr`] and
//!   [`crate::resolved::GateExpr`]) drops iteratively, and [`crate::emit_program`]
//!   prints expressions iteratively; however, `Clone`, `PartialEq`, and
//!   [`crate::analyze_program`] expression checking still recurse with the realized
//!   tree depth.

use qasmkit_common::{Span, Version};

use crate::ast::{
    Argument, BinaryOp, CxGateOp, Expr, GateCallOp, GateDecl, GateOp, Ident, IfCondition,
    IntLiteral, MathFunc, OpaqueDecl, Program, QOp, RealLiteral, Stmt, UGateOp, UnaryOp,
    VersionHeader,
};

/// Imperative builder producing an owned [`Program`] stamped with `OPENQASM 2.0;`.
///
/// # Examples
///
/// ```
/// use qasmkit_qasm2::{Argument, Expr, ProgramBuilder, emit};
///
/// let mut b = ProgramBuilder::new();
/// b.include("qelib1.inc")
///     .qreg("q", 2)
///     .creg("c", 2)
///     .call("h", vec![], vec![Argument::indexed("q", 0)])
///     .call(
///         "rz",
///         vec![Expr::div(Expr::pi_lit(), Expr::int(2))],
///         vec![Argument::indexed("q", 0)],
///     )
///     .call("cx", vec![], vec![Argument::indexed("q", 0), Argument::indexed("q", 1)])
///     .measure(Argument::reg("q"), Argument::reg("c"));
///
/// let qasm = emit(&b.build()).unwrap();
/// assert!(qasm.contains("rz(pi / 2) q[0];"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramBuilder {
    statements: Vec<Stmt>,
}

impl ProgramBuilder {
    /// Creates an empty builder whose [`ProgramBuilder::build`] emits `OPENQASM 2.0;`.
    pub fn new() -> Self {
        Self {
            statements: Vec::new(),
        }
    }

    /// Creates a builder pre-populated with existing top-level statements.
    pub fn from_statements(statements: Vec<Stmt>) -> Self {
        Self { statements }
    }

    /// Returns the number of statements currently appended to this builder.
    pub fn len(&self) -> usize {
        self.statements.len()
    }

    /// Returns `true` if no statements have been appended yet.
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty()
    }

    /// Borrows the statements accumulated so far.
    pub fn statements(&self) -> &[Stmt] {
        &self.statements
    }

    /// Mutably borrows the statement buffer for direct inspection or transformation.
    pub fn statements_mut(&mut self) -> &mut Vec<Stmt> {
        &mut self.statements
    }

    /// Appends an `include "<path>";` directive.
    pub fn include(&mut self, path: impl Into<String>) -> &mut Self {
        self.statements.push(Stmt::Include {
            path: path.into(),
            path_span: Span::DUMMY,
            span: Span::DUMMY,
        });
        self
    }

    /// Appends a `qreg <name>[<size>];` declaration.
    pub fn qreg(&mut self, name: impl Into<String>, size: usize) -> &mut Self {
        self.statements.push(Stmt::QReg {
            name: synthetic_ident(name),
            size: synthetic_int(size.to_string()),
            span: Span::DUMMY,
        });
        self
    }

    /// Appends a `creg <name>[<size>];` declaration.
    pub fn creg(&mut self, name: impl Into<String>, size: usize) -> &mut Self {
        self.statements.push(Stmt::CReg {
            name: synthetic_ident(name),
            size: synthetic_int(size.to_string()),
            span: Span::DUMMY,
        });
        self
    }

    /// Appends a user-defined `gate` declaration whose body is populated via `build_body`.
    pub fn gate(
        &mut self,
        name: impl Into<String>,
        params: &[&str],
        qubits: &[&str],
        build_body: impl FnOnce(&mut GateBodyBuilder),
    ) -> &mut Self {
        let mut body = GateBodyBuilder { ops: Vec::new() };
        build_body(&mut body);
        self.statements.push(Stmt::Gate(GateDecl {
            name: synthetic_ident(name),
            params: params.iter().copied().map(synthetic_ident).collect(),
            has_param_parens: !params.is_empty(),
            qubits: qubits.iter().copied().map(synthetic_ident).collect(),
            body: body.ops,
            span: Span::DUMMY,
        }));
        self
    }

    /// Appends an `opaque` gate declaration.
    pub fn opaque(
        &mut self,
        name: impl Into<String>,
        params: &[&str],
        qubits: &[&str],
    ) -> &mut Self {
        self.statements.push(Stmt::Opaque(OpaqueDecl {
            name: synthetic_ident(name),
            params: params.iter().copied().map(synthetic_ident).collect(),
            has_param_parens: !params.is_empty(),
            qubits: qubits.iter().copied().map(synthetic_ident).collect(),
            span: Span::DUMMY,
        }));
        self
    }

    /// Appends a built-in `U(theta, phi, lambda) target;` operation.
    pub fn u(&mut self, theta: Expr, phi: Expr, lambda: Expr, target: Argument) -> &mut Self {
        self.statements
            .push(Stmt::QOp(QOp::u(theta, phi, lambda, target)));
        self
    }

    /// Appends a built-in `CX control, target;` operation.
    pub fn cx(&mut self, control: Argument, target: Argument) -> &mut Self {
        self.statements.push(Stmt::QOp(QOp::cx(control, target)));
        self
    }

    /// Appends a gate invocation statement.
    pub fn call(
        &mut self,
        name: impl Into<String>,
        params: Vec<Expr>,
        qubits: Vec<Argument>,
    ) -> &mut Self {
        self.statements
            .push(Stmt::QOp(QOp::call(name, params, qubits)));
        self
    }

    /// Appends a `measure qubit -> clbit;` operation.
    pub fn measure(&mut self, qubit: Argument, clbit: Argument) -> &mut Self {
        self.statements.push(Stmt::QOp(QOp::measure(qubit, clbit)));
        self
    }

    /// Appends a `reset target;` operation.
    pub fn reset(&mut self, target: Argument) -> &mut Self {
        self.statements.push(Stmt::QOp(QOp::reset(target)));
        self
    }

    /// Appends a `barrier <qubits>;` statement.
    pub fn barrier(&mut self, qubits: Vec<Argument>) -> &mut Self {
        self.statements.push(Stmt::Barrier {
            qubits,
            span: Span::DUMMY,
        });
        self
    }

    /// Appends a lenient empty `barrier;` statement covering all previously declared
    /// quantum registers during relaxed semantic analysis.
    ///
    /// Note that [`crate::emit_program`] rejects unexpanded empty `barrier;` statements
    /// with [`crate::EmitError::EmptyBarrier`]; analyze under relaxed mode and use
    /// [`crate::emit_resolved`] if you need to materialize them as strict OpenQASM 2.0.
    pub fn barrier_all(&mut self) -> &mut Self {
        self.barrier(Vec::new())
    }

    /// Appends a redundant empty `;` statement.
    pub fn empty_stmt(&mut self) -> &mut Self {
        self.statements.push(Stmt::Empty(Span::DUMMY));
        self
    }

    /// Appends a classically conditioned `if (<register> == <value>) <op>` statement.
    pub fn if_eq(&mut self, register: impl Into<String>, value: u64, op: QOp) -> &mut Self {
        self.if_eq_raw(register, value.to_string(), op)
    }

    /// Appends a classically conditioned `if (<register> == <value>) <op>` statement
    /// using raw decimal text (for values exceeding `u64::MAX`).
    pub fn if_eq_raw(
        &mut self,
        register: impl Into<String>,
        value: impl Into<String>,
        op: QOp,
    ) -> &mut Self {
        self.statements.push(Stmt::If {
            condition: IfCondition {
                register: synthetic_ident(register),
                value: synthetic_int(value),
                span: Span::DUMMY,
            },
            op: Box::new(op),
            span: Span::DUMMY,
        });
        self
    }

    /// Appends an arbitrary pre-built top-level statement.
    pub fn stmt(&mut self, stmt: Stmt) -> &mut Self {
        self.statements.push(stmt);
        self
    }

    /// Consumes the builder and returns the constructed [`Program`].
    pub fn build(self) -> Program {
        Program {
            version: Some(VersionHeader {
                raw: "2.0".to_owned(),
                version: Some(Version::new(2, 0)),
                span: Span::DUMMY,
            }),
            statements: self.statements,
            span: Span::DUMMY,
        }
    }

    /// Consumes the builder and returns only the accumulated top-level statements
    /// (useful for constructing include-file bodies or passing directly to
    /// [`crate::analyze_program`]).
    pub fn build_statements(self) -> Vec<Stmt> {
        self.statements
    }
}

impl Default for ProgramBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Builder passed to [`ProgramBuilder::gate`] for populating a gate declaration body.
///
/// Only operations syntactically permitted inside OpenQASM 2 `gate` bodies are
/// exposed, and qubit operands are restricted to bare parameter identifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateBodyBuilder {
    ops: Vec<GateOp>,
}

impl GateBodyBuilder {
    /// Returns the number of operations currently appended to this gate body.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Returns `true` if no operations have been appended yet.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Borrows the operations accumulated so far.
    pub fn ops(&self) -> &[GateOp] {
        &self.ops
    }

    /// Mutably borrows the operation buffer for direct inspection or transformation.
    pub fn ops_mut(&mut self) -> &mut Vec<GateOp> {
        &mut self.ops
    }

    /// Appends an arbitrary pre-built [`GateOp`].
    pub fn op(&mut self, op: GateOp) -> &mut Self {
        self.ops.push(op);
        self
    }

    /// Appends a built-in `U(theta, phi, lambda) target;` gate-body operation.
    pub fn u(&mut self, theta: Expr, phi: Expr, lambda: Expr, target: &str) -> &mut Self {
        self.ops.push(GateOp::UGate(UGateOp {
            params: vec![theta, phi, lambda],
            target: Argument::reg(target),
            span: Span::DUMMY,
        }));
        self
    }

    /// Appends a built-in `CX control, target;` gate-body operation.
    pub fn cx(&mut self, control: &str, target: &str) -> &mut Self {
        self.ops.push(GateOp::CxGate(CxGateOp {
            control: Argument::reg(control),
            target: Argument::reg(target),
            span: Span::DUMMY,
        }));
        self
    }

    /// Appends a gate call targeting formal qubit parameter names.
    pub fn call(
        &mut self,
        name: impl Into<String>,
        params: Vec<Expr>,
        qubits: &[&str],
    ) -> &mut Self {
        let has_param_parens = !params.is_empty();
        self.ops.push(GateOp::GateCall(GateCallOp {
            name: synthetic_ident(name),
            params,
            has_param_parens,
            qubits: qubits.iter().copied().map(Argument::reg).collect(),
            span: Span::DUMMY,
        }));
        self
    }

    /// Appends a `barrier` targeting formal qubit parameter names.
    pub fn barrier(&mut self, qubits: &[&str]) -> &mut Self {
        self.ops.push(GateOp::Barrier {
            qubits: qubits.iter().copied().map(synthetic_ident).collect(),
            span: Span::DUMMY,
        });
        self
    }

    /// Appends a lenient empty `barrier;` targeting all formal qubit parameters
    /// of the enclosing gate during relaxed semantic analysis.
    pub fn barrier_all(&mut self) -> &mut Self {
        self.barrier(&[])
    }
}

impl Argument {
    /// Builds a whole-register operand `<name>` with [`Span::DUMMY`].
    pub fn reg(name: impl Into<String>) -> Self {
        Self::Register {
            name: synthetic_ident(name),
            span: Span::DUMMY,
        }
    }

    /// Builds an indexed register element `<name>[<index>]` with [`Span::DUMMY`].
    pub fn indexed(name: impl Into<String>, index: usize) -> Self {
        Self::Indexed {
            name: synthetic_ident(name),
            index: synthetic_int(index.to_string()),
            span: Span::DUMMY,
        }
    }
}

impl QOp {
    /// Builds a `U(theta, phi, lambda) target;` operation with [`Span::DUMMY`].
    pub fn u(theta: Expr, phi: Expr, lambda: Expr, target: Argument) -> Self {
        Self::UGate(UGateOp {
            params: vec![theta, phi, lambda],
            target,
            span: Span::DUMMY,
        })
    }

    /// Builds a `CX control, target;` operation with [`Span::DUMMY`].
    pub fn cx(control: Argument, target: Argument) -> Self {
        Self::CxGate(CxGateOp {
            control,
            target,
            span: Span::DUMMY,
        })
    }

    /// Builds a gate call operation with [`Span::DUMMY`].
    pub fn call(name: impl Into<String>, params: Vec<Expr>, qubits: Vec<Argument>) -> Self {
        let has_param_parens = !params.is_empty();
        Self::GateCall(GateCallOp {
            name: synthetic_ident(name),
            params,
            has_param_parens,
            qubits,
            span: Span::DUMMY,
        })
    }

    /// Builds a `measure qubit -> clbit;` operation with [`Span::DUMMY`].
    pub fn measure(qubit: Argument, clbit: Argument) -> Self {
        Self::Measure {
            qubit,
            clbit,
            span: Span::DUMMY,
        }
    }

    /// Builds a `reset target;` operation with [`Span::DUMMY`].
    pub fn reset(target: Argument) -> Self {
        Self::Reset {
            target,
            span: Span::DUMMY,
        }
    }
}

impl Expr {
    /// Builds an unsigned decimal integer literal expression with [`Span::DUMMY`].
    pub fn int(value: u64) -> Self {
        Self::int_raw(value.to_string())
    }

    /// Builds a raw decimal integer literal expression with [`Span::DUMMY`].
    pub fn int_raw(raw: impl Into<String>) -> Self {
        Self::Int(synthetic_int(raw))
    }

    /// Builds a real expression from a finite `f64`, returning `None` for `NaN` or `±inf`.
    ///
    /// Because OpenQASM 2 real literal tokens are unsigned and strictly require a
    /// decimal point, `-0.0` is normalized to `0.0`, negative finite non-zero values
    /// are wrapped in unary negation over a positive literal, and compact decimal /
    /// scientific forms always include a `.`.
    pub fn real(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        if value == 0.0 {
            return Some(Self::real_raw("0.0"));
        }
        let lit = Self::real_raw(format_strict_positive_f64(value.abs()));
        if value.is_sign_negative() {
            Some(Self::neg(lit))
        } else {
            Some(lit)
        }
    }

    /// Builds a raw floating-point literal expression with [`Span::DUMMY`].
    pub fn real_raw(raw: impl Into<String>) -> Self {
        Self::Real(RealLiteral {
            raw: raw.into(),
            span: Span::DUMMY,
        })
    }

    /// Builds the `pi` constant expression with [`Span::DUMMY`].
    pub const fn pi_lit() -> Self {
        Self::Pi(Span::DUMMY)
    }

    /// Builds an identifier reference expression with [`Span::DUMMY`].
    pub fn ident(name: impl Into<String>) -> Self {
        Self::Ident(synthetic_ident(name))
    }

    /// Builds a unary negation `-operand` with [`Span::DUMMY`].
    #[allow(clippy::should_implement_trait)]
    pub fn neg(operand: Self) -> Self {
        Self::Unary {
            op: UnaryOp::Neg,
            operand: Box::new(operand),
            span: Span::DUMMY,
        }
    }

    /// Builds an addition `lhs + rhs` with [`Span::DUMMY`].
    #[allow(clippy::should_implement_trait)]
    pub fn add(lhs: Self, rhs: Self) -> Self {
        binary(BinaryOp::Add, lhs, rhs)
    }

    /// Builds a subtraction `lhs - rhs` with [`Span::DUMMY`].
    #[allow(clippy::should_implement_trait)]
    pub fn sub(lhs: Self, rhs: Self) -> Self {
        binary(BinaryOp::Sub, lhs, rhs)
    }

    /// Builds a multiplication `lhs * rhs` with [`Span::DUMMY`].
    #[allow(clippy::should_implement_trait)]
    pub fn mul(lhs: Self, rhs: Self) -> Self {
        binary(BinaryOp::Mul, lhs, rhs)
    }

    /// Builds a division `lhs / rhs` with [`Span::DUMMY`].
    #[allow(clippy::should_implement_trait)]
    pub fn div(lhs: Self, rhs: Self) -> Self {
        binary(BinaryOp::Div, lhs, rhs)
    }

    /// Builds an exponentiation `lhs ^ rhs` with [`Span::DUMMY`].
    pub fn pow(lhs: Self, rhs: Self) -> Self {
        binary(BinaryOp::Pow, lhs, rhs)
    }

    /// Builds `sin(arg)` with [`Span::DUMMY`].
    pub fn sin(arg: Self) -> Self {
        math_call(MathFunc::Sin, arg)
    }

    /// Builds `cos(arg)` with [`Span::DUMMY`].
    pub fn cos(arg: Self) -> Self {
        math_call(MathFunc::Cos, arg)
    }

    /// Builds `tan(arg)` with [`Span::DUMMY`].
    pub fn tan(arg: Self) -> Self {
        math_call(MathFunc::Tan, arg)
    }

    /// Builds `exp(arg)` with [`Span::DUMMY`].
    pub fn exp(arg: Self) -> Self {
        math_call(MathFunc::Exp, arg)
    }

    /// Builds `ln(arg)` with [`Span::DUMMY`].
    pub fn ln(arg: Self) -> Self {
        math_call(MathFunc::Ln, arg)
    }

    /// Builds `sqrt(arg)` with [`Span::DUMMY`].
    pub fn sqrt(arg: Self) -> Self {
        math_call(MathFunc::Sqrt, arg)
    }
}

fn synthetic_ident(name: impl Into<String>) -> Ident {
    Ident {
        name: name.into(),
        span: Span::DUMMY,
    }
}

fn synthetic_int(raw: impl Into<String>) -> IntLiteral {
    IntLiteral {
        raw: raw.into(),
        span: Span::DUMMY,
    }
}

fn binary(op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
    Expr::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
        span: Span::DUMMY,
    }
}

fn math_call(func: MathFunc, arg: Expr) -> Expr {
    Expr::MathCall {
        func,
        arg: Box::new(arg),
        span: Span::DUMMY,
    }
}

fn format_strict_positive_f64(abs: f64) -> String {
    let raw = format!("{abs:?}");
    match crate::emit::strict_real_parts(&raw) {
        Some((_, "")) => raw,
        Some((prefix, suffix)) => format!("{prefix}.0{suffix}"),
        None => format!("{raw}.0"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic;

    #[test]
    fn expr_real_handles_edge_values() {
        assert_eq!(Expr::real(f64::NAN), None);
        assert_eq!(Expr::real(f64::INFINITY), None);
        assert_eq!(Expr::real(f64::NEG_INFINITY), None);

        assert_eq!(Expr::real(0.0), Some(Expr::real_raw("0.0")));
        assert_eq!(Expr::real(-0.0), Some(Expr::real_raw("0.0")));
        assert_eq!(Expr::real(2.0), Some(Expr::real_raw("2.0")));
        assert_eq!(Expr::real(-1.5), Some(Expr::neg(Expr::real_raw("1.5"))));

        for value in [
            1e-5,
            1e20,
            f64::EPSILON,
            f64::MIN_POSITIVE,
            f64::MAX,
            f64::from_bits(1),
        ] {
            let pos_expr = Expr::real(value);
            let Some(Expr::Real(lit)) = &pos_expr else {
                panic!("expected positive real literal for {value:?}");
            };
            assert!(
                lit.raw.contains('.'),
                "missing decimal point in {}",
                lit.raw
            );
            assert!(semantic::is_valid_real_literal(&lit.raw));
            assert_eq!(lit.raw.parse::<f64>().ok(), Some(value));

            let neg_expr = Expr::real(-value);
            let Some(Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            }) = &neg_expr
            else {
                panic!("expected negated real literal for -{value:?}");
            };
            assert_eq!(operand.as_ref(), &Expr::Real(lit.clone()));
        }
    }

    #[test]
    fn builder_inspection_and_convenience_helpers() {
        let mut b = ProgramBuilder::new();
        assert!(b.is_empty());
        assert_eq!(b.len(), 0);

        b.qreg("q", 2)
            .gate("g", &[], &["a"], |body| {
                assert!(body.is_empty());
                body.barrier_all().op(GateOp::UGate(UGateOp {
                    params: vec![Expr::int(0), Expr::int(0), Expr::int(0)],
                    target: Argument::reg("a"),
                    span: Span::DUMMY,
                }));
                assert_eq!(body.len(), 2);
                assert_eq!(body.ops().len(), 2);
                body.ops_mut().pop();
                assert_eq!(body.len(), 1);
            })
            .barrier_all()
            .empty_stmt();

        assert_eq!(b.len(), 4);
        assert_eq!(b.statements().len(), 4);
        b.statements_mut().pop();
        assert_eq!(b.len(), 3);

        let stmts = b.build_statements();
        let rebuilt = ProgramBuilder::from_statements(stmts).build();
        assert_eq!(rebuilt.statements.len(), 3);
        assert!(matches!(
            &rebuilt.statements[2],
            Stmt::Barrier { qubits, .. } if qubits.is_empty()
        ));
    }
}
