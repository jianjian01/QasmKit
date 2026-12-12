//! Static circuit metrics and logical quantum layer depth estimation.
//!
//! Metrics count reachable syntactic operations once per basic block without
//! extrapolating across branches or un-inlined gate bodies.

use std::collections::HashMap;
use std::fmt;

use qasmkit_common::{Diagnostic, Span};

use crate::{
    BarrierTargets, ClassicalType, GateId, GateTarget, IrCapabilities, IrProfile, Op, QubitOperand,
    StandardGate, VerifiedIr,
};

/// Upper bound on `num_qubits` for eager dense layer array allocation (`4096 * 8 B = 32 KiB`).
const EAGER_DENSE_QUBITS: usize = 4_096;

/// Upper bound on `num_qubits` for promoted dense layer array allocation (`1_048_576 * 8 B = 8 MiB`).
const MAX_DENSE_QUBITS: usize = 1_048_576;

/// Static logical quantum depth estimate for a verified circuit.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DepthEstimate {
    /// Exact logical quantum layers along a straight-line static circuit,
    /// independent of classical latency or hardware gate durations.
    Exact(u64),
    /// Branches, dynamic angles, classical computation, or other non-static
    /// constructs prevent an exact straight-line layer count.
    Dynamic,
}

/// Resource budget for [`analyze_stats`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct StatsOptions {
    /// Maximum cumulative work units across declarations, blocks, instructions,
    /// modifiers, qubit operands, partial barrier prefix scans, and dense layer storage
    /// (default `10_000_000`). Each initialized dense slot and each sparse
    /// entry copied during promotion costs one unit.
    pub max_work: usize,
}

impl Default for StatsOptions {
    fn default() -> Self {
        Self {
            max_work: 10_000_000,
        }
    }
}

/// Failure returned by [`analyze_stats`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatsError {
    /// Cumulative work budget was exhausted.
    ResourceLimit {
        /// Configured `max_work` limit.
        limit: usize,
        /// Source span of the operation that exhausted the budget.
        span: Span,
    },
    /// Fallible workspace allocation failed.
    AllocationFailed {
        /// Source span of the operation triggering the allocation.
        span: Span,
    },
}

impl StatsError {
    /// Converts this error into a renderable [`Diagnostic`].
    pub fn to_diagnostic(&self) -> Diagnostic {
        match self {
            Self::ResourceLimit { limit, span } => {
                let msg = format!("circuit stats work budget exceeded (limit {limit})");
                Diagnostic::error(msg.clone())
                    .with_code("IRS001")
                    .with_primary_label(*span, msg)
            }
            Self::AllocationFailed { span } => {
                let msg = "cannot allocate circuit stats workspace";
                Diagnostic::error(msg)
                    .with_code("IRS002")
                    .with_primary_label(*span, msg)
            }
        }
    }
}

impl fmt::Display for StatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResourceLimit { limit, .. } => {
                write!(
                    f,
                    "IRS001: circuit stats work budget exceeded (limit {limit})"
                )
            }
            Self::AllocationFailed { .. } => {
                write!(f, "IRS002: cannot allocate circuit stats workspace")
            }
        }
    }
}

impl std::error::Error for StatsError {}

/// Static syntactic and structural summary produced by [`analyze_stats`].
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CircuitStats {
    /// Total logical qubits declared in the program.
    pub num_qubits: u32,
    /// Number of declared quantum registers.
    pub num_qregs: usize,
    /// Total declared classical bits across all variables and bit registers.
    pub num_clbits: u64,
    /// Number of declared classical variables and registers.
    pub num_vars: usize,
    /// Number of composite user gate definitions in the program table.
    pub num_gate_defs: usize,
    /// Number of opaque gate definitions in the program table.
    pub num_opaque_defs: usize,
    /// Number of reachable basic blocks in the entry tree.
    pub num_blocks: usize,
    /// Total operations across all reachable blocks (including `GPhase`, `Barrier`, and `If`).
    pub total_ops: usize,
    /// Reachable calls per [`StandardGate`], sorted in [`StandardGate::ALL`] order (non-zero only).
    pub standard_gate_counts: Vec<(StandardGate, usize)>,
    /// Reachable calls per user/opaque [`GateId`], sorted by ascending `GateId` (non-zero only).
    pub user_gate_counts: Vec<(GateId, usize)>,
    /// Reachable gate calls acting on exactly 1 qubit (`controls + targets == 1`).
    /// Bare uncontrolled `GPhase` acts on 0 qubits and is excluded from width buckets.
    pub single_qubit_gates: usize,
    /// Reachable gate calls acting on exactly 2 qubits (`controls + targets == 2`).
    pub two_qubit_gates: usize,
    /// Reachable gate calls acting on 3 or more qubits (`controls + targets >= 3`).
    pub multi_qubit_gates: usize,
    /// Total reachable [`Op::Measure`] instructions.
    pub measure_count: usize,
    /// Total reachable [`Op::Reset`] instructions.
    pub reset_count: usize,
    /// Total reachable [`Op::Barrier`] instructions.
    pub barrier_count: usize,
    /// Total reachable control-flow instructions (`Op::If`).
    pub control_flow_ops: usize,
    /// Logical quantum depth estimate (`Exact` for straight-line static circuits, else `Dynamic`).
    pub depth: DepthEstimate,
    /// Cached [`IrCapabilities`] of the analyzed circuit.
    pub capabilities: IrCapabilities,
    /// Coarse [`IrProfile`] of the analyzed circuit.
    pub profile: IrProfile,
}

struct WorkBudget {
    limit: usize,
    left: usize,
}

impl WorkBudget {
    fn new(limit: usize) -> Self {
        Self { limit, left: limit }
    }

    fn debit(&mut self, count: usize, span: Span) -> Result<(), StatsError> {
        self.left = self
            .left
            .checked_sub(count)
            .ok_or(StatsError::ResourceLimit {
                limit: self.limit,
                span,
            })?;
        Ok(())
    }
}

enum LayerStore {
    Dense(Vec<u64>),
    Sparse(HashMap<u32, u64>),
}

struct DepthTracker {
    num_qubits: u32,
    store: LayerStore,
    /// Floor layer imposed by the most recent full-circuit barrier (`O(1)` updates).
    all_floor: u64,
    /// Current maximum layer across all qubits.
    global_max: u64,
}

impl DepthTracker {
    fn new(num_qubits: u32, budget: &mut WorkBudget) -> Result<Self, StatsError> {
        let width = num_qubits as usize;
        let store = if width <= EAGER_DENSE_QUBITS {
            budget.debit(width, Span::DUMMY)?;
            let mut v = Vec::new();
            v.try_reserve_exact(width)
                .map_err(|_| StatsError::AllocationFailed { span: Span::DUMMY })?;
            v.resize(width, 0);
            LayerStore::Dense(v)
        } else {
            LayerStore::Sparse(HashMap::new())
        };
        Ok(Self {
            num_qubits,
            store,
            all_floor: 0,
            global_max: 0,
        })
    }

    fn get(&self, q: u32) -> u64 {
        let raw = match &self.store {
            LayerStore::Dense(v) => v.get(q as usize).copied().unwrap_or(0),
            LayerStore::Sparse(map) => map.get(&q).copied().unwrap_or(0),
        };
        raw.max(self.all_floor)
    }

    fn set(
        &mut self,
        q: u32,
        layer: u64,
        budget: &mut WorkBudget,
        span: Span,
    ) -> Result<(), StatsError> {
        if matches!(&self.store, LayerStore::Sparse(map) if map.len() > EAGER_DENSE_QUBITS)
            && (self.num_qubits as usize) <= MAX_DENSE_QUBITS
        {
            self.try_promote_dense(budget, span)?;
        }
        match &mut self.store {
            LayerStore::Dense(v) => {
                if let Some(slot) = v.get_mut(q as usize) {
                    *slot = layer;
                }
            }
            LayerStore::Sparse(map) => {
                map.try_reserve(1)
                    .map_err(|_| StatsError::AllocationFailed { span })?;
                map.insert(q, layer);
            }
        }
        self.global_max = self.global_max.max(layer);
        Ok(())
    }

    fn try_promote_dense(&mut self, budget: &mut WorkBudget, span: Span) -> Result<(), StatsError> {
        let LayerStore::Sparse(map) = &self.store else {
            return Ok(());
        };
        let width = self.num_qubits as usize;
        budget.debit(width, span)?;
        budget.debit(map.len(), span)?;
        let mut dense = Vec::new();
        dense
            .try_reserve_exact(width)
            .map_err(|_| StatsError::AllocationFailed { span })?;
        dense.resize(width, self.all_floor);
        for (&q, &val) in map {
            if let Some(slot) = dense.get_mut(q as usize) {
                *slot = val.max(self.all_floor);
            }
        }
        self.store = LayerStore::Dense(dense);
        Ok(())
    }

    fn advance_single(
        &mut self,
        q: u32,
        budget: &mut WorkBudget,
        span: Span,
    ) -> Result<(), StatsError> {
        let next = self.get(q).saturating_add(1);
        self.set(q, next, budget, span)
    }

    /// Advances every qubit touched by a gate call (`targets` plus all
    /// modifier controls of `op`) to `1 + max(layer)`.
    fn advance_gate(
        &mut self,
        targets: &[QubitOperand],
        op: &Op,
        budget: &mut WorkBudget,
        span: Span,
    ) -> Result<(), StatsError> {
        let ids = || {
            targets
                .iter()
                .copied()
                .chain(op.controls().map(|c| c.qubit))
                .map(|q| {
                    let QubitOperand::Static(id) = q;
                    id.as_u32()
                })
        };
        let mut max_layer = 0u64;
        let mut any = false;
        for q in ids() {
            any = true;
            max_layer = max_layer.max(self.get(q));
        }
        if !any {
            return Ok(());
        }
        let next = max_layer.saturating_add(1);
        for q in ids() {
            self.set(q, next, budget, span)?;
        }
        Ok(())
    }

    fn barrier_all(&mut self) {
        if self.num_qubits > 0 {
            self.all_floor = self.global_max;
        }
    }

    fn barrier_prefix(
        &mut self,
        count: u32,
        budget: &mut WorkBudget,
        span: Span,
    ) -> Result<(), StatsError> {
        if count == 0 {
            return Ok(());
        }
        if count >= self.num_qubits {
            self.barrier_all();
            return Ok(());
        }
        let k = count as usize;
        budget.debit(k, span)?;

        // Compute the maximum effective layer over `0..count`.
        let max_layer = match &self.store {
            LayerStore::Dense(v) => {
                let mut m = self.all_floor;
                for &val in &v[..k] {
                    m = m.max(val);
                }
                m
            }
            LayerStore::Sparse(map) => {
                let mut m = self.all_floor;
                if map.len() < k {
                    for (&q, &val) in map {
                        if q < count {
                            m = m.max(val);
                        }
                    }
                } else {
                    for q in 0..count {
                        if let Some(&val) = map.get(&q) {
                            m = m.max(val);
                        }
                    }
                }
                m
            }
        };

        // If no qubit in `0..count` exceeds `all_floor`, every qubit in the prefix
        // already sits at `all_floor`, so synchronization is a no-op.
        if max_layer <= self.all_floor {
            return Ok(());
        }

        if matches!(self.store, LayerStore::Sparse(_))
            && k > EAGER_DENSE_QUBITS
            && (self.num_qubits as usize) <= MAX_DENSE_QUBITS
        {
            self.try_promote_dense(budget, span)?;
        }

        match &mut self.store {
            LayerStore::Dense(v) => {
                v[..k].fill(max_layer);
            }
            LayerStore::Sparse(map) => {
                map.try_reserve(k)
                    .map_err(|_| StatsError::AllocationFailed { span })?;
                for q in 0..count {
                    map.insert(q, max_layer);
                }
            }
        }
        Ok(())
    }

    fn barrier_explicit(
        &mut self,
        qubits: &[QubitOperand],
        budget: &mut WorkBudget,
        span: Span,
    ) -> Result<(), StatsError> {
        if qubits.is_empty() {
            return Ok(());
        }
        budget.debit(qubits.len(), span)?;
        let mut max_layer = 0u64;
        for q in qubits {
            let QubitOperand::Static(id) = *q;
            max_layer = max_layer.max(self.get(id.as_u32()));
        }
        for q in qubits {
            let QubitOperand::Static(id) = *q;
            self.set(id.as_u32(), max_layer, budget, span)?;
        }
        Ok(())
    }
}

/// Computes static syntactic counts and logical quantum layer depth for a verified circuit.
///
/// Both arms of a branch contribute to the counts. A composite call counts
/// once regardless of its body. Use [`crate::inline_gates`] first for expanded
/// counts. Barriers synchronize the affected qubits without adding a layer.
///
/// # Errors
///
/// [`StatsError::ResourceLimit`] reports exhaustion of [`StatsOptions::max_work`].
/// A single instruction can consume many units when scanning a wide barrier.
/// Workspace allocation can fail with [`StatsError::AllocationFailed`].
///
/// # Example
///
/// ```
/// use qasmkit_common::Span;
/// use qasmkit_ir::{
///     DepthEstimate, GateTarget, IrBuilder, StandardGate, StatsOptions, VerifyOptions,
///     analyze_stats,
/// };
///
/// let mut b = IrBuilder::new();
/// let s = Span::DUMMY;
/// let q = b.add_qreg("q", 2, s).unwrap();
/// let q0 = b.qubit(q, 0, s).unwrap();
/// let q1 = b.qubit(q, 1, s).unwrap();
/// b.entry()
///     .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s).unwrap()
///     .gate(GateTarget::Standard(StandardGate::X), vec![], &[q1], s).unwrap()
///     .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s).unwrap();
/// let ir = b.build_verified(&VerifyOptions::default()).unwrap();
/// let stats = analyze_stats(&ir, &StatsOptions::default()).unwrap();
/// assert_eq!(stats.depth, DepthEstimate::Exact(2));
/// assert_eq!(stats.single_qubit_gates, 2);
/// assert_eq!(stats.two_qubit_gates, 1);
/// ```
pub fn analyze_stats(ir: &VerifiedIr, options: &StatsOptions) -> Result<CircuitStats, StatsError> {
    let mut budget = WorkBudget::new(options.max_work);

    // Declaration summary work.
    budget.debit(ir.qregs().len(), Span::DUMMY)?;
    budget.debit(ir.vars().len(), Span::DUMMY)?;
    budget.debit(ir.gates().len(), Span::DUMMY)?;

    let mut num_clbits: u64 = 0;
    for var in ir.vars() {
        let bits = match var.ty {
            ClassicalType::Bit => 1u64,
            ClassicalType::BitReg(n) => u64::from(n),
        };
        num_clbits = num_clbits.saturating_add(bits);
    }

    let mut num_gate_defs = 0usize;
    let mut num_opaque_defs = 0usize;
    for gate in ir.gates() {
        match gate.kind {
            crate::GateDefKind::Composite { .. } => num_gate_defs += 1,
            crate::GateDefKind::Opaque => num_opaque_defs += 1,
        }
    }

    let caps = ir.capabilities();
    let dynamic_depth = caps.contains(IrCapabilities::FORWARD_BRANCH)
        || caps.contains(IrCapabilities::ELSE_OR_SWITCH)
        || caps.contains(IrCapabilities::DYNAMIC_ANGLES)
        || caps.contains(IrCapabilities::CLASSICAL_COMPUTE);

    let mut depth_tracker = if dynamic_depth {
        None
    } else {
        Some(DepthTracker::new(ir.num_qubits(), &mut budget)?)
    };

    let mut std_counts = [0usize; StandardGate::ALL.len()];
    let mut user_counts = Vec::new();
    user_counts
        .try_reserve_exact(ir.gates().len())
        .map_err(|_| StatsError::AllocationFailed { span: Span::DUMMY })?;
    user_counts.resize(ir.gates().len(), 0usize);

    let mut num_blocks = 0usize;
    let mut total_ops = 0usize;
    let mut single_qubit_gates = 0usize;
    let mut two_qubit_gates = 0usize;
    let mut multi_qubit_gates = 0usize;
    let mut measure_count = 0usize;
    let mut reset_count = 0usize;
    let mut barrier_count = 0usize;
    let mut control_flow_ops = 0usize;

    let mut stack = Vec::new();
    stack
        .try_reserve(1)
        .map_err(|_| StatsError::AllocationFailed { span: Span::DUMMY })?;
    stack.push(ir.entry());

    while let Some(block_id) = stack.pop() {
        budget.debit(1, Span::DUMMY)?;
        let Some(block) = ir.block(block_id) else {
            continue;
        };
        num_blocks += 1;

        for op in &block.ops {
            let span = op.span();
            budget.debit(1, span)?;
            total_ops += 1;

            match op {
                Op::GateCall {
                    target,
                    modifiers,
                    targets,
                    ..
                } => {
                    match *target {
                        GateTarget::Standard(std_gate) => {
                            let idx = std_gate as usize;
                            if let Some(slot) = std_counts.get_mut(idx) {
                                *slot += 1;
                            }
                        }
                        GateTarget::User(gate_id) => {
                            if let Some(slot) = user_counts.get_mut(gate_id.index()) {
                                *slot += 1;
                            }
                        }
                    }

                    // Bound the scan even for long chains of Inv/Pow without controls.
                    budget.debit(modifiers.len(), span)?;
                    budget.debit(targets.len(), span)?;
                    let mut arity = targets.len();
                    for modifier in modifiers {
                        if let crate::Modifier::Controls(group) = modifier {
                            budget.debit(group.len(), span)?;
                            arity += group.len();
                        }
                    }
                    match arity {
                        0 => {}
                        1 => single_qubit_gates += 1,
                        2 => two_qubit_gates += 1,
                        _ => multi_qubit_gates += 1,
                    }

                    if let Some(tracker) = &mut depth_tracker {
                        tracker.advance_gate(targets, op, &mut budget, span)?;
                    }
                }
                Op::Measure { qubit, .. } => {
                    measure_count += 1;
                    if let Some(tracker) = &mut depth_tracker {
                        let QubitOperand::Static(id) = *qubit;
                        tracker.advance_single(id.as_u32(), &mut budget, span)?;
                    }
                }
                Op::Reset { qubit, .. } => {
                    reset_count += 1;
                    if let Some(tracker) = &mut depth_tracker {
                        let QubitOperand::Static(id) = *qubit;
                        tracker.advance_single(id.as_u32(), &mut budget, span)?;
                    }
                }
                Op::Barrier { targets, .. } => {
                    barrier_count += 1;
                    match targets {
                        BarrierTargets::All => {
                            if let Some(tracker) = &mut depth_tracker {
                                tracker.barrier_all();
                            }
                        }
                        BarrierTargets::Prefix(count) => {
                            if let Some(tracker) = &mut depth_tracker {
                                tracker.barrier_prefix(*count, &mut budget, span)?;
                            }
                        }
                        BarrierTargets::Qubits(qs) => {
                            if let Some(tracker) = &mut depth_tracker {
                                tracker.barrier_explicit(qs, &mut budget, span)?;
                            } else {
                                budget.debit(qs.len(), span)?;
                            }
                        }
                    }
                }
                Op::If { .. } => {
                    control_flow_ops += 1;
                    depth_tracker = None;
                    for child in op.child_blocks().rev() {
                        stack
                            .try_reserve(1)
                            .map_err(|_| StatsError::AllocationFailed { span })?;
                        stack.push(child);
                    }
                }
            }
        }
    }

    let mut standard_gate_counts = Vec::new();
    for (idx, &count) in std_counts.iter().enumerate() {
        if count > 0 {
            standard_gate_counts
                .try_reserve(1)
                .map_err(|_| StatsError::AllocationFailed { span: Span::DUMMY })?;
            standard_gate_counts.push((StandardGate::ALL[idx], count));
        }
    }

    let mut user_gate_counts = Vec::new();
    for (idx, &count) in user_counts.iter().enumerate() {
        if count > 0 {
            user_gate_counts
                .try_reserve(1)
                .map_err(|_| StatsError::AllocationFailed { span: Span::DUMMY })?;
            user_gate_counts.push((GateId::new(idx as u32), count));
        }
    }

    let depth = match depth_tracker {
        Some(tracker) => DepthEstimate::Exact(tracker.global_max),
        None => DepthEstimate::Dynamic,
    };

    Ok(CircuitStats {
        num_qubits: ir.num_qubits(),
        num_qregs: ir.qregs().len(),
        num_clbits,
        num_vars: ir.vars().len(),
        num_gate_defs,
        num_opaque_defs,
        num_blocks,
        total_ops,
        standard_gate_counts,
        user_gate_counts,
        single_qubit_gates,
        two_qubit_gates,
        multi_qubit_gates,
        measure_count,
        reset_count,
        barrier_count,
        control_flow_ops,
        depth,
        capabilities: caps,
        profile: ir.profile(),
    })
}
