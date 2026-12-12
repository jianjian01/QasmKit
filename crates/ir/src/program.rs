//! Editable, flat program tables. Handles are local to their owning program.

use std::collections::TryReserveError;

use crate::{
    BlockId, Control, ExprId, GateBarrierTargets, GateBodyOp, GateDef, GateDefKind, GateId,
    GateParamId, GateTarget, Modifier, QubitId, QubitRegId, VarId, gate,
};
use qasmkit_common::{Span, UnsignedInt};

/// Contiguous slice of the logical qubit pool representing a declared quantum register.
///
/// Register index 0 is least significant. State-vector index bit `offset + i`
/// represents register element `i`. In a [`crate::StandardGate`] matrix the
/// first operand is locally most significant, regardless of its logical ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QubitReg {
    /// Register name (unique within [`IrProgram::qregs`]).
    pub name: String,
    /// Starting global [`QubitId`] offset in `0..num_qubits`.
    pub offset: u32,
    /// Number of qubits in this register (may be `0` when lowered from relaxed QASM 2).
    pub len: u32,
    /// Source span of the register declaration.
    pub span: Span,
}

impl QubitReg {
    /// Creates a quantum register descriptor.
    pub fn new(name: impl Into<String>, offset: u32, len: u32, span: Span) -> Self {
        Self {
            name: name.into(),
            offset,
            len,
            span,
        }
    }
}

/// Quantum operand addressed by a top-level operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QubitOperand {
    /// Static index into the program's logical qubit pool.
    Static(QubitId),
}

/// Classical storage type for variables in [`IrProgram::vars`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ClassicalType {
    /// Single classical bit (zero-initialized when mutable without an explicit `init`).
    Bit,
    /// Little-endian bit register of `n` bits (`0` allowed for relaxed QASM 2 compatibility).
    BitReg(u32),
}

/// Lexical lifetime scope of a [`ClassicalVar`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VarScope {
    /// Program-wide global storage declared before the entry block.
    Global,
}

/// External I/O linkage of a [`ClassicalVar`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IoKind {
    /// Internal program storage (neither an input nor an output parameter).
    Local,
}

/// Declaration of a classical variable or bit register.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassicalVar {
    /// Variable name (unique among [`VarScope::Global`] variables).
    pub name: String,
    /// Storage type.
    pub ty: ClassicalType,
    /// Lexical scope.
    pub scope: VarScope,
    /// Input/output linkage.
    pub io: IoKind,
    /// Whether writes to this variable are forbidden.
    pub is_const: bool,
    /// Optional initializer evaluated once in declaration order before the entry block.
    pub init: Option<ExprId>,
    /// Source span of the declaration.
    pub span: Span,
}

impl ClassicalVar {
    /// Creates a mutable, zero-initialized global scalar [`ClassicalType::Bit`] variable.
    pub fn bit(name: impl Into<String>, span: Span) -> Self {
        Self {
            name: name.into(),
            ty: ClassicalType::Bit,
            scope: VarScope::Global,
            io: IoKind::Local,
            is_const: false,
            init: None,
            span,
        }
    }

    /// Creates a mutable, zero-initialized global [`ClassicalType::BitReg`] variable.
    pub fn bit_reg(name: impl Into<String>, len: u32, span: Span) -> Self {
        Self {
            name: name.into(),
            ty: ClassicalType::BitReg(len),
            scope: VarScope::Global,
            io: IoKind::Local,
            is_const: false,
            init: None,
            span,
        }
    }
}

/// Scalar classical bit destination or source referencing either [`ClassicalType::Bit`]
/// (`index == 0`) or bit `index < n` of [`ClassicalType::BitReg`]`(n)`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClbitRef {
    /// Owning classical variable handle.
    pub var: VarId,
    /// Zero-based bit offset within the variable.
    pub index: u32,
}

impl ClbitRef {
    /// Creates a reference to bit `index` of `var`.
    pub const fn new(var: VarId, index: u32) -> Self {
        Self { var, index }
    }
}

/// Classical angle or power argument passed to a gate call or modifier.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Param {
    /// Static finite real angle fast path (zero arena indirection).
    Float(f64),
    /// Parameterized, gate-local, or runtime classical expression in [`IrProgram::exprs`].
    Expr(ExprId),
}

/// Unary operator in [`ExprNode::Unary`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// Numeric negation (`-x`).
    Neg,
    /// Bitwise complement (`~x`).
    BitNot,
    /// Logical negation (`!x`).
    LogicalNot,
}

/// Binary operator in [`ExprNode::Binary`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Addition (`+`).
    Add,
    /// Subtraction (`-`).
    Sub,
    /// Multiplication (`*`).
    Mul,
    /// Division (`/`).
    Div,
    /// Remainder (`%`).
    Rem,
    /// Exponentiation (`^` / `**`).
    Pow,
    /// Bitwise AND (`&`).
    BitAnd,
    /// Bitwise OR (`|`).
    BitOr,
    /// Bitwise XOR (`^`).
    BitXor,
    /// Bitwise shift left (`<<`).
    Shl,
    /// Bitwise shift right (`>>`).
    Shr,
    /// Equality (`==`).
    Eq,
    /// Inequality (`!=`).
    Ne,
    /// Less than (`<`).
    Lt,
    /// Less than or equal (`<=`).
    Le,
    /// Greater than (`>`).
    Gt,
    /// Greater than or equal (`>=`).
    Ge,
    /// Logical AND (`&&`).
    LogicalAnd,
    /// Logical OR (`||`).
    LogicalOr,
}

/// Built-in mathematical or bit-counting function in [`ExprNode::MathCall`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MathFunc {
    /// Sine (`sin(x)`, 1 real/numeric arg).
    Sin,
    /// Cosine (`cos(x)`, 1 real/numeric arg).
    Cos,
    /// Tangent (`tan(x)`, 1 real/numeric arg).
    Tan,
    /// Natural exponential (`exp(x)`, 1 real/numeric arg).
    Exp,
    /// Natural logarithm (`ln(x)`, 1 real/numeric arg).
    Ln,
    /// Square root (`sqrt(x)`, 1 real/numeric arg).
    Sqrt,
    /// Arcsine (`arcsin(x)`, 1 real/numeric arg).
    ArcSin,
    /// Arccosine (`arccos(x)`, 1 real/numeric arg).
    ArcCos,
    /// Arctangent (`arctan(x)`, 1 real/numeric arg).
    ArcTan,
    /// Absolute value (`abs(x)`, 1 numeric arg; real-only inside gate bodies).
    Abs,
    /// Ceiling (`ceiling(x)`, 1 real/numeric arg).
    Ceiling,
    /// Floor (`floor(x)`, 1 real/numeric arg).
    Floor,
    /// Modulo (`mod(x, y)`, 2 numeric args; real-only inside gate bodies).
    Mod,
    /// Population count of set bits (`popcount(x)`, 1 `BitReg`/`UInt` arg, forbidden inside gate bodies).
    Popcount,
}

/// Expression tree node stored flat in [`IrProgram::exprs`].
///
/// Every node must have a single parent (strict tree ownership, no cycles or sharing).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ExprNode {
    /// Boolean literal.
    Bool(bool, Span),
    /// Arbitrary-width non-negative integer literal (used by QASM 2 `creg == uint` and QASM 3 literals).
    UnsignedInt(UnsignedInt, Span),
    /// Signed 64-bit integer literal.
    Int(i64, Span),
    /// IEEE-754 double literal (must be finite unless `VerifyOptions::allow_non_finite_const`).
    Float(f64, Span),
    /// Mathematical constant `pi`.
    Pi(Span),
    /// Read a global classical variable.
    Var(VarId, Span),
    /// Read a single bit from a [`ClassicalType::Bit`] or [`ClassicalType::BitReg`].
    Clbit(ClbitRef, Span),
    /// Read a formal real parameter inside a [`GateDef`] body (forbidden in top-level blocks).
    GateParam(GateParamId, Span),
    /// Unary operation.
    Unary {
        /// Operator kind.
        op: UnaryOp,
        /// Child operand handle.
        operand: ExprId,
        /// Source span of the unary expression.
        span: Span,
    },
    /// Binary operation.
    Binary {
        /// Operator kind.
        op: BinaryOp,
        /// Left-hand child handle.
        lhs: ExprId,
        /// Right-hand child handle.
        rhs: ExprId,
        /// Source span of the binary expression.
        span: Span,
    },
    /// Built-in math function call.
    MathCall {
        /// Function identifier.
        func: MathFunc,
        /// Ordered argument expression handles.
        args: Vec<ExprId>,
        /// Source span of the call expression.
        span: Span,
    },
}

/// Ordered sequence of operations forming an entry or branch block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// Instructions executed sequentially in this block.
    pub ops: Vec<Op>,
}

/// Explicit target representation for top-level [`Op::Barrier`] (no empty-list sentinel collision).
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BarrierTargets {
    /// Barrier across all qubits in `0..num_qubits` (`O(1)` storage).
    All,
    /// Barrier across the contiguous prefix `0..count` (`count <= num_qubits`, `O(1)` storage).
    /// `Prefix(0)` is a valid no-op barrier (for example, `barrier;` placed before any `qreg`).
    Prefix(u32),
    /// Explicit ordered, duplicate-free qubit target list (empty `vec![]` is a no-op barrier,
    /// for example `barrier z;` on a zero-length register).
    Qubits(Vec<QubitOperand>),
}

/// Classical destination written by a measurement or assignment.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AssignTarget {
    /// Whole classical variable (for example a scalar [`ClassicalType::Bit`]).
    Var(VarId),
    /// Single classical bit within a [`ClassicalType::Bit`] or [`ClassicalType::BitReg`].
    Clbit(ClbitRef),
}

/// Top-level or branch instruction stored in a [`Block`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Op {
    /// Apply a standard, user-defined composite, or opaque unitary gate.
    GateCall {
        /// Callee gate.
        target: GateTarget,
        /// Ordered modifier chain (outermost first).
        modifiers: Vec<Modifier<QubitOperand>>,
        /// Classical angle parameters.
        params: Vec<Param>,
        /// Bare target qubit operands, excluding modifier controls.
        targets: Vec<QubitOperand>,
        /// Source span of the gate call.
        span: Span,
    },
    /// Projective Z-basis measurement of a single qubit (`target: None` represents OpenQASM 3 discarded `measure q;`).
    Measure {
        /// Measured qubit operand.
        qubit: QubitOperand,
        /// Optional classical bit destination.
        target: Option<AssignTarget>,
        /// Source span of the measurement.
        span: Span,
    },
    /// Reset a single qubit to `|0>`.
    Reset {
        /// Qubit operand reset to `|0>`.
        qubit: QubitOperand,
        /// Source span of the reset.
        span: Span,
    },
    /// Ordering barrier across explicit [`BarrierTargets`].
    Barrier {
        /// Qubit targets synchronized by this barrier.
        targets: BarrierTargets,
        /// Source span of the barrier.
        span: Span,
    },
    /// Structured conditional branch (QASM 2 `if (c == k) op;` lowers to `else_block: None`).
    If {
        /// Boolean condition expression handle in [`IrProgram::exprs`].
        condition: ExprId,
        /// Block executed when `condition` evaluates to `true`.
        then_block: BlockId,
        /// Optional block executed when `condition` evaluates to `false`.
        else_block: Option<BlockId>,
        /// Source span of the conditional statement.
        span: Span,
    },
}

/// Editable, unverified IR program storing flat declaration, block, and expression tables.
///
/// Prefer [`crate::IrBuilder`] for incremental construction and [`crate::VerifiedIr`]
/// for read-only downstream consumption. Call [`IrProgram::into_verified`] or
/// [`IrProgram::validate`] before executing or exporting.
#[derive(Clone, Debug, PartialEq)]
pub struct IrProgram {
    /// Total number of logical qubits allocated in this program.
    pub num_qubits: u32,
    /// Declared quantum registers covering disjoint ranges inside `0..num_qubits`.
    pub qregs: Vec<QubitReg>,
    /// Optional physical qubit mapping (`len == 0` or `len == num_qubits`).
    pub hardware_qubits: Vec<Option<u32>>,
    /// Declared classical variables and registers.
    pub vars: Vec<ClassicalVar>,
    /// Declared composite and opaque gate definitions.
    pub gates: Vec<GateDef>,
    /// Basic blocks, indexed by [`BlockId`].
    pub blocks: Vec<Block>,
    /// Root entry block handle.
    pub entry: BlockId,
    /// Flat expression pool, indexed by [`ExprId`].
    pub exprs: Vec<ExprNode>,
}

impl Default for IrProgram {
    /// An empty circuit with a single entry block.
    fn default() -> Self {
        Self {
            num_qubits: 0,
            qregs: vec![],
            hardware_qubits: vec![],
            vars: vec![],
            gates: vec![],
            blocks: vec![Block::default()],
            entry: BlockId::new(0),
            exprs: vec![],
        }
    }
}

impl IrProgram {
    /// Returns the entry [`Block`], if `self.entry` is in bounds.
    pub fn entry_block(&self) -> Option<&Block> {
        self.block(self.entry)
    }

    /// Looks up a [`Block`] by [`BlockId`].
    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks.get(id.index())
    }

    /// Looks up a [`GateDef`] by [`GateId`].
    pub fn gate(&self, id: GateId) -> Option<&GateDef> {
        self.gates.get(id.index())
    }

    /// Looks up an [`ExprNode`] by [`ExprId`].
    pub fn expr(&self, id: ExprId) -> Option<&ExprNode> {
        self.exprs.get(id.index())
    }

    /// Looks up a [`ClassicalVar`] by [`VarId`].
    pub fn var(&self, id: VarId) -> Option<&ClassicalVar> {
        self.vars.get(id.index())
    }

    /// Looks up a [`QubitReg`] by [`QubitRegId`].
    pub fn qreg(&self, id: QubitRegId) -> Option<&QubitReg> {
        self.qregs.get(id.index())
    }

    /// Fallibly clones the entire program without aborting on allocation failure.
    pub(crate) fn try_clone(&self) -> Result<Self, TryReserveError> {
        Ok(Self {
            num_qubits: self.num_qubits,
            qregs: try_clone_vec(&self.qregs, try_clone_qreg)?,
            hardware_qubits: try_clone_copy_vec(&self.hardware_qubits)?,
            vars: try_clone_vec(&self.vars, try_clone_var)?,
            gates: try_clone_vec(&self.gates, try_clone_gate)?,
            blocks: try_clone_vec(&self.blocks, try_clone_block)?,
            entry: self.entry,
            exprs: try_clone_vec(&self.exprs, try_clone_expr)?,
        })
    }
}

fn try_clone_string(s: &str) -> Result<String, TryReserveError> {
    let mut out = String::new();
    out.try_reserve_exact(s.len())?;
    out.push_str(s);
    Ok(out)
}

fn try_clone_copy_vec<T: Copy>(src: &[T]) -> Result<Vec<T>, TryReserveError> {
    let mut out = Vec::new();
    out.try_reserve_exact(src.len())?;
    out.extend_from_slice(src);
    Ok(out)
}

fn try_clone_vec<T>(
    src: &[T],
    f: impl Fn(&T) -> Result<T, TryReserveError>,
) -> Result<Vec<T>, TryReserveError> {
    let mut out = Vec::new();
    out.try_reserve_exact(src.len())?;
    for item in src {
        out.push(f(item)?);
    }
    Ok(out)
}

fn try_clone_qreg(r: &QubitReg) -> Result<QubitReg, TryReserveError> {
    Ok(QubitReg {
        name: try_clone_string(&r.name)?,
        offset: r.offset,
        len: r.len,
        span: r.span,
    })
}

fn try_clone_var(v: &ClassicalVar) -> Result<ClassicalVar, TryReserveError> {
    Ok(ClassicalVar {
        name: try_clone_string(&v.name)?,
        ty: v.ty,
        scope: v.scope,
        io: v.io,
        is_const: v.is_const,
        init: v.init,
        span: v.span,
    })
}

fn try_clone_modifier<Q: Copy>(m: &Modifier<Q>) -> Result<Modifier<Q>, TryReserveError> {
    Ok(match m {
        Modifier::Inv => Modifier::Inv,
        Modifier::Pow(p) => Modifier::Pow(*p),
        Modifier::Controls(group) => Modifier::Controls(try_clone_vec(group, |c| {
            Ok(Control {
                qubit: c.qubit,
                value: c.value,
            })
        })?),
    })
}

fn try_clone_gate_body_op(op: &GateBodyOp) -> Result<GateBodyOp, TryReserveError> {
    Ok(match op {
        GateBodyOp::GateCall {
            target,
            modifiers,
            params,
            targets,
            span,
        } => GateBodyOp::GateCall {
            target: *target,
            modifiers: try_clone_vec(modifiers, try_clone_modifier)?,
            params: try_clone_copy_vec(params)?,
            targets: try_clone_copy_vec(targets)?,
            span: *span,
        },
        GateBodyOp::Barrier { targets, span } => GateBodyOp::Barrier {
            targets: match targets {
                GateBarrierTargets::AllParams => GateBarrierTargets::AllParams,
                GateBarrierTargets::Qubits(ids) => {
                    GateBarrierTargets::Qubits(try_clone_copy_vec(ids)?)
                }
            },
            span: *span,
        },
    })
}

fn try_clone_gate(g: &GateDef) -> Result<GateDef, TryReserveError> {
    Ok(GateDef {
        name: try_clone_string(&g.name)?,
        params: try_clone_vec(&g.params, |s| try_clone_string(s))?,
        qubits: try_clone_vec(&g.qubits, |s| try_clone_string(s))?,
        kind: match &g.kind {
            GateDefKind::Composite { body } => GateDefKind::Composite {
                body: try_clone_vec(body, try_clone_gate_body_op)?,
            },
            GateDefKind::Opaque => GateDefKind::Opaque,
        },
        span: g.span,
    })
}

fn try_clone_op(op: &Op) -> Result<Op, TryReserveError> {
    Ok(match op {
        Op::GateCall {
            target,
            modifiers,
            params,
            targets,
            span,
        } => Op::GateCall {
            target: *target,
            modifiers: try_clone_vec(modifiers, try_clone_modifier)?,
            params: try_clone_copy_vec(params)?,
            targets: try_clone_copy_vec(targets)?,
            span: *span,
        },
        Op::Measure {
            qubit,
            target,
            span,
        } => Op::Measure {
            qubit: *qubit,
            target: target.clone(),
            span: *span,
        },
        Op::Reset { qubit, span } => Op::Reset {
            qubit: *qubit,
            span: *span,
        },
        Op::Barrier { targets, span } => Op::Barrier {
            targets: match targets {
                BarrierTargets::All => BarrierTargets::All,
                BarrierTargets::Prefix(k) => BarrierTargets::Prefix(*k),
                BarrierTargets::Qubits(qs) => BarrierTargets::Qubits(try_clone_copy_vec(qs)?),
            },
            span: *span,
        },
        Op::If {
            condition,
            then_block,
            else_block,
            span,
        } => Op::If {
            condition: *condition,
            then_block: *then_block,
            else_block: *else_block,
            span: *span,
        },
    })
}

fn try_clone_block(b: &Block) -> Result<Block, TryReserveError> {
    Ok(Block {
        ops: try_clone_vec(&b.ops, try_clone_op)?,
    })
}

fn try_clone_expr(e: &ExprNode) -> Result<ExprNode, TryReserveError> {
    Ok(match e {
        ExprNode::Bool(v, s) => ExprNode::Bool(*v, *s),
        ExprNode::UnsignedInt(u, s) => ExprNode::UnsignedInt(u.try_clone()?, *s),
        ExprNode::Int(v, s) => ExprNode::Int(*v, *s),
        ExprNode::Float(v, s) => ExprNode::Float(*v, *s),
        ExprNode::Pi(s) => ExprNode::Pi(*s),
        ExprNode::Var(id, s) => ExprNode::Var(*id, *s),
        ExprNode::Clbit(c, s) => ExprNode::Clbit(*c, *s),
        ExprNode::GateParam(id, s) => ExprNode::GateParam(*id, *s),
        ExprNode::Unary { op, operand, span } => ExprNode::Unary {
            op: *op,
            operand: *operand,
            span: *span,
        },
        ExprNode::Binary { op, lhs, rhs, span } => ExprNode::Binary {
            op: *op,
            lhs: *lhs,
            rhs: *rhs,
            span: *span,
        },
        ExprNode::MathCall { func, args, span } => ExprNode::MathCall {
            func: *func,
            args: try_clone_copy_vec(args)?,
            span: *span,
        },
    })
}

impl Op {
    /// Direct child block edges, `then` branch before `else` branch.
    pub fn child_blocks(&self) -> impl DoubleEndedIterator<Item = BlockId> {
        match self {
            Self::If {
                then_block,
                else_block,
                ..
            } => [Some(*then_block), *else_block],
            Self::GateCall { .. }
            | Self::Reset { .. }
            | Self::Measure { .. }
            | Self::Barrier { .. } => [None, None],
        }
        .into_iter()
        .flatten()
    }

    /// Bare call arguments, excluding modifier powers.
    pub fn parameters(&self) -> &[Param] {
        match self {
            Self::GateCall { params, .. } => params,
            _ => &[],
        }
    }

    /// Returns the source span of this operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::GateCall { span, .. }
            | Self::Reset { span, .. }
            | Self::Measure { span, .. }
            | Self::Barrier { span, .. }
            | Self::If { span, .. } => *span,
        }
    }

    /// Control operands in source order, including negative controls.
    pub fn controls(&self) -> impl Iterator<Item = &Control<QubitOperand>> {
        gate::controls(match self {
            Self::GateCall { modifiers, .. } => modifiers,
            _ => &[],
        })
    }
}

impl ExprNode {
    /// Direct child expression handles in evaluation order. No handle is dereferenced.
    pub fn children(&self) -> impl DoubleEndedIterator<Item = ExprId> + '_ {
        (0..self.child_count()).filter_map(|i| self.child(i))
    }

    /// Number of child expression handles, excluding declaration references.
    pub fn child_count(&self) -> usize {
        match self {
            Self::Unary { .. } => 1,
            Self::Binary { .. } => 2,
            Self::MathCall { args, .. } => args.len(),
            Self::Var(..)
            | Self::GateParam(..)
            | Self::Clbit(..)
            | Self::Bool(..)
            | Self::Float(..)
            | Self::Int(..)
            | Self::UnsignedInt(..)
            | Self::Pi(..) => 0,
        }
    }

    /// Looks up one direct child handle without indexing the program's expression pool.
    pub fn child(&self, index: usize) -> Option<ExprId> {
        match (self, index) {
            (Self::Unary { operand, .. }, 0) => Some(*operand),
            (Self::Binary { lhs, .. }, 0) => Some(*lhs),
            (Self::Binary { rhs, .. }, 1) => Some(*rhs),
            (Self::MathCall { args, .. }, i) => args.get(i).copied(),
            _ => None,
        }
    }

    /// Returns the source span of this expression node.
    pub const fn span(&self) -> Span {
        match self {
            Self::Bool(_, s)
            | Self::UnsignedInt(_, s)
            | Self::Int(_, s)
            | Self::Float(_, s)
            | Self::Pi(s)
            | Self::Var(_, s)
            | Self::Clbit(_, s)
            | Self::GateParam(_, s)
            | Self::Unary { span: s, .. }
            | Self::Binary { span: s, .. }
            | Self::MathCall { span: s, .. } => *s,
        }
    }
}
