//! Execution requirements of the reachable circuit.
use crate::{
    BinaryOp, ClassicalType, ExprId, ExprNode, GateBodyOp, GateDefKind, GateId, GateTarget,
    IrError, IrProgram, Modifier, Op, Param, QubitOperand, StandardGate,
};
use qasmkit_common::Span;
use std::collections::HashSet;
use std::collections::TryReserveError;
use std::ops::{BitOr, BitOrAssign};

/// Bitflags summarizing the execution capabilities required by the reachable circuit.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct IrCapabilities(u32);

impl IrCapabilities {
    /// No special execution capabilities required (pure unitary without modifiers or user gates).
    pub const EMPTY: Self = Self(0);
    /// Reachable path contains at least one measurement.
    pub const MEASURE: Self = Self(1 << 0);
    /// Measurement in a branch, or a later non-barrier use of a measured qubit.
    pub const MID_CIRCUIT_MEASURE: Self = Self(1 << 1);
    /// Reachable path contains at least one qubit reset.
    pub const RESET: Self = Self(1 << 2);
    /// Reachable path contains a single-branch `if` without an `else` block.
    pub const FORWARD_BRANCH: Self = Self(1 << 3);
    /// Reachable path contains an `if/else` or multi-way branch.
    pub const ELSE_OR_SWITCH: Self = Self(1 << 4);
    /// Explicit initialization or a condition beyond register equality with an unsigned literal.
    pub const CLASSICAL_COMPUTE: Self = Self(1 << 6);
    /// A parameter or exponent depends on mutable classical storage.
    pub const DYNAMIC_ANGLES: Self = Self(1 << 7);
    /// Reachable gate call carries a non-empty modifier chain.
    pub const GATE_MODIFIERS: Self = Self(1 << 8);
    /// Reachable path calls at least one un-inlined composite user gate.
    pub const USER_GATES: Self = Self(1 << 9);
    /// Reachable path calls at least one opaque gate.
    pub const OPAQUE_GATES: Self = Self(1 << 10);
    /// Reachable path (including transitive composite gate bodies) contains an explicit `GPhase`.
    pub const GLOBAL_PHASE: Self = Self(1 << 11);
    /// At least one logical qubit has a physical binding.
    pub const HARDWARE_QUBITS: Self = Self(1 << 14);
    /// An exponent falls outside the bounded static integer class.
    /// Negated integer literals within the supported bounds do not set this flag.
    ///
    /// Covers fractional/irrational powers, integers beyond exact host bounds
    /// (`|f64| > 2^53`, `UnsignedInt > i64::MAX`, or `-i64::MIN`), compound or
    /// dynamic expressions, and non-finite constants.
    pub const GENERAL_POWER: Self = Self(1 << 21);
}

/// Coarse execution tier derived from [`IrCapabilities`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IrProfile {
    /// Pure unitary circuit: no measurement, no reset, no classical control flow, static angles.
    PureUnitary,
    /// Static terminal-measurement circuit: per-qubit terminal measurements only, no reset/branch/loop.
    Static,
    /// Circuit using branching, reset or nonterminal measurement.
    DynamicFeedback,
    /// Program requiring classical computation, dynamic angles or general powers.
    FullHybrid,
}

impl BitOr for IrCapabilities {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for IrCapabilities {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl IrCapabilities {
    /// Returns `true` if all capability bits in `flags` are set in `self`.
    pub const fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    /// Coarse classification. Consumers must still inspect individual requirements.
    pub fn profile(self) -> IrProfile {
        let hybrid = Self::CLASSICAL_COMPUTE | Self::DYNAMIC_ANGLES | Self::GENERAL_POWER;
        let feedback =
            Self::MID_CIRCUIT_MEASURE | Self::RESET | Self::FORWARD_BRANCH | Self::ELSE_OR_SWITCH;
        if self.0 & hybrid.0 != 0 {
            IrProfile::FullHybrid
        } else if self.0 & feedback.0 != 0 {
            IrProfile::DynamicFeedback
        } else if self.contains(Self::MEASURE) {
            IrProfile::Static
        } else {
            IrProfile::PureUnitary
        }
    }
}

fn allocation_error(_: TryReserveError) -> IrError {
    IrError::new(
        "IR001",
        Span::DUMMY,
        "cannot reserve capability analysis storage",
    )
}

fn is_register_test(p: &IrProgram, condition: ExprId) -> bool {
    let ExprNode::Binary {
        op: BinaryOp::Eq,
        lhs,
        rhs,
        ..
    } = p.exprs[condition.index()]
    else {
        return false;
    };
    matches!(
        (&p.exprs[lhs.index()], &p.exprs[rhs.index()]),
        (ExprNode::Var(var, _), ExprNode::UnsignedInt(..))
            | (ExprNode::UnsignedInt(..), ExprNode::Var(var, _))
            if matches!(
                p.vars[var.index()].ty,
                ClassicalType::Bit | ClassicalType::BitReg(_)
            )
    )
}

#[derive(Default)]
struct Calls {
    pending: Vec<GateId>,
    seen: HashSet<GateId>,
    expressions: Vec<ExprId>,
}

impl Calls {
    fn record<Q>(
        &mut self,
        p: &IrProgram,
        flags: &mut IrCapabilities,
        target: GateTarget,
        modifiers: &[Modifier<Q>],
        params: &[Param],
    ) -> Result<(), IrError> {
        use IrCapabilities as C;
        match target {
            GateTarget::Standard(StandardGate::GPhase) => *flags |= C::GLOBAL_PHASE,
            GateTarget::Standard(_) => (),
            GateTarget::User(id) => {
                self.seen.try_reserve(1).map_err(allocation_error)?;
                if self.seen.insert(id) {
                    self.pending.try_reserve(1).map_err(allocation_error)?;
                    self.pending.push(id);
                }
            }
        }
        if !modifiers.is_empty() {
            *flags |= C::GATE_MODIFIERS;
        }
        for modifier in modifiers {
            if let Modifier::Pow(power) = modifier {
                if !crate::power::classify_power(p, *power).is_bounded_integer() {
                    *flags |= C::GENERAL_POWER;
                }
                self.angle(p, flags, *power)?;
            }
        }
        for &param in params {
            self.angle(p, flags, param)?;
        }
        Ok(())
    }

    fn angle(
        &mut self,
        p: &IrProgram,
        flags: &mut IrCapabilities,
        param: Param,
    ) -> Result<(), IrError> {
        let Param::Expr(id) = param else {
            return Ok(());
        };
        let stack = &mut self.expressions;
        stack.try_reserve(1).map_err(allocation_error)?;
        stack.push(id);
        while let Some(id) = stack.pop() {
            let node = &p.exprs[id.index()];
            if let ExprNode::Var(var, _) | ExprNode::Clbit(crate::ClbitRef { var, .. }, _) = node
                && !p.vars[var.index()].is_const
            {
                *flags |= IrCapabilities::DYNAMIC_ANGLES;
            }
            let count = node.child_count();
            if count > 0 {
                stack.try_reserve(count).map_err(allocation_error)?;
                stack.extend(node.children());
            }
        }
        Ok(())
    }
}

/// Dense bitset ceiling (1,048,576 qubits = 128 KiB). Sparse circuits with
/// larger logical qubit spaces fall back to a `HashSet<u32>`.
const MAX_DENSE_QUBITS: usize = 1_048_576;

enum MeasuredSet {
    Empty,
    Dense(Vec<u64>),
    Sparse(HashSet<u32>),
}

impl MeasuredSet {
    fn contains(&self, qubit: QubitOperand) -> bool {
        let QubitOperand::Static(id) = qubit;
        match self {
            Self::Empty => false,
            Self::Dense(words) => {
                let idx = id.index();
                words
                    .get(idx >> 6)
                    .is_some_and(|w| (w >> (idx & 63)) & 1 != 0)
            }
            Self::Sparse(set) => set.contains(&id.as_u32()),
        }
    }

    fn insert(&mut self, qubit: QubitOperand, num_qubits: u32) -> Result<bool, IrError> {
        let QubitOperand::Static(id) = qubit;
        if matches!(self, Self::Empty) {
            let width = num_qubits as usize;
            if width <= MAX_DENSE_QUBITS {
                let word_count = width.div_ceil(64);
                let mut words = Vec::new();
                if words.try_reserve_exact(word_count).is_ok() {
                    words.extend(std::iter::repeat_n(0, word_count));
                    *self = Self::Dense(words);
                } else {
                    *self = Self::Sparse(HashSet::new());
                }
            } else {
                *self = Self::Sparse(HashSet::new());
            }
        }
        match self {
            Self::Empty => unreachable!(),
            Self::Dense(words) => {
                let idx = id.index();
                let word = &mut words[idx >> 6];
                let mask = 1u64 << (idx & 63);
                let fresh = (*word & mask) == 0;
                *word |= mask;
                Ok(fresh)
            }
            Self::Sparse(set) => {
                set.try_reserve(1).map_err(allocation_error)?;
                Ok(set.insert(id.as_u32()))
            }
        }
    }
}

/// Called only after validating handles, ownership and acyclicity.
pub(crate) fn analyze(p: &IrProgram) -> Result<IrCapabilities, IrError> {
    use IrCapabilities as C;
    let mut flags = C::EMPTY;
    if p.hardware_qubits.iter().any(Option::is_some) {
        flags |= C::HARDWARE_QUBITS;
    }
    if p.vars.iter().any(|v| v.init.is_some()) {
        flags |= C::CLASSICAL_COMPUTE;
    }
    let mut calls = Calls::default();
    let mut measured = MeasuredSet::Empty;
    let mut stack = Vec::new();
    stack.try_reserve(1).map_err(allocation_error)?;
    stack.push((p.blocks[p.entry.index()].ops.iter(), false));
    while let Some((ops, nested)) = stack.last_mut() {
        let Some(op) = ops.next() else {
            stack.pop();
            continue;
        };
        match op {
            Op::GateCall {
                target,
                modifiers,
                params,
                targets,
                ..
            } => {
                if !matches!(measured, MeasuredSet::Empty)
                    && targets
                        .iter()
                        .chain(op.controls().map(|c| &c.qubit))
                        .any(|&q| measured.contains(q))
                {
                    flags |= C::MID_CIRCUIT_MEASURE;
                }
                calls.record(p, &mut flags, *target, modifiers, params)?;
            }
            Op::Measure { qubit, .. } => {
                flags |= C::MEASURE;
                if *nested || !measured.insert(*qubit, p.num_qubits)? {
                    flags |= C::MID_CIRCUIT_MEASURE;
                }
            }
            Op::Reset { qubit, .. } => {
                flags |= C::RESET;
                if measured.contains(*qubit) {
                    flags |= C::MID_CIRCUIT_MEASURE;
                }
            }
            Op::Barrier { .. } => (),
            Op::If {
                condition,
                else_block,
                ..
            } => {
                flags |= if else_block.is_some() {
                    C::ELSE_OR_SWITCH
                } else {
                    C::FORWARD_BRANCH
                };
                if !is_register_test(p, *condition) {
                    flags |= C::CLASSICAL_COMPUTE;
                }
                stack.try_reserve(2).map_err(allocation_error)?;
                for child in op.child_blocks().rev() {
                    stack.push((p.blocks[child.index()].ops.iter(), true));
                }
            }
        }
    }
    // Each reachable definition is scanned once, even for diamond call graphs.
    while let Some(id) = calls.pending.pop() {
        match &p.gates[id.index()].kind {
            GateDefKind::Opaque => flags |= C::OPAQUE_GATES,
            GateDefKind::Composite { body } => {
                flags |= C::USER_GATES;
                for op in body {
                    if let GateBodyOp::GateCall {
                        target,
                        modifiers,
                        params,
                        ..
                    } = op
                    {
                        calls.record(p, &mut flags, *target, modifiers, params)?;
                    }
                }
            }
        }
    }
    Ok(flags)
}
