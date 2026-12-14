use crate::{
    Amplitude, Budget, CompileOptions, ResourceEstimate, ResourceLimits, SimError, State,
    Statevector, Statevector32,
    budget::{check, dimension},
    components::Component,
    kernel::Kernel,
    layout::Layout,
    lower::lower,
};
use qasmkit_common::Span;
use qasmkit_ir::{ExprId, ExprNode, GateTarget, Op, Param, QubitOperand, VerifiedIr};

/// Requested output representation for a compiled [`ExecutionPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutputKind {
    /// Full state-vector amplitudes of a pure-unitary circuit, retaining global phase.
    ///
    /// Executed with [`Simulator::evolve`], [`Simulator::evolve_single`],
    /// [`Simulator::expectation`], or [`Simulator::expectation_batch`].
    Statevector,
    /// Classical storage produced by explicit measurements, resets, and
    /// register-equality branches.
    ///
    /// Executed with [`Simulator::run`]. Static circuits evolve once per run;
    /// dynamic circuits execute one trajectory per shot.
    Samples,
    /// Explicit classical writes sampled with an exact Clifford stabilizer tableau.
    ///
    /// Executed with [`Simulator::run`]. After lowering, only the following
    /// standard gates are accepted (with exact angle products
    /// `k as f64 * FRAC_PI_2` for integer `k` in `-4096..=4096`, no tolerance):
    ///
    /// - Parameterless: `Id`, `H`, `X`, `Y`, `Z`, `S`, `Sdg`, `Sx`, `Sxdg`,
    ///   `Cx`, `Cy`, `Cz`, `Swap`.
    /// - Global phase: `GPhase` with any finite angle.
    /// - Quarter-turn rotations: `P`, `Rx`, `Ry`, `Rz`, `Rxx`, `Ryy`, `Rzz`
    ///   with any integer `k`.
    /// - Controlled half-turns: `Cp`, `Crx`, `Cry`, `Crz` with even `k`.
    /// - Euler `U(theta, phi, lambda)`: `theta` an integer quarter-turn; if
    ///   `k` is odd, `phi` and `lambda` must individually be quarter-turns; if
    ///   `k` is even, `phi + lambda` (`k % 4 == 0`) or `phi - lambda`
    ///   (`k % 4 == 2`) must be exact in `f64` and a valid quarter-turn.
    StabilizerSamples,
}

/// Immutable, owned execution plan compiled from a [`VerifiedIr`].
///
/// No borrow of the input IR survives compilation. The plan retains the
/// compiling [`Simulator`]'s resolved [`CompileOptions`] (including
/// [`crate::Precision`]) and [`ResourceLimits`]; at execution time, limits are
/// intersected field-by-field with the executing [`Simulator`].
#[derive(Debug)]
pub struct ExecutionPlan {
    pub(crate) stabilizer: Option<crate::stabilizer::Gates>,
    pub(crate) sampling: Option<crate::sampling::Readout>,
    width: usize,
    execution_width: usize,
    pub(crate) components: Vec<Component>,
    pub(crate) gates: Vec<Kernel>,
    pub(crate) dynamic: Option<crate::program::Program>,
    spans: Vec<Span>,
    limits: ResourceLimits,
    ir_bytes: usize,
    pub(crate) binding_bytes: u64,
    options: CompileOptions,
}
impl ExecutionPlan {
    /// Resolved compilation settings, including limits applied to the inliner.
    pub fn compile_options(&self) -> &CompileOptions {
        &self.options
    }

    /// Logical width of this circuit.
    pub fn num_qubits(&self) -> usize {
        self.width
    }
    /// Largest local state width after optional sampling optimizations.
    pub fn execution_width(&self) -> usize {
        self.execution_width
    }
    /// Number of kernels emitted after optional fusion.
    pub fn kernel_count(&self) -> usize {
        self.stabilizer
            .as_ref()
            .map_or(self.gates.len(), |_| self.gate_count())
    }
    /// Number of gates after decomposition and before fusion.
    pub fn gate_count(&self) -> usize {
        self.spans.len()
    }
    /// Source locations for one emitted kernel, including every fused gate.
    pub fn kernel_spans(&self, index: usize) -> Option<&[Span]> {
        if self.stabilizer.is_some() {
            return self.spans.get(index).map(std::slice::from_ref);
        }
        let gate = self.gates.get(index)?;
        let start: usize = self.gates[..index].iter().map(Kernel::original_count).sum();
        self.spans.get(start..start + gate.original_count())
    }
    /// Gate locations in plan order, as supplied by the lowered IR.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }
    /// Largest visible IR table estimate before or after inlining, or zero
    /// on the direct path. Includes nested operands but excludes private IR scratch.
    pub fn estimated_ir_bytes(&self) -> usize {
        self.ir_bytes
    }
}

/// Compiler and CPU executor for verified QasmKit IR circuits.
///
/// Every call owns its temporary storage and enforces [`CompileOptions`] and
/// [`ResourceLimits`] before allocating state buffers. Use
/// [`Simulator::default`] for double precision, single-threaded execution, and
/// all opt-in optimizations disabled.
#[derive(Debug, Default)]
pub struct Simulator {
    pub(crate) options: CompileOptions,
    pub(crate) limits: ResourceLimits,
}
impl Simulator {
    /// Creates a simulator with custom compilation options and resource limits.
    pub fn new(options: CompileOptions, limits: ResourceLimits) -> Self {
        Self { options, limits }
    }

    /// Validates, lowers, and compiles a verified IR circuit without allocating a state vector.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Unsupported`] for operations or capabilities not
    /// supported by `output` (such as measurements in [`OutputKind::Statevector`]
    /// or non-Clifford gates in [`OutputKind::StabilizerSamples`]),
    /// [`SimError::Inline`] if composite/modifier lowering fails,
    /// [`SimError::Expression`] if constant angle folding fails,
    /// [`SimError::Limit`] if compile work, instructions, or byte budgets are
    /// exceeded, or [`SimError::Overflow`] / [`SimError::Allocation`] if sizes
    /// exceed platform bounds.
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::Span;
    /// use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
    /// use qasmkit_sim::{OutputKind, Simulator};
    ///
    /// let mut b = IrBuilder::new();
    /// let s = Span::DUMMY;
    /// let reg = b.add_qreg("q", 1, s)?;
    /// let q = b.qubit(reg, 0, s)?;
    /// b.entry().gate(GateTarget::Standard(StandardGate::X), vec![], &[q], s)?;
    /// let ir = b.build_verified(&Default::default()).unwrap();
    ///
    /// let sim = Simulator::default();
    /// let plan = sim.compile(&ir, OutputKind::Statevector)?;
    /// sim.estimate_resources(&plan)?.check()?;
    /// assert_eq!(sim.evolve(&plan)?.probability(1)?, 1.0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn compile(&self, ir: &VerifiedIr, output: OutputKind) -> Result<ExecutionPlan, SimError> {
        self.compile_with_budget(ir, output, Budget::new(&self.options, self.limits))
    }

    pub(crate) fn compile_with_budget(
        &self,
        ir: &VerifiedIr,
        output: OutputKind,
        budget: Budget,
    ) -> Result<ExecutionPlan, SimError> {
        self.compile_internal(ir, output, budget, None)
    }

    pub(crate) fn compile_internal(
        &self,
        ir: &VerifiedIr,
        output: OutputKind,
        mut budget: Budget,
        mut patches: Option<&mut crate::binding::Sweep>,
    ) -> Result<ExecutionPlan, SimError> {
        let samples = output != OutputKind::Statevector;
        let tableau = output == OutputKind::StabilizerSamples;
        let width = ir.num_qubits() as usize;
        if !samples {
            dimension(width, self.options.precision)?;
        }
        let lowered = lower(ir, &mut budget, samples)?;
        let ir = lowered.as_ref().unwrap_or(ir);
        let pruned = if samples && !tableau && patches.is_none() {
            prune_prefix_resets(ir, &mut budget)?
        } else {
            None
        };
        let ir = pruned.as_ref().unwrap_or(ir);
        let dynamic = tableau
            || samples
                && matches!(
                    ir.capabilities().profile(),
                    qasmkit_ir::IrProfile::DynamicFeedback | qasmkit_ir::IrProfile::FullHybrid
                );
        if patches.is_some() && (dynamic || lowered.is_some()) {
            return Err(SimError::Invalid(
                "reusable binding requires static standard gates without modifiers",
            ));
        }
        let (mut count, mut measurements, mut instructions) = (0usize, 0usize, 0usize);
        let mut parameterized = 0;
        for block in ir.blocks() {
            budget.work(block.ops.len())?;
            for op in &block.ops {
                match op {
                    Op::Barrier { .. } => continue,
                    Op::GateCall { params, .. } => {
                        count += 1;
                        parameterized += usize::from(!params.is_empty());
                    }
                    Op::Measure { .. } if !dynamic => measurements += 1,
                    Op::If {
                        else_block: Some(_),
                        ..
                    } => instructions = instructions.checked_add(1).ok_or(SimError::Overflow)?,
                    _ => (),
                }
                instructions = instructions.checked_add(1).ok_or(SimError::Overflow)?;
            }
        }
        check(
            "plan instructions",
            instructions as u64,
            self.options.max_instructions as u64,
        )?;
        budget.keep_measurements = tableau;
        let mapping = Layout::compile(
            ir,
            samples && self.options.compress_qubits,
            samples && !dynamic && self.options.split_components,
            &mut budget,
        )?;
        let execution_width = (0..mapping.len())
            .map(|i| mapping.width(i))
            .max()
            .unwrap_or(0);
        if !tableau {
            dimension(execution_width, self.options.precision)?;
        }
        let mut sampling = if samples {
            Some(crate::sampling::Readout::compile(
                ir,
                measurements,
                &mut budget,
            )?)
        } else {
            None
        };
        let mut components = Vec::new();
        if let Some(r) = &mut sampling {
            if self.options.compress_qubits || self.options.split_components {
                // Last-write resolution must precede omitting known-zero writes.
                let mut kept = 0;
                for i in 0..r.qubits.len() {
                    if mapping.active(r.qubits[i]) {
                        r.qubits[kept] = r.qubits[i];
                        r.destinations[kept] = r.destinations[i];
                        kept += 1;
                    }
                }
                r.qubits.truncate(kept);
                r.destinations.truncate(kept);
            }
            if mapping.len() > 1 && !r.qubits.is_empty() {
                components = build_components(ir, &mapping, r, &mut budget)?;
            } else {
                for q in &mut r.qubits {
                    *q = mapping.map(*q).1;
                }
            }
        }
        let mut gates = budget.reserve::<Kernel>(if tableau { 0 } else { count })?;
        let mut stabilizer = if tableau {
            Some(crate::stabilizer::Gates::new(count, &mut budget)?)
        } else {
            None
        };
        let mut binding_bytes = 0;
        if let Some(table) = &mut patches {
            table.patches = budget.reserve(parameterized)?;
            binding_bytes = (budget.ir_bytes
                + table.patches.capacity() * size_of::<crate::binding::Patch>())
                as u64;
        }
        let mut spans = budget.reserve(count)?;
        let mut eval = Evaluator::default();
        if let Some(table) = &mut patches {
            let len = ir.exprs().len();
            budget.work(len)?;
            table.owners = budget.reserve(len)?;
            table.owners.resize(len, usize::MAX);
            eval.touched = budget.reserve(len)?;
            binding_bytes += (table.owners.capacity() * size_of::<usize>()) as u64;
        }
        let mut previous = None;
        let mut start = 0;
        let mut emit = |op: &Op, budget: &mut Budget, adjacent: bool, operation: usize| {
            let resolved = eval.gate(ir, op, &mapping, budget)?;
            let span = op.span();
            let component = resolved.component;
            let angles = &resolved.angles[..resolved.gate.num_params()];
            let targets = &resolved.qubits[..resolved.gate.num_qubits()];
            spans.push(span);
            if let Some(seq) = &mut stabilizer {
                let (index, len) = seq.push(resolved.gate, angles, targets, span, budget)?;
                return Ok(Some((index, 0, len as u128 * 2 * execution_width as u128)));
            }
            let kernel = Kernel::new(resolved.gate, angles, targets, mapping.width(component))
                .map_err(|reason| SimError::unsupported(reason, span))?;
            // A replaceable kernel must never be absorbed into its neighbours.
            let replaceable = patches.is_some() && !angles.is_empty();
            if replaceable && let Some(table) = &mut patches {
                // Verified expression trees have exactly one owner. Every
                // literal visited by this call belongs to this patch alone.
                for id in &eval.touched {
                    table.owners[id.index()] = table.patches.len();
                }
                eval.clear();
                table.patches.push(crate::binding::Patch {
                    operation,
                    index: gates.len(),
                    targets: resolved.qubits,
                    width: mapping.width(component),
                });
            }
            if self.options.fusion && !replaceable && adjacent && previous == Some(component) {
                budget.work(1)?;
                if let Some(last) = gates.last_mut()
                    && (last.try_fuse(&kernel) || last.extend_dense(&kernel, budget)?)
                {
                    return Ok(None);
                }
            } else {
                start = gates.len();
            }
            previous = (!replaceable).then_some(component);
            gates.push(kernel);
            let replaced = if self.options.fusion && gates.len() - start >= 8 {
                Kernel::fuse_suffix(&mut gates, start, budget)?
            } else {
                0
            };
            let index = gates.len() - 1;
            if !components.is_empty() {
                let indices = &mut components[component].gates;
                indices.truncate(indices.len() - replaced);
                indices.push(index);
            }
            Ok(Some((
                index,
                replaced,
                (gates[index].passes() as u128) << execution_width,
            )))
        };
        let dynamic = if let Some(readout) = sampling.as_ref().filter(|_| dynamic) {
            Some(crate::program::Program::compile(
                ir,
                &readout.layout,
                &mapping,
                tableau,
                instructions,
                &mut budget,
                |op, budget, adjacent| emit(op, budget, adjacent, 0),
            )?)
        } else {
            let ops = &ir.blocks()[ir.entry().index()].ops;
            budget.work(ops.len())?;
            let mut adjacent = false;
            for (operation, op) in ops.iter().enumerate() {
                let is_gate = matches!(op, Op::GateCall { .. });
                if is_gate {
                    emit(op, &mut budget, adjacent, operation)?;
                }
                adjacent = is_gate;
            }
            None
        };
        if let Some(table) = patches {
            binding_bytes += eval.scratch_bytes() as u64;
            eval.clear();
            table.eval = eval;
        }
        Ok(ExecutionPlan {
            stabilizer,
            sampling,
            dynamic,
            components,
            execution_width,
            width,
            gates,
            spans,
            limits: self.limits,
            ir_bytes: budget.ir_bytes,
            binding_bytes,
            options: budget.options,
        })
    }

    /// Estimates execution costs for `plan` without allocating amplitudes.
    ///
    /// Call [`ResourceEstimate::check`] to test the result against effective
    /// limits. Sampling plans use [`crate::RunOptions::default`]; for custom
    /// shot counts or `memory` output use [`Self::estimate_run_resources`].
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Overflow`] if state or work calculations exceed
    /// integer or platform layout bounds, or [`SimError::Invalid`] if the plan
    /// is internally inconsistent.
    pub fn estimate_resources(&self, plan: &ExecutionPlan) -> Result<ResourceEstimate, SimError> {
        if plan.sampling.is_some() {
            return self.estimate_run_resources(plan, &Default::default());
        }
        let mut estimate = self.base_estimate(plan)?;
        crate::parallel::configure(&mut estimate, &plan.gates);
        Ok(estimate)
    }

    pub(crate) fn base_estimate(&self, plan: &ExecutionPlan) -> Result<ResourceEstimate, SimError> {
        let constant =
            plan.dynamic.is_none() && plan.sampling.as_ref().is_some_and(|r| r.qubits.is_empty());
        let (len, state_bytes) = if plan.stabilizer.is_some() {
            (0, crate::tableau::Tableau::bytes(plan.execution_width)?)
        } else if constant || !plan.components.is_empty() {
            (0, 0)
        } else {
            dimension(plan.execution_width, plan.options.precision)?
        };
        let plan_bytes = plan.binding_bytes
            + plan.stabilizer.as_ref().map_or(0, |s| s.bytes())
            + plan.gates.iter().map(Kernel::matrix_bytes).sum::<u64>()
            + (plan.gates.capacity() * size_of::<Kernel>()) as u64
            + (plan.spans.capacity() * size_of::<Span>()) as u64;
        let peak_bytes = plan_bytes
            .checked_add(state_bytes)
            .ok_or(SimError::Overflow)?;
        let gates = if constant { 0 } else { plan.gates.len() as u64 };
        let execution_work = if plan.dynamic.is_some() || !plan.components.is_empty() {
            0
        } else {
            (len as u64)
                .checked_mul(if constant {
                    2
                } else {
                    plan.gates.iter().map(Kernel::passes).sum::<u64>() + 2
                })
                .and_then(|w| w.checked_add(gates))
                .ok_or(SimError::Overflow)?
        };
        Ok(ResourceEstimate {
            threads: 1,
            precision: plan.options.precision,
            output_bytes: state_bytes,
            plan_bytes,
            state_bytes,
            peak_bytes,
            execution_work,
            limits: self.limits.intersect(plan.limits),
            ..Default::default()
        })
    }

    /// Evolves a double-precision [`OutputKind::Statevector`] plan from `|0...0>`.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Invalid`] if `plan` was not compiled for
    /// [`OutputKind::Statevector`] or [`crate::Precision::Double`],
    /// [`SimError::Limit`] if effective limits are exceeded,
    /// [`SimError::Norm`] if the evolved state norm drifts beyond tolerance, or
    /// [`SimError::Overflow`] / [`SimError::Allocation`] on storage failure.
    pub fn evolve(&self, plan: &ExecutionPlan) -> Result<Statevector, SimError> {
        self.evolve_typed(plan)
    }

    /// Evolves a single-precision [`OutputKind::Statevector`] plan without widening amplitudes.
    ///
    /// # Errors
    ///
    /// Same as [`Self::evolve`], except `plan` must have been compiled with
    /// [`crate::Precision::Single`].
    pub fn evolve_single(&self, plan: &ExecutionPlan) -> Result<Statevector32, SimError> {
        self.evolve_typed(plan)
    }

    /// Compiles `ir` for [`OutputKind::Statevector`] and evolves it in double precision.
    ///
    /// For repeated runs or parameter sweeps, compile once with [`Self::compile`]
    /// and call [`Self::evolve`].
    ///
    /// # Errors
    ///
    /// Returns any compilation error from [`Self::compile`] or execution error
    /// from [`Self::evolve`] (including [`SimError::Invalid`] if this simulator is
    /// configured with [`crate::Precision::Single`]).
    pub fn statevector(&self, ir: &VerifiedIr) -> Result<Statevector, SimError> {
        let plan = self.compile(ir, OutputKind::Statevector)?;
        self.evolve(&plan)
    }

    /// Compiles `ir` for [`OutputKind::Statevector`] and evolves it in single precision.
    ///
    /// # Errors
    ///
    /// Returns any compilation error from [`Self::compile`] or execution error
    /// from [`Self::evolve_single`] (including [`SimError::Invalid`] if this simulator
    /// is configured with [`crate::Precision::Double`]).
    pub fn statevector_single(&self, ir: &VerifiedIr) -> Result<Statevector32, SimError> {
        let plan = self.compile(ir, OutputKind::Statevector)?;
        self.evolve_single(&plan)
    }

    fn evolve_typed<A: Amplitude>(&self, plan: &ExecutionPlan) -> Result<State<A>, SimError> {
        if plan.options.precision != A::PRECISION {
            return Err(SimError::Invalid(
                "plan precision does not match requested state type",
            ));
        }
        if plan.sampling.is_some() {
            return Err(SimError::Invalid("expected a statevector plan"));
        }
        let estimate = self.estimate_resources(plan)?;
        estimate.check()?;
        self.execute(plan, estimate).map(|(state, _)| state)
    }
    pub(crate) fn execute<A: Amplitude>(
        &self,
        plan: &ExecutionPlan,
        estimate: ResourceEstimate,
    ) -> Result<(State<A>, usize), SimError> {
        let mut state = State::<A>::allocate_zero(plan.execution_width, estimate.limits)?;
        let threads = crate::parallel::execute(&mut state.data, &plan.gates, estimate.threads)?;
        state.executed = plan.gate_count();
        state.check_norm(plan.gate_count())?;
        Ok((state, threads))
    }
}

// Reserve each component once, before emission. Gates on disjoint factors
// commute, and Readout has already resolved competing classical writes.
fn build_components(
    ir: &VerifiedIr,
    mapping: &Layout,
    readout: &crate::sampling::Readout,
    budget: &mut Budget,
) -> Result<Vec<Component>, SimError> {
    let mut sizes = budget.reserve(mapping.len())?;
    sizes.resize(mapping.len(), (0usize, 0usize));
    let ops = &ir.blocks()[ir.entry().index()].ops;
    budget.work(ops.len())?;
    for op in ops {
        if let Op::GateCall { targets, .. } = op {
            let component = match targets.first() {
                Some(QubitOperand::Static(q)) => mapping.map(q.index()).0,
                _ => 0, // Uncontrolled global phases have no targets.
            };
            sizes[component].0 += 1;
        }
    }
    budget.work(readout.qubits.len())?;
    for &q in &readout.qubits {
        sizes[mapping.map(q).0].1 += 1;
    }
    let mut parts = budget.reserve(mapping.len())?;
    for (i, (g, w)) in sizes.into_iter().enumerate() {
        parts.push(Component {
            width: mapping.width(i),
            stream: mapping.stream(i)?,
            gates: budget.reserve(g)?,
            writes: budget.reserve(w)?,
        });
    }
    budget.work(readout.qubits.len())?;
    for (&q, &dest) in readout.qubits.iter().zip(&readout.destinations) {
        let (i, local) = mapping.map(q);
        parts[i].writes.push((local, dest));
    }
    Ok(parts)
}

// Fold only reachable expressions. VerifiedIr guarantees an acyclic graph,
// but child IDs need not precede parents. Each frame visits one edge at a time.
struct Resolved {
    gate: qasmkit_ir::StandardGate,
    angles: [f64; 4],
    qubits: [usize; 3],
    component: usize,
}
#[derive(Debug, Default)]
pub(crate) struct Evaluator {
    values: Vec<Option<ExprNode>>,
    touched: Vec<ExprId>,
    stack: Vec<(ExprId, usize)>,
}
impl Evaluator {
    fn scratch_bytes(&self) -> usize {
        self.touched.capacity() * size_of::<ExprId>()
            + self.values.capacity() * size_of::<Option<ExprNode>>()
            + self.stack.capacity() * size_of::<(ExprId, usize)>()
    }

    pub(crate) fn clear(&mut self) {
        self.stack.clear();
        for id in self.touched.drain(..) {
            self.values[id.index()] = None;
        }
    }

    fn gate(
        &mut self,
        ir: &VerifiedIr,
        op: &Op,
        mapping: &Layout,
        budget: &mut Budget,
    ) -> Result<Resolved, SimError> {
        let Op::GateCall {
            target: GateTarget::Standard(gate),
            modifiers,
            params,
            targets,
            span,
        } = op
        else {
            return Err(SimError::unsupported("expected a standard gate", op.span()));
        };
        let mut angles = [0.; 4];
        let mut qubits = [0; 3];
        if !modifiers.is_empty()
            || params.len() != gate.num_params()
            || targets.len() != gate.num_qubits()
            || params.len() > angles.len()
            || targets.len() > qubits.len()
        {
            return Err(SimError::unsupported("unsupported gate signature", *span));
        }
        budget.work(params.len() + targets.len() + 1)?;
        for (slot, param) in angles.iter_mut().zip(params) {
            *slot = match *param {
                Param::Float(value) => value,
                Param::Expr(id) => self.angle(ir, id, budget)?,
            };
        }
        let mut component = 0;
        for (slot, target) in qubits.iter_mut().zip(targets) {
            let QubitOperand::Static(id) = target else {
                return Err(SimError::unsupported("dynamic target", *span));
            };
            (component, *slot) = mapping.map(id.index());
        }
        Ok(Resolved {
            gate: *gate,
            angles,
            qubits,
            component,
        })
    }

    fn prepare(&mut self, ir: &VerifiedIr, budget: &mut Budget) -> Result<(), SimError> {
        if self.values.is_empty() {
            let len = ir.exprs().len();
            budget.work(len)?;
            self.values = budget.reserve(len)?;
            self.values.resize_with(len, || None);
            self.stack = budget.reserve(len)?;
        }
        Ok(())
    }

    pub(crate) fn set_literal(
        &mut self,
        ir: &VerifiedIr,
        id: ExprId,
        value: f64,
        budget: &mut Budget,
    ) -> Result<(), SimError> {
        let Some(ExprNode::Float(_, span)) = ir.exprs().get(id.index()) else {
            return Err(SimError::Invalid("invalid parameter slot"));
        };
        self.prepare(ir, budget)?;
        self.touched.push(id);
        self.values[id.index()] = Some(ExprNode::Float(value, *span));
        Ok(())
    }

    pub(crate) fn angle(
        &mut self,
        ir: &VerifiedIr,
        id: ExprId,
        budget: &mut Budget,
    ) -> Result<f64, SimError> {
        self.prepare(ir, budget)?;
        self.stack.push((id, 0));
        while let Some((current, next)) = self.stack.last_mut() {
            let index = current.index();
            if self.values[index].is_some() {
                self.stack.pop();
                continue;
            }
            let node = &ir.exprs()[index];
            budget.work(1)?;
            if let Some(child) = node.child(*next) {
                *next += 1;
                self.stack.push((child, 0));
                continue;
            }
            let mut args = [None; 2];
            let args = args
                .get_mut(..node.child_count())
                .ok_or_else(|| SimError::unsupported("arithmetic arity", node.span()))?;
            for (arg, child) in args.iter_mut().zip(node.children()) {
                *arg = self.values[child.index()].as_ref();
            }
            // Wide literals and abs(unsigned) can own an arbitrarily large
            // decimal representation. Bound copies before folding.
            let digits = std::iter::once(node)
                .chain(args.iter().filter_map(|v| *v))
                .filter_map(|n| {
                    if let ExprNode::UnsignedInt(u, ..) = n {
                        Some(u.as_str().len())
                    } else {
                        None
                    }
                })
                .max();
            if let Some(n) = digits {
                budget.work(n)?;
                // Match IR verification's decimal-to-binary conversion charge,
                // including unsigned operands propagated through abs().
                if matches!(
                    node,
                    ExprNode::MathCall {
                        func: qasmkit_ir::MathFunc::Popcount,
                        ..
                    }
                ) {
                    let chunks = n.div_ceil(9);
                    budget.work(chunks.checked_mul(chunks).ok_or(SimError::Overflow)?)?;
                }
                budget.charge(n.max(39))?;
            }
            let value = node
                .fold_numeric(args)
                .map_err(SimError::Expression)?
                .ok_or_else(|| SimError::unsupported("nonconstant angle", node.span()))?;
            if self.touched.capacity() != 0 {
                self.touched.push(*current);
            }
            self.values[index] = Some(value);
            self.stack.pop();
        }
        let invalid = || SimError::unsupported("invalid angle", ir.exprs()[id.index()].span());
        let value = match &self.values[id.index()] {
            Some(ExprNode::Float(x, _)) => *x,
            Some(ExprNode::Int(x, _)) => *x as f64,
            Some(ExprNode::UnsignedInt(x, _)) => {
                budget.work(x.as_str().len())?;
                x.as_str().parse().map_err(|_| invalid())?
            }
            _ => return Err(invalid()),
        };
        if value.is_finite() {
            Ok(value)
        } else {
            Err(invalid())
        }
    }
}

fn prune_prefix_resets(
    ir: &VerifiedIr,
    budget: &mut Budget,
) -> Result<Option<VerifiedIr>, SimError> {
    if !ir
        .capabilities()
        .contains(qasmkit_ir::IrCapabilities::RESET)
    {
        return Ok(None);
    }
    let width = ir.num_qubits() as usize;
    let entry_idx = ir.entry().index();
    let ops = &ir.blocks()[entry_idx].ops;
    budget.work(width.saturating_add(ops.len()))?;
    let mut touched = budget.reserve(width)?;
    touched.resize(width, false);
    let mut drop_indices = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
        match op {
            Op::Reset {
                qubit: qasmkit_ir::QubitOperand::Static(q),
                ..
            } => {
                let qi = q.index();
                if qi < width && !touched[qi] {
                    drop_indices
                        .try_reserve(1)
                        .map_err(|_| SimError::Overflow)?;
                    drop_indices.push(idx);
                }
            }
            Op::GateCall {
                modifiers, targets, ..
            } => {
                for m in modifiers {
                    if let qasmkit_ir::Modifier::Controls(cs) = m {
                        for c in cs {
                            if let qasmkit_ir::QubitOperand::Static(q) = c.qubit {
                                touched[q.index()] = true;
                            }
                        }
                    }
                }
                for q in targets {
                    if let qasmkit_ir::QubitOperand::Static(q) = q {
                        touched[q.index()] = true;
                    }
                }
            }
            Op::Barrier { .. } => {}
            _ => break,
        }
    }
    if drop_indices.is_empty() {
        return Ok(None);
    }
    budget.work(ops.len())?;
    let mut program = ir.program().clone();
    let mut drop_pos = 0usize;
    let mut idx = 0usize;
    program.blocks[entry_idx].ops.retain(|_| {
        let keep = if drop_pos < drop_indices.len() && drop_indices[drop_pos] == idx {
            drop_pos += 1;
            false
        } else {
            true
        };
        idx += 1;
        keep
    });
    let verify = qasmkit_ir::VerifyOptions::default();
    let verified = program
        .into_verified(&verify)
        .map_err(|_| SimError::Invalid("prefix reset pruning produced invalid IR"))?;
    Ok(Some(verified))
}
