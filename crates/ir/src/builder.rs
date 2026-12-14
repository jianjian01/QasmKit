//! Incremental construction with checked handles. Semantic checks run at verification.

use crate::{
    AssignTarget, BarrierTargets, Block, BlockId, ClassicalVar, ClbitRef, ExprId, ExprNode,
    GateBodyOp, GateDef, GateDefKind, GateId, GateTarget, IrError, IrProgram, Op, Param, QubitId,
    QubitOperand, QubitReg, QubitRegId, StandardGate, VarId, VerifiedIr, VerifyOptions,
};
use qasmkit_common::Span;

fn capacity_error(span: Span) -> IrError {
    IrError::new("IR001", span, "IR builder capacity exceeded")
}

fn append<T>(pool: &mut Vec<T>, item: T, span: Span) -> Result<u32, IrError> {
    let index = u32::try_from(pool.len()).map_err(|_| capacity_error(span))?;
    if index == u32::MAX {
        return Err(capacity_error(span));
    }
    pool.try_reserve(1).map_err(|_| capacity_error(span))?;
    pool.push(item);
    Ok(index)
}

/// Builds an [`IrProgram`] starting with a single empty entry block.
///
/// Table appends take amortized constant time for owned values. Register
/// declarations store only metadata. [`BlockBuilder::gate`] copies its
/// target slice in linear time. Apply [`VerifyOptions`] at verification
/// and enforce input limits separately while constructing large programs.
#[derive(Debug, Default)]
pub struct IrBuilder {
    program: IrProgram,
}

impl IrBuilder {
    /// Creates an empty builder containing one empty entry block.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a contiguous quantum register without materializing individual qubits.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the total width overflows `u32` or the register table cannot grow.
    pub fn add_qreg(
        &mut self,
        name: impl Into<String>,
        len: u32,
        span: Span,
    ) -> Result<QubitRegId, IrError> {
        let offset = self.program.num_qubits;
        let total = offset
            .checked_add(len)
            .ok_or_else(|| capacity_error(span))?;
        let reg = QubitReg::new(name, offset, len, span);
        let id = append(&mut self.program.qregs, reg, span)?;
        self.program.num_qubits = total;
        Ok(QubitRegId::new(id))
    }

    /// Resolves a register-relative index, checking both the register and the index.
    ///
    /// # Errors
    ///
    /// Returns `IR005` for an unknown register or an out-of-range index.
    pub fn qubit(&self, reg: QubitRegId, index: u32, span: Span) -> Result<QubitId, IrError> {
        let reg = self
            .program
            .qregs
            .get(reg.index())
            .filter(|r| index < r.len)
            .ok_or_else(|| IrError::new("IR005", span, "invalid register or qubit index"))?;
        // add_qreg checks the exclusive end before appending.
        Ok(QubitId::new(reg.offset + index))
    }

    /// Declares a mutable, zero-initialized global scalar classical bit.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the variable table cannot grow.
    pub fn add_bit(&mut self, name: impl Into<String>, span: Span) -> Result<VarId, IrError> {
        self.add_var(ClassicalVar::bit(name, span))
    }

    /// Declares a mutable, zero-initialized global classical bit register of length `len`.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the variable table cannot grow.
    pub fn add_bit_reg(
        &mut self,
        name: impl Into<String>,
        len: u32,
        span: Span,
    ) -> Result<VarId, IrError> {
        self.add_var(ClassicalVar::bit_reg(name, len, span))
    }

    /// Appends a custom [`ClassicalVar`] declaration.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the variable table cannot grow.
    pub fn add_var(&mut self, var: ClassicalVar) -> Result<VarId, IrError> {
        let span = var.span;
        append(&mut self.program.vars, var, span).map(VarId::new)
    }

    /// Appends a [`GateDef`] declaration.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the gate table cannot grow.
    pub fn define_gate(&mut self, gate: GateDef) -> Result<GateId, IrError> {
        let span = gate.span;
        append(&mut self.program.gates, gate, span).map(GateId::new)
    }

    /// Declares a composite gate with the given formals and body operations.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the gate table cannot grow.
    pub fn define_composite(
        &mut self,
        name: impl Into<String>,
        params: Vec<String>,
        qubits: Vec<String>,
        body: Vec<GateBodyOp>,
        span: Span,
    ) -> Result<GateId, IrError> {
        self.define_gate(GateDef::composite(name, params, qubits, body, span))
    }

    /// Declares an opaque gate with no IR decomposition.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the gate table cannot grow.
    pub fn declare_opaque(
        &mut self,
        name: impl Into<String>,
        params: Vec<String>,
        qubits: Vec<String>,
        span: Span,
    ) -> Result<GateId, IrError> {
        self.define_gate(GateDef {
            name: name.into(),
            params,
            qubits,
            kind: GateDefKind::Opaque,
            span,
        })
    }

    /// Appends an [`ExprNode`] to the program's expression pool and returns its handle.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the expression pool cannot grow.
    pub fn expr(&mut self, node: ExprNode) -> Result<ExprId, IrError> {
        let span = node.span();
        append(&mut self.program.exprs, node, span).map(ExprId::new)
    }

    /// Allocates a new empty [`Block`] and returns its handle.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block table cannot grow.
    pub fn add_block(&mut self, span: Span) -> Result<BlockId, IrError> {
        append(&mut self.program.blocks, Block::default(), span).map(BlockId::new)
    }

    /// Returns a [`BlockBuilder`] borrowing the block identified by `id` and the expression pool.
    ///
    /// # Errors
    ///
    /// Returns `IR005` for an unknown block.
    pub fn block(&mut self, id: BlockId, span: Span) -> Result<BlockBuilder<'_>, IrError> {
        let block = self
            .program
            .blocks
            .get_mut(id.index())
            .ok_or_else(|| IrError::new("IR005", span, "invalid block handle"))?;
        Ok(BlockBuilder {
            block,
            exprs: &mut self.program.exprs,
        })
    }

    /// Returns a [`BlockBuilder`] for the program's entry block.
    pub fn entry(&mut self) -> BlockBuilder<'_> {
        // The private program starts with an entry and only grows.
        BlockBuilder {
            block: &mut self.program.blocks[self.program.entry.index()],
            exprs: &mut self.program.exprs,
        }
    }

    /// Consumes the builder and returns the raw [`IrProgram`] without verifying it.
    pub fn build(self) -> IrProgram {
        self.program
    }

    /// Consumes the builder and validates the program under `options`.
    ///
    /// # Errors
    ///
    /// Returns verification errors for invalid IR or exhausted verification limits.
    pub fn build_verified(self, options: &VerifyOptions) -> Result<VerifiedIr, Vec<IrError>> {
        self.program
            .into_verified(options)
            .map_err(|(_, errors)| errors)
    }

    /// Consumes the builder and validates the program under default [`VerifyOptions`].
    ///
    /// # Errors
    ///
    /// Returns verification errors for invalid IR or exhausted default limits.
    pub fn build_verified_default(self) -> Result<VerifiedIr, Vec<IrError>> {
        self.build_verified(&VerifyOptions::default())
    }
}

/// Appends operations to one [`Block`] and expressions to its owning program.
#[derive(Debug)]
pub struct BlockBuilder<'a> {
    block: &'a mut Block,
    exprs: &'a mut Vec<ExprNode>,
}

impl BlockBuilder<'_> {
    /// Appends an [`ExprNode`] to the program's expression pool while borrowing this block.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the expression pool cannot grow.
    pub fn expr(&mut self, node: ExprNode) -> Result<ExprId, IrError> {
        let span = node.span();
        append(self.exprs, node, span).map(ExprId::new)
    }

    /// Appends an arbitrary [`Op`], preserving modifier and operand order.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn push(&mut self, op: Op) -> Result<&mut Self, IrError> {
        let span = op.span();
        append(&mut self.block.ops, op, span)?;
        Ok(self)
    }

    /// Applies an unmodified gate to static qubits.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the targets cannot be copied or the block cannot grow.
    pub fn gate(
        &mut self,
        target: GateTarget,
        params: Vec<Param>,
        targets: &[QubitId],
        span: Span,
    ) -> Result<&mut Self, IrError> {
        let mut operands = Vec::new();
        operands
            .try_reserve_exact(targets.len())
            .map_err(|_| capacity_error(span))?;
        operands.extend(targets.iter().copied().map(QubitOperand::Static));
        self.push(Op::GateCall {
            target,
            params,
            modifiers: Vec::new(),
            targets: operands,
            span,
        })
    }

    /// Measures `qubit` into an optional [`ClbitRef`] destination (or discards if `None`).
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn measure(
        &mut self,
        qubit: QubitId,
        target: Option<ClbitRef>,
        span: Span,
    ) -> Result<&mut Self, IrError> {
        self.push(Op::Measure {
            qubit: QubitOperand::Static(qubit),
            target: target.map(AssignTarget::Clbit),
            span,
        })
    }

    /// Measures `qubit` directly into a scalar [`crate::ClassicalType::Bit`] variable.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn measure_var(
        &mut self,
        qubit: QubitId,
        var: VarId,
        span: Span,
    ) -> Result<&mut Self, IrError> {
        self.push(Op::Measure {
            qubit: QubitOperand::Static(qubit),
            target: Some(AssignTarget::Var(var)),
            span,
        })
    }

    /// Resets `qubit` to `|0>`.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn reset(&mut self, qubit: QubitId, span: Span) -> Result<&mut Self, IrError> {
        self.push(Op::Reset {
            qubit: QubitOperand::Static(qubit),
            span,
        })
    }

    /// Appends a barrier across `targets`.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn barrier(&mut self, targets: BarrierTargets, span: Span) -> Result<&mut Self, IrError> {
        self.push(Op::Barrier { targets, span })
    }

    /// Appends a structured conditional branch guarded by `condition`.
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the block cannot grow.
    pub fn if_else(
        &mut self,
        condition: ExprId,
        then_block: BlockId,
        else_block: Option<BlockId>,
        span: Span,
    ) -> Result<&mut Self, IrError> {
        self.push(Op::If {
            condition,
            then_block,
            else_block,
            span,
        })
    }

    /// Applies an unmodified [`StandardGate`] with [`Span::DUMMY`].
    ///
    /// # Errors
    ///
    /// Returns `IR001` if the targets cannot be copied or the block cannot grow.
    pub fn std_gate(
        &mut self,
        gate: StandardGate,
        params: Vec<Param>,
        targets: &[QubitId],
    ) -> Result<&mut Self, IrError> {
        self.gate(GateTarget::Standard(gate), params, targets, Span::DUMMY)
    }

    /// Applies a Hadamard (`H`) gate to `qubit` with [`Span::DUMMY`].
    pub fn h(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::H, Vec::new(), &[qubit])
    }

    /// Applies a Pauli-X (`X`) gate to `qubit` with [`Span::DUMMY`].
    pub fn x(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::X, Vec::new(), &[qubit])
    }

    /// Applies a Pauli-Y (`Y`) gate to `qubit` with [`Span::DUMMY`].
    pub fn y(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Y, Vec::new(), &[qubit])
    }

    /// Applies a Pauli-Z (`Z`) gate to `qubit` with [`Span::DUMMY`].
    pub fn z(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Z, Vec::new(), &[qubit])
    }

    /// Applies a phase (`S`) gate to `qubit` with [`Span::DUMMY`].
    pub fn s(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::S, Vec::new(), &[qubit])
    }

    /// Applies an inverse phase (`Sdg`) gate to `qubit` with [`Span::DUMMY`].
    pub fn sdg(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Sdg, Vec::new(), &[qubit])
    }

    /// Applies a `T` gate to `qubit` with [`Span::DUMMY`].
    pub fn t(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::T, Vec::new(), &[qubit])
    }

    /// Applies an inverse `T` (`Tdg`) gate to `qubit` with [`Span::DUMMY`].
    pub fn tdg(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Tdg, Vec::new(), &[qubit])
    }

    /// Applies an `Rx(angle)` rotation to `qubit` with [`Span::DUMMY`].
    pub fn rx(&mut self, angle: f64, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Rx, vec![Param::Float(angle)], &[qubit])
    }

    /// Applies an `Ry(angle)` rotation to `qubit` with [`Span::DUMMY`].
    pub fn ry(&mut self, angle: f64, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Ry, vec![Param::Float(angle)], &[qubit])
    }

    /// Applies an `Rz(angle)` rotation to `qubit` with [`Span::DUMMY`].
    pub fn rz(&mut self, angle: f64, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Rz, vec![Param::Float(angle)], &[qubit])
    }

    /// Applies a phase gate `P(angle)` to `qubit` with [`Span::DUMMY`].
    pub fn p(&mut self, angle: f64, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::P, vec![Param::Float(angle)], &[qubit])
    }

    /// Applies a single-qubit Euler gate `U(theta, phi, lambda)` to `qubit` with [`Span::DUMMY`].
    pub fn u(
        &mut self,
        theta: f64,
        phi: f64,
        lambda: f64,
        qubit: QubitId,
    ) -> Result<&mut Self, IrError> {
        self.std_gate(
            StandardGate::U,
            vec![Param::Float(theta), Param::Float(phi), Param::Float(lambda)],
            &[qubit],
        )
    }

    /// Applies a controlled-NOT (`CX`) gate with [`Span::DUMMY`].
    pub fn cx(&mut self, control: QubitId, target: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Cx, Vec::new(), &[control, target])
    }

    /// Applies a controlled-Z (`CZ`) gate with [`Span::DUMMY`].
    pub fn cz(&mut self, control: QubitId, target: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Cz, Vec::new(), &[control, target])
    }

    /// Applies a `SWAP` gate between `a` and `b` with [`Span::DUMMY`].
    pub fn swap(&mut self, a: QubitId, b: QubitId) -> Result<&mut Self, IrError> {
        self.std_gate(StandardGate::Swap, Vec::new(), &[a, b])
    }

    /// Measures `qubit` into `clbit` with [`Span::DUMMY`].
    pub fn measure_to(&mut self, qubit: QubitId, clbit: ClbitRef) -> Result<&mut Self, IrError> {
        self.measure(qubit, Some(clbit), Span::DUMMY)
    }

    /// Resets `qubit` to `|0>` with [`Span::DUMMY`].
    pub fn reset_qubit(&mut self, qubit: QubitId) -> Result<&mut Self, IrError> {
        self.reset(qubit, Span::DUMMY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ergonomic_builder_and_verified_helpers() {
        let mut b = IrBuilder::new();
        let q = b.add_qreg("q", 2, Span::DUMMY).unwrap();
        let q0 = b.qubit(q, 0, Span::DUMMY).unwrap();
        let q1 = b.qubit(q, 1, Span::DUMMY).unwrap();
        let c = b.add_bit_reg("c", 2, Span::DUMMY).unwrap();
        b.entry()
            .reset_qubit(q0)
            .unwrap()
            .h(q0)
            .unwrap()
            .rz(0.5, q0)
            .unwrap()
            .cx(q0, q1)
            .unwrap()
            .measure_to(q0, ClbitRef::new(c, 0))
            .unwrap()
            .measure_to(q1, ClbitRef::new(c, 1))
            .unwrap();
        let verified = b.build_verified_default().unwrap();
        let stats = verified.stats().unwrap();
        assert_eq!(stats.num_qubits, 2);
        assert_eq!(stats.measure_count, 2);
        assert_eq!(stats.reset_count, 1);
        let inlined = verified.inline_gates().unwrap();
        assert_eq!(inlined.num_qubits(), 2);
    }
}
