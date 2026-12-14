//! Read-only resolved semantic model, verified proof token, and broadcast expansion.
//!
//! Symbol tables inside [`ResolvedProgram`] and symbol record fields are kept
//! private so valid handle indices produced by semantic analysis cannot be
//! forged externally. Source-level `gate` definition semantics and bindings are
//! preserved without implicit remapping or global-phase adjustments; syntactic
//! grouping parentheses and explicit empty `()` markers are normalized away.

use std::error::Error;
use std::f64::consts::PI;
use std::fmt;
use std::iter::FusedIterator;
use std::ops::Deref;

use qasmkit_common::{
    Diagnostic, RenderOptions, Severity, SourceId, SourceMap, Span, Version, render_diagnostics,
    render_diagnostics_with,
};

use crate::ast::{BinaryOp, Ident, MathFunc, UnaryOp};
use crate::bigint::UnsignedInt;
use crate::expand::IncludeEdge;
use crate::token::Comment;

macro_rules! define_handle {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u32);

        impl $name {
            pub(crate) const fn new(raw: u32) -> Self {
                Self(raw)
            }

            /// Returns the raw `u32` handle value.
            pub const fn as_u32(self) -> u32 {
                self.0
            }

            /// Returns the zero-based table index referenced by this handle.
            pub const fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

define_handle!(
    /// Opaque handle referencing a declared quantum register in [`ResolvedProgram`].
    QRegId
);
define_handle!(
    /// Opaque handle referencing a declared classical register in [`ResolvedProgram`].
    CRegId
);
define_handle!(
    /// Opaque handle referencing a declared, opaque, or custom built-in gate in [`ResolvedProgram`].
    GateId
);
define_handle!(
    /// Opaque handle referencing a classical angle parameter of a gate definition.
    ParamId
);
define_handle!(
    /// Opaque handle referencing a quantum parameter of a gate definition.
    GateQubitId
);

/// A single resolved qubit identified by its register handle and zero-based bit index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Qubit {
    /// Handle of the owning quantum register.
    pub reg: QRegId,
    /// Zero-based qubit offset within the register.
    pub index: usize,
}

/// A single resolved classical bit identified by its register handle and zero-based bit index.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Clbit {
    /// Handle of the owning classical register.
    pub reg: CRegId,
    /// Zero-based bit offset within the register.
    pub index: usize,
}

/// Resolved quantum operand referencing either a whole register or an indexed bit.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum QubitRef {
    /// Whole quantum register operand.
    Register(QRegId),
    /// Single indexed qubit operand.
    Bit(Qubit),
}

/// Resolved classical operand referencing either a whole register or an indexed bit.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClbitRef {
    /// Whole classical register operand.
    Register(CRegId),
    /// Single indexed classical bit operand.
    Bit(Clbit),
}

/// Classical register equality condition guarding a [`ResolvedOp::If`].
///
/// The register is interpreted as an unsigned little-endian integer where bit `0`
/// is the least significant bit (`2^0`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// Handle of the classical register tested by the condition.
    pub register: CRegId,
    /// Canonical unsigned integer compared for equality against `register`.
    pub value: UnsignedInt,
}

/// Resolved quantum register declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QRegSymbol {
    id: QRegId,
    name: String,
    size: usize,
    span: Span,
}

impl QRegSymbol {
    pub(crate) fn new(id: QRegId, name: String, size: usize, span: Span) -> Self {
        Self {
            id,
            name,
            size,
            span,
        }
    }

    /// Returns the handle assigned to this quantum register.
    pub const fn id(&self) -> QRegId {
        self.id
    }

    /// Returns the declared register name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the register width in qubits.
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Returns the source span of the register declaration.
    pub const fn span(&self) -> Span {
        self.span
    }
}

/// Resolved classical register declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CRegSymbol {
    id: CRegId,
    name: String,
    size: usize,
    span: Span,
}

impl CRegSymbol {
    pub(crate) fn new(id: CRegId, name: String, size: usize, span: Span) -> Self {
        Self {
            id,
            name,
            size,
            span,
        }
    }

    /// Returns the handle assigned to this classical register.
    pub const fn id(&self) -> CRegId {
        self.id
    }

    /// Returns the declared register name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the register width in bits.
    pub const fn size(&self) -> usize {
        self.size
    }

    /// Returns the source span of the register declaration.
    pub const fn span(&self) -> Span {
        self.span
    }
}

/// Body classification of a [`GateSymbol`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateKind {
    /// User-defined `gate` declaration with a resolved body.
    User {
        /// Declared classical angle parameter identifiers.
        params: Vec<Ident>,
        /// Declared quantum parameter identifiers.
        qubits: Vec<Ident>,
        /// Resolved gate-body operations in source order.
        body: Vec<ResolvedGateOp>,
    },
    /// Bodyless `opaque` gate declaration.
    Opaque {
        /// Declared classical angle parameter identifiers.
        params: Vec<Ident>,
        /// Declared quantum parameter identifiers.
        qubits: Vec<Ident>,
    },
    /// Pre-registered custom built-in supplied via [`crate::SemanticOptions::custom_gates`].
    CustomBuiltin,
}

/// Resolved gate declaration or pre-registered custom built-in signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateSymbol {
    id: GateId,
    name: String,
    num_params: usize,
    num_qubits: usize,
    kind: GateKind,
    span: Span,
    embedded_qelib1: Option<crate::Qelib1>,
}

impl GateSymbol {
    pub(crate) fn new(
        id: GateId,
        name: String,
        num_params: usize,
        num_qubits: usize,
        kind: GateKind,
        span: Span,
        embedded_qelib1: Option<crate::Qelib1>,
    ) -> Self {
        Self {
            id,
            name,
            num_params,
            num_qubits,
            kind,
            span,
            embedded_qelib1,
        }
    }

    /// Returns the embedded library that declared this gate during one-shot analysis.
    /// User resolvers and caller-supplied ASTs always yield `None`.
    pub const fn embedded_qelib1(&self) -> Option<crate::Qelib1> {
        self.embedded_qelib1
    }

    /// Returns the handle assigned to this gate.
    pub const fn id(&self) -> GateId {
        self.id
    }

    /// Returns the declared gate name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the number of classical angle parameters expected by this gate.
    pub const fn num_params(&self) -> usize {
        self.num_params
    }

    /// Returns the number of quantum operands expected by this gate.
    pub const fn num_qubits(&self) -> usize {
        self.num_qubits
    }

    /// Returns whether the gate is user-defined, opaque, or a custom built-in.
    pub fn kind(&self) -> &GateKind {
        &self.kind
    }

    /// Returns `true` if this gate is a user-defined `gate` declaration.
    pub const fn is_user(&self) -> bool {
        matches!(self.kind, GateKind::User { .. })
    }

    /// Returns `true` if this gate is an `opaque` declaration.
    pub const fn is_opaque(&self) -> bool {
        matches!(self.kind, GateKind::Opaque { .. })
    }

    /// Returns `true` if this gate was injected via [`crate::SemanticOptions::custom_gates`].
    pub const fn is_custom_builtin(&self) -> bool {
        matches!(self.kind, GateKind::CustomBuiltin)
    }

    /// Returns the declaration span, or [`Span::DUMMY`] for custom built-ins.
    pub const fn span(&self) -> Span {
        self.span
    }
}

/// Resolved top-level constant angle expression paired with its optional finite `f64` value.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstAngle {
    /// Symbolic identifier-free constant expression.
    pub expr: ResolvedConstExpr,
    /// Pre-evaluated finite `f64` value, or `None` if evaluation was non-finite.
    pub value: Option<f64>,
    /// Source span of the angle argument expression.
    pub span: Span,
}

/// Identifier-free angle expression used in top-level operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedConstExpr {
    /// Raw floating-point literal text.
    Real(String),
    /// Canonical unsigned integer literal.
    Int(UnsignedInt),
    /// Mathematical constant `pi`.
    Pi,
    /// Unary prefix operation.
    Unary {
        /// Unary operator.
        op: UnaryOp,
        /// Operand expression.
        operand: Box<ResolvedConstExpr>,
    },
    /// Binary infix operation.
    Binary {
        /// Binary operator.
        op: BinaryOp,
        /// Left-hand operand.
        lhs: Box<ResolvedConstExpr>,
        /// Right-hand operand.
        rhs: Box<ResolvedConstExpr>,
    },
    /// Built-in unary math function call.
    MathCall {
        /// Math function.
        func: MathFunc,
        /// Argument expression.
        arg: Box<ResolvedConstExpr>,
    },
}

impl ResolvedConstExpr {
    /// Evaluates the constant expression in `f64`, returning `None` if parsing
    /// fails or any intermediate or final result is non-finite.
    pub fn evaluate(&self) -> Option<f64> {
        match self {
            Self::Real(raw) => eval_real(raw),
            Self::Int(value) => eval_uint(value),
            Self::Pi => Some(PI),
            Self::Unary { op, operand } => eval_unary(*op, operand.evaluate()?),
            Self::Binary { op, lhs, rhs } => eval_binary(*op, lhs.evaluate()?, rhs.evaluate()?),
            Self::MathCall { func, arg } => eval_math(*func, arg.evaluate()?),
        }
    }
}

impl Drop for ResolvedConstExpr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_const_expr_children(self, &mut stack);
        while let Some(mut node) = stack.pop() {
            drain_const_expr_children(&mut node, &mut stack);
        }
    }
}

fn drain_const_expr_children(expr: &mut ResolvedConstExpr, stack: &mut Vec<ResolvedConstExpr>) {
    match expr {
        ResolvedConstExpr::Unary { operand, .. }
        | ResolvedConstExpr::MathCall { arg: operand, .. } => {
            stack.push(std::mem::replace(operand.as_mut(), ResolvedConstExpr::Pi));
        }
        ResolvedConstExpr::Binary { lhs, rhs, .. } => {
            stack.push(std::mem::replace(lhs.as_mut(), ResolvedConstExpr::Pi));
            stack.push(std::mem::replace(rhs.as_mut(), ResolvedConstExpr::Pi));
        }
        ResolvedConstExpr::Real(_) | ResolvedConstExpr::Int(_) | ResolvedConstExpr::Pi => {}
    }
}

/// Angle expression inside a user-defined `gate` body referencing local [`ParamId`] slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateExpr {
    /// Raw floating-point literal text.
    Real(String),
    /// Canonical unsigned integer literal.
    Int(UnsignedInt),
    /// Mathematical constant `pi`.
    Pi,
    /// Reference to a formal classical angle parameter of the enclosing gate.
    Param(ParamId),
    /// Unary prefix operation.
    Unary {
        /// Unary operator.
        op: UnaryOp,
        /// Operand expression.
        operand: Box<GateExpr>,
    },
    /// Binary infix operation.
    Binary {
        /// Binary operator.
        op: BinaryOp,
        /// Left-hand operand.
        lhs: Box<GateExpr>,
        /// Right-hand operand.
        rhs: Box<GateExpr>,
    },
    /// Built-in unary math function call.
    MathCall {
        /// Math function.
        func: MathFunc,
        /// Argument expression.
        arg: Box<GateExpr>,
    },
}

impl GateExpr {
    /// Evaluates the gate expression using `param_values` indexed by [`ParamId::index`].
    ///
    /// Returns `None` if a parameter handle is out of bounds, a supplied
    /// parameter is non-finite, or any intermediate or final result is non-finite.
    pub fn evaluate(&self, param_values: &[f64]) -> Option<f64> {
        match self {
            Self::Real(raw) => eval_real(raw),
            Self::Int(value) => eval_uint(value),
            Self::Pi => Some(PI),
            Self::Param(id) => param_values
                .get(id.index())
                .copied()
                .filter(|v| v.is_finite()),
            Self::Unary { op, operand } => eval_unary(*op, operand.evaluate(param_values)?),
            Self::Binary { op, lhs, rhs } => eval_binary(
                *op,
                lhs.evaluate(param_values)?,
                rhs.evaluate(param_values)?,
            ),
            Self::MathCall { func, arg } => eval_math(*func, arg.evaluate(param_values)?),
        }
    }
}

impl Drop for GateExpr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_gate_expr_children(self, &mut stack);
        while let Some(mut node) = stack.pop() {
            drain_gate_expr_children(&mut node, &mut stack);
        }
    }
}

fn drain_gate_expr_children(expr: &mut GateExpr, stack: &mut Vec<GateExpr>) {
    match expr {
        GateExpr::Unary { operand, .. } | GateExpr::MathCall { arg: operand, .. } => {
            stack.push(std::mem::replace(operand.as_mut(), GateExpr::Pi));
        }
        GateExpr::Binary { lhs, rhs, .. } => {
            stack.push(std::mem::replace(lhs.as_mut(), GateExpr::Pi));
            stack.push(std::mem::replace(rhs.as_mut(), GateExpr::Pi));
        }
        GateExpr::Real(_) | GateExpr::Int(_) | GateExpr::Pi | GateExpr::Param(_) => {}
    }
}

fn eval_real(raw: &str) -> Option<f64> {
    raw.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn eval_uint(value: &UnsignedInt) -> Option<f64> {
    value.as_str().parse::<f64>().ok().filter(|v| v.is_finite())
}

fn eval_unary(op: UnaryOp, value: f64) -> Option<f64> {
    let out = match op {
        UnaryOp::Neg => -value,
        UnaryOp::Pos => value,
    };
    out.is_finite().then_some(out)
}

fn eval_binary(op: BinaryOp, lhs: f64, rhs: f64) -> Option<f64> {
    let out = match op {
        BinaryOp::Add => lhs + rhs,
        BinaryOp::Sub => lhs - rhs,
        BinaryOp::Mul => lhs * rhs,
        BinaryOp::Div => lhs / rhs,
        BinaryOp::Pow => lhs.powf(rhs),
    };
    out.is_finite().then_some(out)
}

fn eval_math(func: MathFunc, arg: f64) -> Option<f64> {
    let out = match func {
        MathFunc::Sin => arg.sin(),
        MathFunc::Cos => arg.cos(),
        MathFunc::Tan => arg.tan(),
        MathFunc::Exp => arg.exp(),
        MathFunc::Ln => arg.ln(),
        MathFunc::Sqrt => arg.sqrt(),
    };
    out.is_finite().then_some(out)
}

/// Target qubit parameters of a resolved `gate`-body `barrier` operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateBarrierTargets {
    /// Explicit quantum parameters listed in the `barrier` statement.
    Explicit(Vec<GateQubitId>),
    /// All quantum parameters `GateQubitId(0)..GateQubitId(count)` of the enclosing gate.
    ///
    /// Stored in `O(1)` space so repeated empty `barrier;` statements inside wide
    /// gate declarations cannot cause quadratic memory growth.
    AllParams(u32),
}

impl GateBarrierTargets {
    /// Returns the number of target parameter entries.
    pub const fn len(&self) -> usize {
        match self {
            Self::Explicit(qubits) => qubits.len(),
            Self::AllParams(count) => *count as usize,
        }
    }

    /// Returns `true` if no target parameter entries are present.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterates over the targeted [`GateQubitId`] entries in declaration/source order.
    pub fn iter(&self) -> GateBarrierTargetsIter<'_> {
        match self {
            Self::Explicit(qubits) => {
                GateBarrierTargetsIter(GateBarrierTargetsIterInner::Explicit(qubits.iter()))
            }
            Self::AllParams(count) => {
                GateBarrierTargetsIter(GateBarrierTargetsIterInner::AllParams(0..*count))
            }
        }
    }
}

#[derive(Clone, Debug)]
enum GateBarrierTargetsIterInner<'a> {
    Explicit(std::slice::Iter<'a, GateQubitId>),
    AllParams(std::ops::Range<u32>),
}

/// Zero-allocation iterator returned by [`GateBarrierTargets::iter`].
#[derive(Clone, Debug)]
pub struct GateBarrierTargetsIter<'a>(GateBarrierTargetsIterInner<'a>);

impl Iterator for GateBarrierTargetsIter<'_> {
    type Item = GateQubitId;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            GateBarrierTargetsIterInner::Explicit(iter) => iter.next().copied(),
            GateBarrierTargetsIterInner::AllParams(range) => range.next().map(GateQubitId::new),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            GateBarrierTargetsIterInner::Explicit(iter) => iter.size_hint(),
            GateBarrierTargetsIterInner::AllParams(range) => {
                let rem = range.len();
                (rem, Some(rem))
            }
        }
    }
}

impl ExactSizeIterator for GateBarrierTargetsIter<'_> {}
impl FusedIterator for GateBarrierTargetsIter<'_> {}

/// Target operands of a resolved top-level `barrier` operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BarrierTargets {
    /// Explicit register or bit operands written in the `barrier` statement.
    Explicit(Vec<QubitRef>),
    /// Contiguous prefix `QRegId(0)..QRegId(count)` of quantum registers declared
    /// strictly prior to an empty `barrier;` statement.
    ///
    /// Stored in `O(1)` space so repeated empty `barrier;` statements cannot trigger
    /// quadratic memory growth; `0` means no `qreg` had been declared yet.
    DeclaredPrefix(u32),
}

impl BarrierTargets {
    /// Returns the number of target operand entries (each register in a prefix counts as `1`).
    pub const fn len(&self) -> usize {
        match self {
            Self::Explicit(qubits) => qubits.len(),
            Self::DeclaredPrefix(count) => *count as usize,
        }
    }

    /// Returns `true` if no target operand entries are present.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Iterates over the targeted [`QubitRef`] entries in declaration/source order.
    pub fn iter(&self) -> BarrierTargetsIter<'_> {
        match self {
            Self::Explicit(qubits) => {
                BarrierTargetsIter(BarrierTargetsIterInner::Explicit(qubits.iter()))
            }
            Self::DeclaredPrefix(count) => {
                BarrierTargetsIter(BarrierTargetsIterInner::Prefix(0..*count))
            }
        }
    }
}

#[derive(Clone, Debug)]
enum BarrierTargetsIterInner<'a> {
    Explicit(std::slice::Iter<'a, QubitRef>),
    Prefix(std::ops::Range<u32>),
}

/// Zero-allocation iterator returned by [`BarrierTargets::iter`].
#[derive(Clone, Debug)]
pub struct BarrierTargetsIter<'a>(BarrierTargetsIterInner<'a>);

impl Iterator for BarrierTargetsIter<'_> {
    type Item = QubitRef;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            BarrierTargetsIterInner::Explicit(iter) => iter.next().copied(),
            BarrierTargetsIterInner::Prefix(range) => {
                range.next().map(|raw| QubitRef::Register(QRegId::new(raw)))
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            BarrierTargetsIterInner::Explicit(iter) => iter.size_hint(),
            BarrierTargetsIterInner::Prefix(range) => {
                let rem = range.len();
                (rem, Some(rem))
            }
        }
    }
}

impl ExactSizeIterator for BarrierTargetsIter<'_> {}
impl FusedIterator for BarrierTargetsIter<'_> {}

/// Resolved operation inside a user-defined `gate` declaration body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedGateOp {
    /// Built-in single-qubit rotation `U(theta, phi, lambda) target;`.
    UGate {
        /// First Euler angle expression.
        theta: GateExpr,
        /// Second Euler angle expression.
        phi: GateExpr,
        /// Third Euler angle expression.
        lambda: GateExpr,
        /// Target quantum parameter.
        target: GateQubitId,
        /// Source span of the operation.
        span: Span,
    },
    /// Built-in controlled-NOT `CX control, target;`.
    CxGate {
        /// Control quantum parameter.
        control: GateQubitId,
        /// Target quantum parameter.
        target: GateQubitId,
        /// Source span of the operation.
        span: Span,
    },
    /// Call to a previously declared gate.
    GateCall {
        /// Target gate handle.
        gate: GateId,
        /// Classical angle argument expressions.
        params: Vec<GateExpr>,
        /// Target quantum parameters.
        qubits: Vec<GateQubitId>,
        /// Source span of the operation.
        span: Span,
    },
    /// Gate-body `barrier`.
    Barrier {
        /// Formal quantum parameter targets.
        targets: GateBarrierTargets,
        /// Source span of the operation.
        span: Span,
    },
}

impl ResolvedGateOp {
    /// Returns the source span covering this gate body operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::UGate { span, .. }
            | Self::CxGate { span, .. }
            | Self::GateCall { span, .. }
            | Self::Barrier { span, .. } => *span,
        }
    }
}

/// Resolved top-level operation retaining register-level broadcast operands.
#[derive(Clone, Debug, PartialEq)]
pub enum ResolvedOp {
    /// Built-in single-qubit rotation `U(theta, phi, lambda) target;`.
    UGate {
        /// First Euler angle.
        theta: ConstAngle,
        /// Second Euler angle.
        phi: ConstAngle,
        /// Third Euler angle.
        lambda: ConstAngle,
        /// Target qubit or whole register.
        target: QubitRef,
        /// Source span of the operation.
        span: Span,
    },
    /// Built-in controlled-NOT `CX control, target;`.
    CxGate {
        /// Control qubit or whole register.
        control: QubitRef,
        /// Target qubit or whole register.
        target: QubitRef,
        /// Source span of the operation.
        span: Span,
    },
    /// Call to a declared, opaque, or custom built-in gate.
    GateCall {
        /// Target gate handle.
        gate: GateId,
        /// Classical angle arguments.
        params: Vec<ConstAngle>,
        /// Quantum operands (whole registers and/or indexed qubits).
        qubits: Vec<QubitRef>,
        /// Source span of the operation.
        span: Span,
    },
    /// Measurement `measure qubit -> clbit;`.
    Measure {
        /// Measured qubit or whole quantum register.
        qubit: QubitRef,
        /// Destination classical bit or whole classical register.
        clbit: ClbitRef,
        /// Source span of the operation.
        span: Span,
    },
    /// Reset `reset target;`.
    Reset {
        /// Reset qubit or whole quantum register.
        target: QubitRef,
        /// Source span of the operation.
        span: Span,
    },
    /// Empty `barrier;` (under `allow_empty_barrier`) is recorded as
    /// [`BarrierTargets::DeclaredPrefix`] covering all `qreg`s declared strictly
    /// prior to this statement; `DeclaredPrefix(0)` remains when no `qreg` has
    /// been declared yet.
    Barrier {
        /// Target register/qubit list or declared-prefix marker.
        targets: BarrierTargets,
        /// Source span of the operation.
        span: Span,
    },
    /// Inner `op` is guaranteed to be a non-barrier, non-if quantum operation.
    If {
        /// Classical equality guard.
        condition: Condition,
        /// Guarded quantum operation.
        op: Box<ResolvedOp>,
        /// Source span of the `if` statement.
        span: Span,
    },
}

impl ResolvedOp {
    /// Returns the source span covering this operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::UGate { span, .. }
            | Self::CxGate { span, .. }
            | Self::GateCall { span, .. }
            | Self::Measure { span, .. }
            | Self::Reset { span, .. }
            | Self::Barrier { span, .. }
            | Self::If { span, .. } => *span,
        }
    }
}

/// Single element operation produced by expanding register broadcasts on a [`ResolvedOp`].
#[derive(Clone, Debug, PartialEq)]
pub enum ExpandedOp {
    /// Single-qubit built-in `U` operation.
    UGate {
        /// First Euler angle.
        theta: ConstAngle,
        /// Second Euler angle.
        phi: ConstAngle,
        /// Third Euler angle.
        lambda: ConstAngle,
        /// Target qubit.
        target: Qubit,
        /// Source span of the originating operation.
        span: Span,
    },
    /// Two-qubit built-in `CX` operation.
    CxGate {
        /// Control qubit.
        control: Qubit,
        /// Target qubit.
        target: Qubit,
        /// Source span of the originating operation.
        span: Span,
    },
    /// Single-lane gate call with concrete qubit operands.
    GateCall {
        /// Target gate handle.
        gate: GateId,
        /// Classical angle arguments.
        params: Vec<ConstAngle>,
        /// Concrete qubit operands.
        qubits: Vec<Qubit>,
        /// Source span of the originating operation.
        span: Span,
    },
    /// Single-bit measurement.
    Measure {
        /// Measured qubit.
        qubit: Qubit,
        /// Destination classical bit.
        clbit: Clbit,
        /// Source span of the originating operation.
        span: Span,
    },
    /// Single-qubit reset.
    Reset {
        /// Target qubit.
        target: Qubit,
        /// Source span of the originating operation.
        span: Span,
    },
    /// Flattened `barrier` across concrete qubits.
    Barrier {
        /// Flattened barrier qubits in operand order.
        qubits: Vec<Qubit>,
        /// Source span of the originating operation.
        span: Span,
    },
}

impl ExpandedOp {
    /// Returns the source span of the originating operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::UGate { span, .. }
            | Self::CxGate { span, .. }
            | Self::GateCall { span, .. }
            | Self::Measure { span, .. }
            | Self::Reset { span, .. }
            | Self::Barrier { span, .. } => *span,
        }
    }
}

/// Lazy broadcast expansion pairing a single outer classical condition with its element iterator.
#[derive(Clone, Debug)]
pub struct ExpandedGroup<'a> {
    /// Optional outer `if` condition shared by all operations yielded by [`Self::ops`].
    pub condition: Option<&'a Condition>,
    /// Lazy iterator over broadcast-expanded element operations.
    pub ops: ExpandedOpIter<'a>,
}

/// Owned broadcast expansion returned by [`ResolvedProgram::collect_expanded`].
#[derive(Clone, Debug, PartialEq)]
pub struct MaterializedGroup {
    /// Optional outer `if` condition shared by all operations in [`Self::ops`].
    pub condition: Option<Condition>,
    /// Materialized element operations in lane order.
    pub ops: Vec<ExpandedOp>,
}

/// Error returned when [`ResolvedProgram::collect_expanded`] exceeds `max_ops`,
/// overflows `usize` while summing flattened `barrier` qubits, or cannot reserve
/// allocation capacity for the requested vector.
///
/// When summing flattened `barrier` qubits overflows `usize`, `required` saturates
/// to `usize::MAX`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BroadcastLimitExceeded {
    /// Number of operations (or barrier qubits) required by the expansion.
    pub required: usize,
    /// Caller-supplied `max_ops` limit.
    pub limit: usize,
}

impl fmt::Display for BroadcastLimitExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.required > self.limit {
            write!(
                f,
                "broadcast expansion requires {} elements, exceeding the limit of {}",
                self.required, self.limit
            )
        } else {
            write!(
                f,
                "broadcast expansion requires {} elements, exceeding allocatable capacity (limit {})",
                self.required, self.limit
            )
        }
    }
}

impl Error for BroadcastLimitExceeded {}

/// Lazy iterator yielding broadcast-expanded [`ExpandedOp`] items for a [`ResolvedOp`].
///
/// For [`ResolvedOp::Barrier`], calling [`Iterator::next`] eagerly flattens all
/// targeted qubits into a single `Vec<Qubit>` (which can panic or abort on
/// capacity overflow for extreme register widths such as `usize::MAX`). Callers
/// handling untrusted register widths must use [`ExpandedOpIter::try_next`] or [`ResolvedProgram::collect_expanded`].
#[derive(Clone, Debug)]
pub struct ExpandedOpIter<'a> {
    program: &'a ResolvedProgram,
    op: &'a ResolvedOp,
    index: usize,
    len: usize,
}

impl ExpandedOpIter<'_> {
    /// Returns the next operation, limiting the number of qubits materialized for
    /// a barrier. Other operations advance one broadcast lane without this limit.
    ///
    /// # Errors
    ///
    /// Returns [`BroadcastLimitExceeded`] without advancing if the barrier exceeds
    /// `max_barrier_qubits`, its width overflows, or its qubit vector cannot be reserved.
    /// Use [`ResolvedProgram::iter_barrier_qubits`] to stream individual qubits.
    pub fn try_next(
        &mut self,
        max_barrier_qubits: usize,
    ) -> Result<Option<ExpandedOp>, BroadcastLimitExceeded> {
        if self.index < self.len && matches!(self.op, ResolvedOp::Barrier { .. }) {
            let mut group = self.program.collect_expanded(self.op, max_barrier_qubits)?;
            self.index += 1;
            return Ok(group.ops.pop());
        }
        Ok(self.next())
    }
}

impl Iterator for ExpandedOpIter<'_> {
    type Item = ExpandedOp;

    fn next(&mut self) -> Option<Self::Item> {
        if self.index >= self.len {
            return None;
        }
        let lane = self.index;
        self.index += 1;
        match self.op {
            ResolvedOp::UGate {
                theta,
                phi,
                lambda,
                target,
                span,
            } => Some(ExpandedOp::UGate {
                theta: theta.clone(),
                phi: phi.clone(),
                lambda: lambda.clone(),
                target: qubit_at(*target, lane),
                span: *span,
            }),
            ResolvedOp::CxGate {
                control,
                target,
                span,
            } => Some(ExpandedOp::CxGate {
                control: qubit_at(*control, lane),
                target: qubit_at(*target, lane),
                span: *span,
            }),
            ResolvedOp::GateCall {
                gate,
                params,
                qubits,
                span,
            } => Some(ExpandedOp::GateCall {
                gate: *gate,
                params: params.clone(),
                qubits: qubits.iter().map(|&q| qubit_at(q, lane)).collect(),
                span: *span,
            }),
            ResolvedOp::Measure { qubit, clbit, span } => Some(ExpandedOp::Measure {
                qubit: qubit_at(*qubit, lane),
                clbit: clbit_at(*clbit, lane),
                span: *span,
            }),
            ResolvedOp::Reset { target, span } => Some(ExpandedOp::Reset {
                target: qubit_at(*target, lane),
                span: *span,
            }),
            ResolvedOp::Barrier { targets, span } => {
                let mut expanded = Vec::with_capacity(self.program.barrier_qubit_len(targets));
                self.program.fill_barrier_qubits(targets, &mut expanded);
                Some(ExpandedOp::Barrier {
                    qubits: expanded,
                    span: *span,
                })
            }
            ResolvedOp::If { .. } => None,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.len.saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for ExpandedOpIter<'_> {}

impl FusedIterator for ExpandedOpIter<'_> {}

/// Zero-allocation lazy iterator yielding individual [`Qubit`]s targeted by a [`BarrierTargets`].
///
/// Unlike [`ExpandedOpIter::next`] on [`ResolvedOp::Barrier`], this iterator never
/// allocates a `Vec<Qubit>`, so it can safely stream arbitrarily wide registers
/// (including `usize::MAX`-wide registers) in `O(1)` memory.
#[derive(Clone, Debug)]
pub struct BarrierQubitIter<'a> {
    program: &'a ResolvedProgram,
    targets: BarrierTargetsIter<'a>,
    current_reg: Option<(QRegId, usize, usize)>,
}

impl Iterator for BarrierQubitIter<'_> {
    type Item = Qubit;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((reg, next_index, size)) = &mut self.current_reg {
                if *next_index < *size {
                    let index = *next_index;
                    *next_index += 1;
                    return Some(Qubit { reg: *reg, index });
                }
                self.current_reg = None;
            }

            match self.targets.next()? {
                QubitRef::Bit(qubit) => return Some(qubit),
                QubitRef::Register(reg) => {
                    let size = self.program.qreg_size(reg);
                    if size > 0 {
                        self.current_reg = Some((reg, 1, size));
                        return Some(Qubit { reg, index: 0 });
                    }
                }
            }
        }
    }
}

impl FusedIterator for BarrierQubitIter<'_> {}

fn qubit_at(qref: QubitRef, lane: usize) -> Qubit {
    match qref {
        QubitRef::Bit(qubit) => qubit,
        QubitRef::Register(reg) => Qubit { reg, index: lane },
    }
}

fn clbit_at(cref: ClbitRef, lane: usize) -> Clbit {
    match cref {
        ClbitRef::Bit(clbit) => clbit,
        ClbitRef::Register(reg) => Clbit { reg, index: lane },
    }
}

/// Extracts the leading condition from a `ResolvedOp`.
///
/// Assumes `op` was produced by semantic analysis (where `ResolvedOp::If` is never nested);
/// if nested `If` nodes are constructed manually, only the outermost condition is returned.
fn unwrap_condition(mut op: &ResolvedOp) -> (Option<&Condition>, &ResolvedOp) {
    let mut outermost = None;
    while let ResolvedOp::If {
        condition,
        op: inner,
        ..
    } = op
    {
        if outermost.is_none() {
            outermost = Some(condition);
        }
        op = inner;
    }
    (outermost, op)
}

/// Target selected by name resolution. Gate formals are scoped by their gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Binding {
    /// Global quantum register.
    QReg(QRegId),
    /// Global classical register.
    CReg(CRegId),
    /// Global gate declaration.
    Gate(GateId),
    /// Gate angle parameter.
    Param(GateId, ParamId),
    /// Gate qubit parameter.
    Qubit(GateId, GateQubitId),
}

/// Successfully bound identifier occurrence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reference {
    /// Exact identifier span.
    pub span: Span,
    /// Selected declaration.
    pub target: Binding,
}

/// OpenQASM 2 gate argument expressions use real-valued angle arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExprType {
    /// A numeric expression, including integer literals and formal parameters.
    Angle,
    /// A malformed expression or one containing an invalid name or operand.
    Error,
}

/// Semantic type of one expression occurrence in the expanded syntax tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expression {
    /// Original source range, including parentheses for a group.
    pub span: Span,
    /// Type determined during name and operand resolution, before evaluation.
    pub ty: ExprType,
}

/// Semantic representation whose fields are private and indexed by handle IDs
/// produced during analysis. May be incomplete when retrieved from an analysis
/// result that encountered errors.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedProgram {
    references: Vec<Reference>,
    expressions: Vec<Expression>,
    version: Option<Version>,
    qregs: Vec<QRegSymbol>,
    cregs: Vec<CRegSymbol>,
    gates: Vec<GateSymbol>,
    operations: Vec<ResolvedOp>,
    qreg_index: std::collections::HashMap<String, usize>,
    creg_index: std::collections::HashMap<String, usize>,
    gate_index: std::collections::HashMap<String, usize>,
}

impl ResolvedProgram {
    /// Bound uses, including gate bodies. Language keywords U and CX are not names.
    pub fn references(&self) -> &[Reference] {
        &self.references
    }

    /// Expression occurrences in expansion order, children before their parent.
    /// Partial programs retain occurrences even in rejected statements.
    pub fn expressions(&self) -> &[Expression] {
        &self.expressions
    }

    pub(crate) fn empty() -> Self {
        Self {
            version: None,
            references: Vec::new(),
            expressions: Vec::new(),
            qregs: Vec::new(),
            cregs: Vec::new(),
            gates: Vec::new(),
            operations: Vec::new(),
            qreg_index: std::collections::HashMap::new(),
            creg_index: std::collections::HashMap::new(),
            gate_index: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn new(
        version: Option<Version>,
        qregs: Vec<QRegSymbol>,
        cregs: Vec<CRegSymbol>,
        gates: Vec<GateSymbol>,
        operations: Vec<ResolvedOp>,
        references: Vec<Reference>,
        expressions: Vec<Expression>,
    ) -> Self {
        let mut qreg_index = std::collections::HashMap::with_capacity(qregs.len());
        for (i, sym) in qregs.iter().enumerate() {
            qreg_index.entry(sym.name().to_string()).or_insert(i);
        }
        let mut creg_index = std::collections::HashMap::with_capacity(cregs.len());
        for (i, sym) in cregs.iter().enumerate() {
            creg_index.entry(sym.name().to_string()).or_insert(i);
        }
        let mut gate_index = std::collections::HashMap::with_capacity(gates.len());
        for (i, sym) in gates.iter().enumerate() {
            gate_index.entry(sym.name().to_string()).or_insert(i);
        }
        Self {
            version,
            qregs,
            cregs,
            gates,
            operations,
            references,
            expressions,
            qreg_index,
            creg_index,
            gate_index,
        }
    }

    /// Returns the validated program version header, if present.
    pub const fn version(&self) -> Option<Version> {
        self.version
    }

    /// Returns all resolved quantum register declarations in declaration order.
    pub fn qregs(&self) -> &[QRegSymbol] {
        &self.qregs
    }

    /// Looks up a quantum register by handle, returning `None` if its index is out
    /// of bounds for this program.
    ///
    /// Handles are compact `u32` indices without a per-program tag; passing an
    /// in-bounds handle obtained from a different program returns the entry at the
    /// same index in this program.
    pub fn qreg(&self, id: QRegId) -> Option<&QRegSymbol> {
        self.qregs.get(id.index())
    }

    /// Looks up a quantum register by its declared name.
    pub fn qreg_by_name(&self, name: &str) -> Option<&QRegSymbol> {
        self.qreg_index.get(name).and_then(|&i| self.qregs.get(i))
    }

    /// Returns the total number of qubits across all declared quantum registers,
    /// saturating at `usize::MAX` on overflow.
    pub fn total_qubits(&self) -> usize {
        self.qregs
            .iter()
            .fold(0usize, |acc, sym| acc.saturating_add(sym.size()))
    }

    /// Returns all resolved classical register declarations in declaration order.
    pub fn cregs(&self) -> &[CRegSymbol] {
        &self.cregs
    }

    /// Looks up a classical register by handle, returning `None` if its index is out
    /// of bounds for this program.
    ///
    /// Handles do not carry a per-program tag; see [`ResolvedProgram::qreg`].
    pub fn creg(&self, id: CRegId) -> Option<&CRegSymbol> {
        self.cregs.get(id.index())
    }

    /// Looks up a classical register by its declared name.
    pub fn creg_by_name(&self, name: &str) -> Option<&CRegSymbol> {
        self.creg_index.get(name).and_then(|&i| self.cregs.get(i))
    }

    /// Returns the total number of classical bits across all declared classical
    /// registers, saturating at `usize::MAX` on overflow.
    pub fn total_clbits(&self) -> usize {
        self.cregs
            .iter()
            .fold(0usize, |acc, sym| acc.saturating_add(sym.size()))
    }

    /// Returns all resolved gate declarations and custom built-ins in registration order.
    pub fn gates(&self) -> &[GateSymbol] {
        &self.gates
    }

    /// Looks up a gate by handle, returning `None` if its index is out of bounds
    /// for this program.
    ///
    /// Handles do not carry a per-program tag; see [`ResolvedProgram::qreg`].
    pub fn gate(&self, id: GateId) -> Option<&GateSymbol> {
        self.gates.get(id.index())
    }

    /// Looks up a gate declaration or custom built-in by its name.
    pub fn gate_by_name(&self, name: &str) -> Option<&GateSymbol> {
        self.gate_index.get(name).and_then(|&i| self.gates.get(i))
    }

    /// Returns all resolved top-level operations in source order.
    pub fn operations(&self) -> &[ResolvedOp] {
        &self.operations
    }

    /// Returns the total number of individual qubits covered by `targets`,
    /// saturating on `usize` overflow.
    pub fn barrier_qubit_len(&self, targets: &BarrierTargets) -> usize {
        self.barrier_qubit_len_checked(targets)
            .unwrap_or(usize::MAX)
    }

    /// Lazily iterates over every individual [`Qubit`] covered by `targets` in
    /// declaration/operand order without allocating.
    ///
    /// # Examples
    ///
    /// ```
    /// use qasmkit_qasm2::{ResolvedOp, analyze};
    ///
    /// let out = analyze("b.qasm", "qreg a[2]; qreg b[1]; barrier;");
    /// let verified = out.verified().unwrap();
    /// if let ResolvedOp::Barrier { targets, .. } = &verified.operations()[0] {
    ///     let qubits: Vec<_> = verified.iter_barrier_qubits(targets).collect();
    ///     assert_eq!(qubits.len(), 3);
    /// }
    /// ```
    pub fn iter_barrier_qubits<'a>(&'a self, targets: &'a BarrierTargets) -> BarrierQubitIter<'a> {
        BarrierQubitIter {
            program: self,
            targets: targets.iter(),
            current_reg: None,
        }
    }

    fn barrier_qubit_len_checked(&self, targets: &BarrierTargets) -> Option<usize> {
        let mut total = 0usize;
        match targets {
            BarrierTargets::Explicit(qubits) => {
                for &qref in qubits {
                    let count = match qref {
                        QubitRef::Bit(_) => 1,
                        QubitRef::Register(reg) => self.qreg_size(reg),
                    };
                    total = total.checked_add(count)?;
                }
            }
            BarrierTargets::DeclaredPrefix(count) => {
                let bound = (*count as usize).min(self.qregs.len());
                for sym in &self.qregs[..bound] {
                    total = total.checked_add(sym.size())?;
                }
            }
        }
        Some(total)
    }

    fn fill_barrier_qubits(&self, targets: &BarrierTargets, out: &mut Vec<Qubit>) {
        match targets {
            BarrierTargets::Explicit(qubits) => {
                for &qref in qubits {
                    match qref {
                        QubitRef::Bit(qubit) => out.push(qubit),
                        QubitRef::Register(reg) => {
                            let size = self.qreg_size(reg);
                            for index in 0..size {
                                out.push(Qubit { reg, index });
                            }
                        }
                    }
                }
            }
            BarrierTargets::DeclaredPrefix(count) => {
                let bound = (*count as usize).min(self.qregs.len());
                for sym in &self.qregs[..bound] {
                    let reg = sym.id();
                    for index in 0..sym.size() {
                        out.push(Qubit { reg, index });
                    }
                }
            }
        }
    }

    /// Returns the number of [`ExpandedOp`] items yielded by [`ResolvedProgram::iter_expanded`].
    ///
    /// A non-empty `barrier` expands to a single [`ExpandedOp::Barrier`]; an empty
    /// `barrier` or an operation broadcasting across a zero-length register has length `0`.
    pub fn broadcast_len(&self, op: &ResolvedOp) -> usize {
        let (_, inner) = unwrap_condition(op);
        match inner {
            ResolvedOp::UGate { target, .. } | ResolvedOp::Reset { target, .. } => {
                self.qubit_ref_len(*target)
            }
            ResolvedOp::CxGate {
                control, target, ..
            } => self.gate_qubits_broadcast_len(&[*control, *target]),
            ResolvedOp::GateCall { qubits, .. } => self.gate_qubits_broadcast_len(qubits),
            ResolvedOp::Measure { qubit, clbit, .. } => match (*qubit, *clbit) {
                (QubitRef::Bit(_), ClbitRef::Bit(_)) => 1,
                (QubitRef::Register(q), ClbitRef::Register(c)) => {
                    self.qreg_size(q).min(self.creg_size(c))
                }
                _ => 0,
            },
            ResolvedOp::Barrier { targets, .. } => usize::from(self.barrier_qubit_len(targets) > 0),
            ResolvedOp::If { .. } => 0,
        }
    }

    /// Lazily expands register broadcasts for `op`, keeping any outer `if` guard on the group.
    ///
    /// Expects `op` to follow the semantic invariant of non-nested `ResolvedOp::If`.
    /// For [`ResolvedOp::Barrier`], calling [`Iterator::next`] eagerly allocates a
    /// `Vec<Qubit>` for all targeted qubits; callers handling untrusted register widths
    /// must use [`ExpandedOpIter::try_next`] or [`ResolvedProgram::collect_expanded`] instead.
    pub fn iter_expanded<'a>(&'a self, op: &'a ResolvedOp) -> ExpandedGroup<'a> {
        let (condition, inner) = unwrap_condition(op);
        let len = self.broadcast_len(inner);
        ExpandedGroup {
            condition,
            ops: ExpandedOpIter {
                program: self,
                op: inner,
                index: 0,
                len,
            },
        }
    }

    /// Materializes the broadcast expansion of `op` if it fits within `max_ops` and
    /// allocatable memory capacity.
    ///
    /// For [`ResolvedOp::Barrier`], `max_ops` bounds the total number of flattened
    /// qubits placed inside [`ExpandedOp::Barrier`] using overflow-checked summation
    /// (`required` saturates to `usize::MAX` on overflow). Allocation uses fallible
    /// `try_reserve_exact`, returning `Err(BroadcastLimitExceeded)` rather than
    /// panicking on capacity overflow even when `max_ops == usize::MAX`. Note that
    /// `max_ops` counts operations (or barrier qubits), not the memory of cloning
    /// large `ConstAngle` expression trees embedded in each element.
    pub fn collect_expanded(
        &self,
        op: &ResolvedOp,
        max_ops: usize,
    ) -> Result<MaterializedGroup, BroadcastLimitExceeded> {
        let (condition, inner) = unwrap_condition(op);
        if let ResolvedOp::Barrier { targets, span } = inner {
            let Some(required) = self.barrier_qubit_len_checked(targets) else {
                return Err(BroadcastLimitExceeded {
                    required: usize::MAX,
                    limit: max_ops,
                });
            };
            if required > max_ops {
                return Err(BroadcastLimitExceeded {
                    required,
                    limit: max_ops,
                });
            }
            if required == 0 {
                return Ok(MaterializedGroup {
                    condition: condition.cloned(),
                    ops: Vec::new(),
                });
            }
            let mut expanded = Vec::new();
            if expanded.try_reserve_exact(required).is_err() {
                return Err(BroadcastLimitExceeded {
                    required,
                    limit: max_ops,
                });
            }
            self.fill_barrier_qubits(targets, &mut expanded);
            return Ok(MaterializedGroup {
                condition: condition.cloned(),
                ops: vec![ExpandedOp::Barrier {
                    qubits: expanded,
                    span: *span,
                }],
            });
        }

        let required = self.broadcast_len(inner);
        if required > max_ops {
            return Err(BroadcastLimitExceeded {
                required,
                limit: max_ops,
            });
        }
        let mut ops = Vec::new();
        if ops.try_reserve_exact(required).is_err() {
            return Err(BroadcastLimitExceeded {
                required,
                limit: max_ops,
            });
        }
        let group = self.iter_expanded(op);
        for item in group.ops {
            ops.push(item);
        }
        Ok(MaterializedGroup {
            condition: condition.cloned(),
            ops,
        })
    }

    fn qreg_size(&self, id: QRegId) -> usize {
        self.qreg(id).map_or(0, QRegSymbol::size)
    }

    fn creg_size(&self, id: CRegId) -> usize {
        self.creg(id).map_or(0, CRegSymbol::size)
    }

    fn qubit_ref_len(&self, qref: QubitRef) -> usize {
        match qref {
            QubitRef::Bit(_) => 1,
            QubitRef::Register(reg) => self.qreg_size(reg),
        }
    }

    fn gate_qubits_broadcast_len(&self, qubits: &[QubitRef]) -> usize {
        if qubits.is_empty() {
            return 0;
        }
        let mut reg_len: Option<usize> = None;
        for &qref in qubits {
            if let QubitRef::Register(reg) = qref {
                let size = self.qreg_size(reg);
                reg_len = Some(reg_len.map_or(size, |cur| cur.min(size)));
            }
        }
        reg_len.unwrap_or(1)
    }
}

/// Proof token wrapping a [`ResolvedProgram`] produced with zero [`Severity::Error`]
/// diagnostics and zero skipped or malformed AST constructs.
///
/// When obtained from [`crate::analyze`] or [`crate::analyze_with_options`], this
/// covers all four stages (lexing, parsing, include expansion, and semantic analysis).
/// When obtained directly from [`crate::analyze_program`], it certifies only the
/// supplied AST slice (including raw AST legality checks) and the semantic pass;
/// callers chaining staged [`crate::parse`] or [`crate::expand()`] calls manually
/// must also check `has_errors()` on those earlier outputs.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifiedProgram(ResolvedProgram);

impl VerifiedProgram {
    /// Borrows the underlying resolved program.
    pub fn as_resolved(&self) -> &ResolvedProgram {
        &self.0
    }

    /// Consumes the proof token and returns the underlying resolved program.
    pub fn into_resolved(self) -> ResolvedProgram {
        self.0
    }
}

impl Deref for VerifiedProgram {
    type Target = ResolvedProgram;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<ResolvedProgram> for VerifiedProgram {
    fn as_ref(&self) -> &ResolvedProgram {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq)]
enum AnalyzedProgram {
    Verified(VerifiedProgram),
    Partial(ResolvedProgram),
}

impl AnalyzedProgram {
    fn from_parts(program: ResolvedProgram, complete: bool, diagnostics: &[Diagnostic]) -> Self {
        if complete && !any_error(diagnostics) {
            Self::Verified(VerifiedProgram(program))
        } else {
            Self::Partial(program)
        }
    }

    fn as_partial(&self) -> &ResolvedProgram {
        match self {
            Self::Verified(verified) => verified.as_resolved(),
            Self::Partial(partial) => partial,
        }
    }

    fn as_verified(&self) -> Option<&VerifiedProgram> {
        match self {
            Self::Verified(verified) => Some(verified),
            Self::Partial(_) => None,
        }
    }

    fn into_verified(
        self,
        diagnostics: Vec<Diagnostic>,
    ) -> Result<VerifiedProgram, Vec<Diagnostic>> {
        match self {
            Self::Verified(verified) => Ok(verified),
            Self::Partial(_) => Err(diagnostics),
        }
    }
}

fn any_error(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// Output of running [`crate::analyze_program`] on an already-expanded program.
#[derive(Clone, Debug, PartialEq)]
pub struct AnalyzeOutput {
    program: AnalyzedProgram,
    diagnostics: Vec<Diagnostic>,
}

impl AnalyzeOutput {
    pub(crate) fn new(
        program: ResolvedProgram,
        complete: bool,
        diagnostics: Vec<Diagnostic>,
    ) -> Self {
        let program = AnalyzedProgram::from_parts(program, complete, &diagnostics);
        Self {
            program,
            diagnostics,
        }
    }

    /// Consumes this output without discarding diagnostics or the verification token.
    ///
    /// Returns `Ok(verified)` when analysis produced a valid [`VerifiedProgram`],
    /// or `Err(partial)` holding the partial [`ResolvedProgram`] for inspection,
    /// paired with all semantic diagnostics (including warnings).
    pub fn into_parts(self) -> (Result<VerifiedProgram, ResolvedProgram>, Vec<Diagnostic>) {
        match self.program {
            AnalyzedProgram::Verified(verified) => (Ok(verified), self.diagnostics),
            AnalyzedProgram::Partial(partial) => (Err(partial), self.diagnostics),
        }
    }

    /// Returns `true` if any diagnostic has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        any_error(&self.diagnostics)
    }

    /// Always available for IDE, LSP, and linter inspection, even when incomplete.
    pub fn partial_program(&self) -> &ResolvedProgram {
        self.program.as_partial()
    }

    /// Returns semantic diagnostics emitted for the analyzed statements.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Renders all semantic diagnostics against `sources` using [`RenderOptions::plain`].
    pub fn render_diagnostics(&self, sources: &SourceMap) -> String {
        render_diagnostics(&self.diagnostics, sources)
    }

    /// Renders all semantic diagnostics against `sources` with `options`.
    pub fn render_diagnostics_with(&self, sources: &SourceMap, options: &RenderOptions) -> String {
        render_diagnostics_with(&self.diagnostics, sources, options)
    }

    /// Returns `Some` only when analysis completed with zero skipped/errored
    /// constructs and zero [`Severity::Error`] diagnostics.
    pub fn verified(&self) -> Option<&VerifiedProgram> {
        self.program.as_verified()
    }

    /// Extracts the [`VerifiedProgram`], or returns the collected diagnostics if unverified.
    pub fn into_verified(self) -> Result<VerifiedProgram, Vec<Diagnostic>> {
        self.program.into_verified(self.diagnostics)
    }
}

/// Owned components unpacked from [`FullAnalyzeOutput::into_parts`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct FullAnalyzeParts {
    /// Source map containing the root file and every resolved include file.
    pub sources: SourceMap,
    /// Identifier assigned to the root source file.
    pub root: SourceId,
    /// Comments collected from the root file and the first expansion of each included file.
    pub comments: Vec<Comment>,
    /// Directed `include` edges recorded during expansion (including deduplicated directives).
    pub include_edges: Vec<IncludeEdge>,
    /// Merged diagnostics across lexing, parsing, expansion, and semantic analysis.
    pub diagnostics: Vec<Diagnostic>,
    /// Verified program when all four stages succeeded completely, or the partial program otherwise.
    pub program: Result<VerifiedProgram, ResolvedProgram>,
}

impl FullAnalyzeParts {
    /// Renders all merged diagnostics against [`Self::sources`] using [`RenderOptions::plain`].
    pub fn render_diagnostics(&self) -> String {
        render_diagnostics(&self.diagnostics, &self.sources)
    }

    /// Renders all merged diagnostics against [`Self::sources`] with `options`.
    pub fn render_diagnostics_with(&self, options: &RenderOptions) -> String {
        render_diagnostics_with(&self.diagnostics, &self.sources, options)
    }
}

/// Output of the one-shot [`crate::analyze`] and [`crate::analyze_with_options`] pipeline.
#[derive(Clone, Debug, PartialEq)]
pub struct FullAnalyzeOutput {
    sources: SourceMap,
    root: SourceId,
    comments: Vec<Comment>,
    include_edges: Vec<IncludeEdge>,
    diagnostics: Vec<Diagnostic>,
    program: AnalyzedProgram,
}

impl FullAnalyzeOutput {
    pub(crate) fn new(
        sources: SourceMap,
        root: SourceId,
        comments: Vec<Comment>,
        include_edges: Vec<IncludeEdge>,
        diagnostics: Vec<Diagnostic>,
        program: ResolvedProgram,
        complete: bool,
    ) -> Self {
        let program = AnalyzedProgram::from_parts(program, complete, &diagnostics);
        Self {
            sources,
            root,
            comments,
            include_edges,
            diagnostics,
            program,
        }
    }

    /// Returns the source map containing the root file and every resolved include file.
    pub fn sources(&self) -> &SourceMap {
        &self.sources
    }

    /// Returns the [`SourceId`] assigned to the root source file.
    pub const fn root(&self) -> SourceId {
        self.root
    }

    /// Returns collected comments from the root file and the first expansion of each included file.
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// Returns directed `include` edges recorded in expansion order.
    pub fn include_edges(&self) -> &[IncludeEdge] {
        &self.include_edges
    }

    /// Returns merged diagnostics across lexing, parsing, expansion, and semantic analysis.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Renders all merged diagnostics against [`Self::sources`] using [`RenderOptions::plain`].
    pub fn render_diagnostics(&self) -> String {
        render_diagnostics(&self.diagnostics, &self.sources)
    }

    /// Renders all merged diagnostics against [`Self::sources`] with `options`.
    pub fn render_diagnostics_with(&self, options: &RenderOptions) -> String {
        render_diagnostics_with(&self.diagnostics, &self.sources, options)
    }

    /// Returns `true` if any diagnostic across all stages has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        any_error(&self.diagnostics)
    }

    /// Always available for IDE, LSP, and linter inspection, even when incomplete.
    pub fn partial_program(&self) -> &ResolvedProgram {
        self.program.as_partial()
    }

    /// Returns `Some` only when all four stages reported zero [`Severity::Error`]
    /// diagnostics and semantic analysis skipped zero constructs.
    pub fn verified(&self) -> Option<&VerifiedProgram> {
        self.program.as_verified()
    }

    /// Extracts the [`VerifiedProgram`], or returns all merged diagnostics if unverified.
    ///
    /// Use [`FullAnalyzeOutput::into_parts`] to retain [`SourceMap`], warnings,
    /// comments, and `include` edges alongside the verification result.
    pub fn into_verified(self) -> Result<VerifiedProgram, Vec<Diagnostic>> {
        self.program.into_verified(self.diagnostics)
    }

    /// Consumes this output into its owned components without discarding the
    /// [`SourceMap`], warnings, comments, `include` edges, or verification token.
    pub fn into_parts(self) -> FullAnalyzeParts {
        let program = match self.program {
            AnalyzedProgram::Verified(verified) => Ok(verified),
            AnalyzedProgram::Partial(partial) => Err(partial),
        };
        FullAnalyzeParts {
            sources: self.sources,
            root: self.root,
            comments: self.comments,
            include_edges: self.include_edges,
            diagnostics: self.diagnostics,
            program,
        }
    }
}
