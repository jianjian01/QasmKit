use crate::{
    Budget, ExecutionPlan, OutputKind, ResourceLimits, SimError, Simulator, compile::Evaluator,
    kernel::Kernel,
};
use qasmkit_ir::{BlockId, ExprId, ExprNode, InlineError, IrProgram, Op, Param, VerifiedIr};

/// Positional location of a floating-point literal in pre-inlining IR.
///
/// Slots are resolved against the exact block, operation, and expression pool
/// layout of the original [`VerifiedIr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ParameterSlot {
    /// A direct [`Param::Float`] argument in an [`Op::GateCall`].
    Gate {
        /// Entry or branch block.
        block: BlockId,
        /// Zero-based index among all operations in the block.
        operation: usize,
        /// Zero-based index in the call's parameter list.
        parameter: usize,
    },
    /// An [`ExprNode::Float`] leaf in the IR expression pool.
    ///
    /// Every use of the node sees the bound value, including uses inside
    /// arithmetic expressions, gate modifiers, and composite gate definitions.
    Expression(ExprId),
}

impl ParameterSlot {
    fn literal(self, program: &mut IrProgram) -> Option<&mut f64> {
        match self {
            Self::Gate {
                block,
                operation,
                parameter,
            } => {
                let op = program
                    .blocks
                    .get_mut(block.index())?
                    .ops
                    .get_mut(operation)?;
                let Op::GateCall { params, .. } = op else {
                    return None;
                };
                let Param::Float(value) = params.get_mut(parameter)? else {
                    return None;
                };
                Some(value)
            }
            Self::Expression(id) => match program.exprs.get_mut(id.index())? {
                ExprNode::Float(value, _) => Some(value),
                _ => None,
            },
        }
    }
}

impl Simulator {
    /// Compiles a fresh plan after replacing selected literals in a private IR copy.
    ///
    /// For repeated static standard-gate sweeps without modifiers, prefer
    /// [`Self::compile_parameterized`] to update kernels in place. Omitted
    /// literals retain their original values. Re-verification (with
    /// `inline.verify`), lowering, and fusion always run on the copied IR,
    /// including when `bindings` is empty.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] on duplicate slots, non-finite values, or
    /// slots that do not point to a floating-point literal, in addition to the
    /// compilation and verification errors of [`Self::compile`].
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::Span;
    /// use qasmkit_ir::{GateTarget, IrBuilder, Param, StandardGate};
    /// use qasmkit_sim::{OutputKind, ParameterSlot, Simulator};
    ///
    /// let mut b = IrBuilder::new();
    /// let s = Span::DUMMY;
    /// let reg = b.add_qreg("q", 1, s)?;
    /// let q = b.qubit(reg, 0, s)?;
    /// let c = b.add_bit("c", s)?;
    /// b.entry()
    ///     .gate(GateTarget::Standard(StandardGate::Ry), vec![Param::Float(0.0)], &[q], s)?
    ///     .measure_var(q, c, s)?;
    /// let ir = b.build_verified(&Default::default()).unwrap();
    ///
    /// let slot = ParameterSlot::Gate { block: ir.entry(), operation: 0, parameter: 0 };
    /// let sim = Simulator::default();
    /// let plan = sim.compile_bound(
    ///     &ir,
    ///     OutputKind::StabilizerSamples,
    ///     &[(slot, std::f64::consts::PI)],
    /// )?;
    /// let result = sim.run(&plan, &Default::default())?;
    /// assert_eq!(result.counts[0].0.words(), &[1]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn compile_bound(
        &self,
        ir: &VerifiedIr,
        output: OutputKind,
        bindings: &[(ParameterSlot, f64)],
    ) -> Result<ExecutionPlan, SimError> {
        let mut budget = Budget::new(&self.options, self.limits);
        let sorted = sorted_bindings(bindings, &mut budget)?;
        budget.check_ir(ir, false)?;
        // Keep the copy charged while lowering tracks its own peak IR tables.
        let copy_bytes = std::mem::take(&mut budget.ir_bytes);
        budget.charge(copy_bytes)?;
        let mut program = ir.program().try_clone()?;
        for (slot, value) in sorted {
            *slot
                .literal(&mut program)
                .ok_or(SimError::Invalid("invalid parameter slot"))? = value;
        }
        let bound = program
            .into_verified(&budget.options.inline.verify)
            .map_err(|(_, errors)| InlineError::Verification(errors))?;
        self.compile_with_budget(&bound, output, budget)
    }
}

type Binding = (ParameterSlot, f64);
fn sorted_bindings(bindings: &[Binding], budget: &mut Budget) -> Result<Vec<Binding>, SimError> {
    let n = bindings.len();
    budget.work(
        n.checked_mul(n.max(1).ilog2() as usize + 1)
            .ok_or(SimError::Overflow)?,
    )?;
    let mut sorted = budget.reserve(n)?;
    sorted.extend_from_slice(bindings);
    sorted.sort_unstable_by_key(|&(slot, _)| slot);
    if sorted.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(SimError::Invalid("duplicate parameter slot"));
    }

    if sorted.iter().any(|(_, x)| !x.is_finite()) {
        return Err(SimError::Invalid("non-finite parameter binding"));
    }
    Ok(sorted)
}

#[derive(Debug)]
pub(crate) struct Patch {
    pub operation: usize,
    pub index: usize,
    pub targets: [usize; 3],
    pub width: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Sweep {
    pub patches: Vec<Patch>,
    pub eval: Evaluator,
    pub owners: Vec<usize>,
}

/// Reusable static circuit plan whose parameterized kernels update in place.
///
/// Created by [`Simulator::compile_parameterized`]. Calling
/// [`ParameterizedPlan::bind`] recomputes only gates affected by changed or
/// reverted bindings while reusing unchanged kernels, source spans, and readout
/// tables.
///
/// # Example
///
/// ```
/// use qasmkit_common::Span;
/// use qasmkit_ir::{BinaryOp, ExprNode, GateTarget, IrBuilder, Param, StandardGate};
/// use qasmkit_sim::{OutputKind, ParameterSlot, Pauli, PauliTerm, Simulator};
/// use std::f64::consts::PI;
///
/// let mut b = IrBuilder::new();
/// let s = Span::DUMMY;
/// let reg = b.add_qreg("q", 1, s)?;
/// let q = b.qubit(reg, 0, s)?;
/// let leaf = b.expr(ExprNode::Float(0.0, s))?;
/// let two = b.expr(ExprNode::Float(2.0, s))?;
/// let scaled = b.expr(ExprNode::Binary { op: BinaryOp::Mul, lhs: leaf, rhs: two, span: s })?;
/// b.entry()
///     .gate(GateTarget::Standard(StandardGate::Ry), vec![Param::Float(0.0)], &[q], s)?
///     .gate(GateTarget::Standard(StandardGate::Ry), vec![Param::Expr(scaled)], &[q], s)?;
/// let ir = b.build_verified(&Default::default()).unwrap();
///
/// let sim = Simulator::default();
/// let mut sweep = sim.compile_parameterized(&ir, OutputKind::Statevector)?;
/// let gate_slot = ParameterSlot::Gate { block: ir.entry(), operation: 0, parameter: 0 };
/// let expr_slot = ParameterSlot::Expression(leaf);
/// let z = [PauliTerm::new(1.0, vec![(0, Pauli::Z)])];
///
/// // Bind both direct and expression literals.
/// let plan = sweep.bind(&[(gate_slot, PI / 2.0), (expr_slot, PI / 4.0)])?;
/// assert!((sim.expectation(plan, &z)? + 1.0).abs() < 1e-12);
///
/// // Omitting slots restores their original literal values.
/// let reset = sweep.bind(&[])?;
/// assert!((sim.expectation(reset, &z)? - 1.0).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug)]
pub struct ParameterizedPlan {
    ir: VerifiedIr,
    plan: ExecutionPlan,
    sweep: Sweep,
    previous: Vec<Binding>,
    limits: ResourceLimits,
    retained_bytes: usize,
}

impl Simulator {
    /// Prepares a reusable sweep over static standard gates with direct or arithmetic parameters.
    ///
    /// Supports [`OutputKind::Statevector`] and static [`OutputKind::Samples`].
    /// Parameterized gates act as fusion boundaries so they can be updated
    /// individually via [`ParameterizedPlan::bind`]. For modifiers, user gates,
    /// dynamic feedback, or [`OutputKind::StabilizerSamples`], use
    /// [`Self::compile_bound`].
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if the circuit requires lowering
    /// (user gates or modifiers) or dynamic/stabilizer execution, in addition
    /// to compilation and allocation errors from [`Self::compile`].
    pub fn compile_parameterized(
        &self,
        ir: &VerifiedIr,
        output: OutputKind,
    ) -> Result<ParameterizedPlan, SimError> {
        let mut budget = Budget::new(&self.options, self.limits);
        budget.check_ir(ir, false)?;
        let mut sweep = Sweep::default();
        let plan = self.compile_internal(ir, output, budget, Some(&mut sweep))?;
        let retained_bytes = self
            .estimate_resources(&plan)?
            .plan_bytes
            .try_into()
            .map_err(|_| SimError::Overflow)?;
        Ok(ParameterizedPlan {
            ir: ir.try_clone()?,
            plan,
            sweep,
            previous: Vec::new(),
            limits: self.limits,
            retained_bytes,
        })
    }
}

impl ParameterizedPlan {
    /// Returns the current plan, initially compiled with the original IR literals.
    pub fn plan(&self) -> &ExecutionPlan {
        &self.plan
    }

    /// Replaces selected literals in place and returns the updated plan.
    ///
    /// Omitted slots revert to their original IR literal values. Only kernels
    /// affected by changed bindings are rebuilt. Updates are atomic: on error,
    /// the last successful plan remains intact.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] for duplicate slots, non-finite values, or
    /// slots that do not refer to a floating-point literal;
    /// [`SimError::Expression`] or [`SimError::Unsupported`] if a rebound
    /// expression evaluates to an invalid or non-finite angle; or
    /// [`SimError::Limit`] / [`SimError::Overflow`] / [`SimError::Allocation`]
    /// if update budgets or storage are exceeded.
    pub fn bind(&mut self, bindings: &[(ParameterSlot, f64)]) -> Result<&ExecutionPlan, SimError> {
        let mut budget = Budget::new(self.plan.compile_options(), self.limits);
        budget.charge(self.retained_bytes)?;
        let sorted = sorted_bindings(bindings, &mut budget)?;
        let entry = self.ir.entry();
        let ops = &self.ir.blocks()[entry.index()].ops;
        let Sweep {
            patches,
            eval,
            owners,
        } = &mut self.sweep;
        for &(slot, _) in &sorted {
            match slot {
                ParameterSlot::Expression(id) => {
                    if !matches!(self.ir.exprs().get(id.index()), Some(ExprNode::Float(..))) {
                        return Err(SimError::Invalid("invalid parameter slot"));
                    }
                }
                ParameterSlot::Gate {
                    block,
                    operation,
                    parameter,
                } => {
                    if block != entry
                        || !matches!(ops.get(operation),Some(Op::GateCall{params,..}) if matches!(params.get(parameter),Some(Param::Float(_))))
                    {
                        return Err(SimError::Invalid("invalid parameter slot"));
                    }
                }
            }
        }
        // Omitted slots revert to defaults. Compare bits to preserve signed zero.
        let n = self
            .previous
            .len()
            .checked_add(sorted.len())
            .ok_or(SimError::Overflow)?;
        let mut dirty = budget.reserve(n)?;
        let lookup = |values: &[Binding], slot| {
            values
                .binary_search_by_key(&slot, |b| b.0)
                .ok()
                .map(|i| values[i].1)
        };
        let search = |len: usize| len.max(1).ilog2() as usize + 1;
        budget.work(
            n.checked_mul(search(n) * 2 + search(patches.len()))
                .ok_or(SimError::Overflow)?,
        )?;
        for (values, other) in [(&sorted, &self.previous), (&self.previous, &sorted)] {
            for &(slot, value) in values {
                if lookup(other, slot).is_some_and(|old| old.to_bits() == value.to_bits()) {
                    continue;
                }
                match slot {
                    ParameterSlot::Expression(id) => {
                        let index = owners[id.index()];
                        if index != usize::MAX {
                            dirty.push(index);
                        }
                    }
                    ParameterSlot::Gate { operation, .. } => {
                        let index = patches
                            .binary_search_by_key(&operation, |p| p.operation)
                            .map_err(|_| SimError::Invalid("invalid parameter slot"))?;
                        dirty.push(index);
                    }
                }
            }
        }
        dirty.sort_unstable();
        dirty.dedup();
        let mut updates = budget.reserve(dirty.len())?;
        let result = (|| -> Result<(), SimError> {
            for &(slot, value) in &sorted {
                if let ParameterSlot::Expression(id) = slot
                    && owners[id.index()] != usize::MAX
                {
                    eval.set_literal(&self.ir, id, value, &mut budget)?;
                }
            }
            for index in dirty {
                let patch = &patches[index];
                let Op::GateCall {
                    target: qasmkit_ir::GateTarget::Standard(gate),
                    params,
                    span,
                    ..
                } = &ops[patch.operation]
                else {
                    return Err(SimError::Invalid("invalid parameterized gate"));
                };
                budget.work(1 + params.len() * search(sorted.len()))?;
                let mut angles = [0.; 4];
                for (parameter, param) in params.iter().enumerate() {
                    angles[parameter] = match *param {
                        Param::Expr(id) => eval.angle(&self.ir, id, &mut budget)?,
                        Param::Float(default) => {
                            let slot = ParameterSlot::Gate {
                                block: entry,
                                operation: patch.operation,
                                parameter,
                            };
                            lookup(&sorted, slot).unwrap_or(default)
                        }
                    };
                }
                updates.push((
                    patch.index,
                    Kernel::new(
                        *gate,
                        &angles[..params.len()],
                        &patch.targets[..gate.num_qubits()],
                        patch.width,
                    )
                    .map_err(|reason| SimError::unsupported(reason, *span))?,
                ));
            }
            Ok(())
        })();
        // Folded wide integers own heap storage charged only to this bind.
        eval.clear();
        result?;
        for (index, kernel) in updates {
            self.plan.gates[index] = kernel;
        }
        self.retained_bytes -= self.previous.capacity() * size_of::<Binding>();
        self.plan.binding_bytes -= (self.previous.capacity() * size_of::<Binding>()) as u64;
        self.previous = sorted;
        self.retained_bytes += self.previous.capacity() * size_of::<Binding>();
        self.plan.binding_bytes += (self.previous.capacity() * size_of::<Binding>()) as u64;
        Ok(&self.plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_common::Span;
    use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};

    #[test]
    fn sparse_bindings_fit_small_scratch_budget_and_failed_batch_is_atomic() {
        let mut builder = IrBuilder::new();
        let span = Span::DUMMY;
        let reg = builder.add_qreg("q", 1, span).unwrap();
        let q = builder.qubit(reg, 0, span).unwrap();
        let mut batch = Vec::new();
        for _ in 0..256 {
            let id = builder.expr(ExprNode::Float(0., span)).unwrap();
            builder
                .entry()
                .gate(
                    GateTarget::Standard(StandardGate::Ry),
                    vec![Param::Expr(id)],
                    &[q],
                    span,
                )
                .unwrap();
            batch.push((ParameterSlot::Expression(id), std::f64::consts::PI));
        }
        let ir = builder.build_verified(&Default::default()).unwrap();
        let sim = Simulator::default();
        let mut sweep = sim
            .compile_parameterized(&ir, OutputKind::Statevector)
            .unwrap();
        sweep.limits.max_bytes = sweep.retained_bytes as u64 + 2048;
        sweep.bind(&batch[..1]).unwrap();
        assert!(matches!(
            sweep.bind(&batch),
            Err(SimError::Limit {
                resource: "compile bytes",
                ..
            })
        ));
        assert!(sim.evolve(sweep.plan()).unwrap().probability(1).unwrap() > 0.999);
        let reset = sweep.bind(&[]).unwrap();
        assert_eq!(sim.evolve(reset).unwrap().probability(0).unwrap(), 1.);
    }
}
