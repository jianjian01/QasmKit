use crate::{Complex, Complex32, SimError};
use qasmkit_ir::{
    BarrierTargets, ExprId, ExprNode, GateBarrierTargets, GateBodyOp, GateDefKind, InlineOptions,
    Modifier, Op, Param, VerifiedIr,
};

/// Storage and arithmetic precision for state amplitudes.
///
/// Probabilities and Pauli expectation reductions always accumulate in `f64`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// Two `f64` components per amplitude (16 bytes).
    #[default]
    Double,
    /// Two `f32` components per amplitude (8 bytes).
    Single,
}
impl Precision {
    /// Storage in bytes for one complex amplitude.
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Double => size_of::<Complex>() as u64,
            Self::Single => size_of::<Complex32>() as u64,
        }
    }
}

/// Compilation policy, opt-in optimizations, and compiler budgets.
///
/// Construct via [`CompileOptions::default`] and mutate fields directly; this
/// struct is `#[non_exhaustive]` so external code cannot use struct literals.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct CompileOptions {
    /// Amplitude precision fixed for the lifetime of the compiled plan
    /// (default [`Precision::Double`]).
    pub precision: Precision,
    /// Fuse adjacent compatible gates within straight-line regions
    /// (default `false`).
    pub fusion: bool,
    /// Share a deterministic snapshot before the first measurement or reset
    /// when memory and schedule cost permit (default `false`).
    pub cache_prefix: bool,
    /// Reuse one reference tableau projection for terminal Clifford
    /// measurements when memory and work budgets permit (default `false`).
    pub stabilizer_joint: bool,
    /// Renumber only referenced qubits for classical sampling plans
    /// (default `false`).
    pub compress_qubits: bool,
    /// Independently sample disconnected static components (default `false`).
    ///
    /// Implies qubit compression for static [`crate::OutputKind::Samples`]
    /// plans and assigns per-component Philox streams, which changes individual
    /// shots while preserving the joint distribution.
    pub split_components: bool,
    /// Inliner budgets and verification policy (default [`InlineOptions::default`]).
    ///
    /// The simulator always selects the target basis, forces
    /// `allow_opaque = false` and `verify.allow_non_finite_const = false`,
    /// ignores custom basis gate lists, and clamps expansion ceilings to
    /// [`ResourceLimits::max_bytes`].
    pub inline: InlineOptions,
    /// Maximum number of executable instructions, including jumps and expanded
    /// Clifford operations, after lowering (default `1_000_000`).
    pub max_instructions: usize,
    /// Simulator traversal, folding, and emission work budget, separate from
    /// IR inlining work (default `10_000_000`).
    pub max_work: usize,
}
impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            precision: Precision::Double,
            inline: InlineOptions::default(),
            fusion: false,
            cache_prefix: false,
            stabilizer_joint: false,
            compress_qubits: false,
            split_components: false,
            max_instructions: 1_000_000,
            max_work: 10_000_000,
        }
    }
}

impl CompileOptions {
    /// Returns options with all safe opt-in simulator optimizations enabled
    /// (`fusion`, `cache_prefix`, `stabilizer_joint`, `compress_qubits`, and
    /// `split_components`), keeping double precision.
    pub fn fast() -> Self {
        Self {
            fusion: true,
            cache_prefix: true,
            stabilizer_joint: true,
            compress_qubits: true,
            split_components: true,
            ..Self::default()
        }
    }

    /// Sets amplitude storage precision.
    pub fn with_precision(mut self, precision: Precision) -> Self {
        self.precision = precision;
        self
    }

    /// Enables or disables adjacent gate fusion.
    pub fn with_fusion(mut self, enabled: bool) -> Self {
        self.fusion = enabled;
        self
    }

    /// Enables or disables deterministic prefix state caching.
    pub fn with_cache_prefix(mut self, enabled: bool) -> Self {
        self.cache_prefix = enabled;
        self
    }

    /// Enables or disables shared Clifford stabilizer projection for terminal measurements.
    pub fn with_stabilizer_joint(mut self, enabled: bool) -> Self {
        self.stabilizer_joint = enabled;
        self
    }

    /// Enables or disables qubit compression for classical sampling plans.
    pub fn with_compress_qubits(mut self, enabled: bool) -> Self {
        self.compress_qubits = enabled;
        self
    }

    /// Enables or disables independent sampling of disconnected static components.
    pub fn with_split_components(mut self, enabled: bool) -> Self {
        self.split_components = enabled;
        self
    }
}

/// Per-request resource ceilings enforced before allocation and execution.
///
/// All applicable limits must hold simultaneously. When executing a compiled
/// [`crate::ExecutionPlan`], each field takes the minimum of the compiling and
/// executing [`crate::Simulator`] limits. Construct via
/// [`ResourceLimits::default`] and mutate fields directly.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceLimits {
    /// Maximum concurrent execution threads, including the caller (default `1`).
    ///
    /// Must be positive. On `wasm` targets, execution always uses `1` thread.
    pub max_threads: usize,
    /// Maximum simultaneously live managed buffers in bytes (default `512 MiB`).
    ///
    /// Excludes caller input, IR-internal scratch, thread stacks, and standard
    /// library synchronization internals.
    pub max_bytes: u64,
    /// Maximum number of requested sampling shots (default `1_000_000`).
    pub max_shots: u64,
    /// Maximum returned result size in bytes (default `512 MiB`).
    pub max_output_bytes: u64,
    /// Maximum estimated amplitude visits and instruction dispatches
    /// (default `1 << 34`).
    pub max_execution_work: u64,
}
impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            max_threads: 1,
            max_shots: 1_000_000,
            max_bytes: 512 << 20,
            max_output_bytes: 512 << 20,
            max_execution_work: 1 << 34,
        }
    }
}
impl ResourceLimits {
    /// Sets the maximum number of concurrent execution threads (including the caller).
    pub const fn with_max_threads(mut self, max_threads: usize) -> Self {
        self.max_threads = max_threads;
        self
    }

    /// Sets the peak managed memory ceiling in bytes.
    pub const fn with_max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Sets the maximum number of sampling shots per call.
    pub const fn with_max_shots(mut self, max_shots: u64) -> Self {
        self.max_shots = max_shots;
        self
    }

    /// Sets the maximum returned output size in bytes.
    pub const fn with_max_output_bytes(mut self, max_output_bytes: u64) -> Self {
        self.max_output_bytes = max_output_bytes;
        self
    }

    /// Sets the maximum estimated execution work units.
    pub const fn with_max_execution_work(mut self, max_execution_work: u64) -> Self {
        self.max_execution_work = max_execution_work;
        self
    }

    pub(crate) fn intersect(self, rhs: Self) -> Self {
        Self {
            max_threads: self.max_threads.min(rhs.max_threads),
            max_shots: self.max_shots.min(rhs.max_shots),
            max_bytes: self.max_bytes.min(rhs.max_bytes),
            max_output_bytes: self.max_output_bytes.min(rhs.max_output_bytes),
            max_execution_work: self.max_execution_work.min(rhs.max_execution_work),
        }
    }
    pub(crate) fn check_state(self, bytes: u64, work: u64) -> Result<(), SimError> {
        check("threads", 1, self.max_threads as u64)?;
        check("output bytes", bytes, self.max_output_bytes)?;
        check("peak bytes", bytes, self.max_bytes)?;
        check("execution work", work, self.max_execution_work)
    }
}

/// Pre-allocation cost estimate and selected execution strategy.
///
/// Returned unchecked by [`crate::Simulator::estimate_resources`],
/// [`crate::Simulator::estimate_run_resources`], and
/// [`crate::Simulator::estimate_expectation_resources`]. Always call
/// [`ResourceEstimate::check`] before relying on the selected strategy or
/// proceeding with execution.
#[derive(Debug, Clone, Copy, Default)]
pub struct ResourceEstimate {
    /// Precision selected at compilation or by the supplied state.
    pub precision: Precision,
    /// Maximum concurrent execution threads, including the caller.
    pub threads: usize,
    /// Additional managed buffers for parallel execution, including extra states.
    pub worker_bytes: u64,
    /// Shared deterministic trajectory snapshot, zero on fallback.
    pub prefix_bytes: u64,
    /// Heap storage of the immutable plan.
    pub plan_bytes: u64,
    /// State buffer, also counted as output only for statevector plans.
    pub state_bytes: u64,
    /// Number of samples, zero for full-state evolution.
    pub shots: u64,
    /// Selected joint sampler, absent for full-state evolution.
    pub algorithm: Option<crate::SamplingAlgorithm>,
    /// Mutable classical storage for one trajectory.
    pub classical_bytes: u64,
    /// Measurement table or sorted batch.
    pub measurement_bytes: u64,
    /// Temporary count index.
    pub index_bytes: u64,
    /// Classical register descriptors and names in the result.
    pub layout_bytes: u64,
    /// Worst-case count keys and frequencies.
    pub counts_bytes: u64,
    /// Optional per-shot records.
    pub memory_bytes: u64,
    /// Combined result storage.
    pub output_bytes: u64,
    /// Simultaneously live managed buffers.
    pub peak_bytes: u64,
    /// Includes initialization, per-gate work and final norm check.
    pub execution_work: u64,
    /// Effective per-field minimum of plan and executor limits.
    pub limits: ResourceLimits,
}
impl ResourceEstimate {
    /// Checks every estimated resource against its effective limit before allocating.
    ///
    /// # Errors
    ///
    /// Returns [`SimError::Limit`] if `threads`, `shots`, `peak_bytes`,
    /// `output_bytes`, or `execution_work` exceeds the corresponding ceiling in
    /// [`Self::limits`].
    pub fn check(&self) -> Result<(), SimError> {
        check(
            "threads",
            self.threads as u64,
            self.limits.max_threads as u64,
        )?;
        check("shots", self.shots, self.limits.max_shots)?;
        check("peak bytes", self.peak_bytes, self.limits.max_bytes)?;
        self.limits
            .check_state(self.output_bytes, self.execution_work)
    }
}
pub(crate) fn check(resource: &'static str, required: u64, limit: u64) -> Result<(), SimError> {
    if required > limit {
        Err(SimError::Limit {
            resource,
            required,
            limit,
        })
    } else {
        Ok(())
    }
}

// Bound synchronization overhead even for an unrestricted host policy.
pub(crate) fn thread_cap(limits: ResourceLimits) -> usize {
    if cfg!(target_family = "wasm") || limits.max_threads <= 1 {
        return 1;
    }
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(limits.max_threads)
        .min(64)
}

pub(crate) fn dimension(n: usize, precision: Precision) -> Result<(usize, u64), SimError> {
    let len = 1usize
        .checked_shl(n.try_into().map_err(|_| SimError::Overflow)?)
        .ok_or(SimError::Overflow)?;
    let layout = match precision {
        Precision::Double => std::alloc::Layout::array::<Complex>(len),
        Precision::Single => std::alloc::Layout::array::<Complex32>(len),
    }
    .map_err(|_| SimError::Overflow)?;
    Ok((len, layout.size() as u64))
}

pub(crate) struct Budget {
    pub keep_measurements: bool,
    pub options: CompileOptions,
    limits: ResourceLimits,
    work: usize,
    bytes: usize,
    pub ir_bytes: usize,
}
impl Budget {
    pub fn new(options: &CompileOptions, limits: ResourceLimits) -> Self {
        // Only copy policy and ceilings, never a caller's custom gate list.
        let mut inline = InlineOptions::default();
        inline.allow_opaque = false;
        inline.max_inlined_ops = options.inline.max_inlined_ops;
        inline.max_call_depth = options.inline.max_call_depth;
        inline.max_pow_unroll = options.inline.max_pow_unroll;
        inline.max_generated_exprs = options.inline.max_generated_exprs;
        inline.max_work = options.inline.max_work;
        inline.verify = options.inline.verify;
        inline.verify.allow_non_finite_const = false;
        Self {
            keep_measurements: false,
            options: CompileOptions {
                precision: options.precision,
                fusion: options.fusion,
                cache_prefix: options.cache_prefix,
                stabilizer_joint: options.stabilizer_joint,
                compress_qubits: options.compress_qubits,
                split_components: options.split_components,
                inline,
                max_work: options.max_work,
                max_instructions: options.max_instructions,
            },
            limits,
            work: 0,
            bytes: 0,
            ir_bytes: 0,
        }
    }
    pub fn work(&mut self, count: usize) -> Result<(), SimError> {
        self.work = self.work.checked_add(count).ok_or(SimError::Overflow)?;
        check(
            "compile work",
            self.work as u64,
            self.options.max_work as u64,
        )
    }
    pub fn charge(&mut self, bytes: usize) -> Result<(), SimError> {
        self.bytes = self.bytes.checked_add(bytes).ok_or(SimError::Overflow)?;
        self.check_peak()
    }
    fn check_peak(&self) -> Result<(), SimError> {
        let bytes = self
            .bytes
            .checked_add(self.ir_bytes)
            .ok_or(SimError::Overflow)?;
        check("compile bytes", bytes as u64, self.limits.max_bytes)
    }
    pub fn reserve<T>(&mut self, count: usize) -> Result<Vec<T>, SimError> {
        let bytes = std::alloc::Layout::array::<T>(count)
            .map_err(|_| SimError::Overflow)?
            .size();
        self.charge(bytes)?;
        let mut values = Vec::new();
        values.try_reserve_exact(count)?;
        Ok(values)
    }
    // Bound each growing IR table before expansion. These separate ceilings
    // cannot bound the inliner's aggregate scratch use. Check the combined
    // visible output again before allocating the executable plan.
    pub fn limit_inline(&mut self) {
        let opts = &mut self.options.inline;
        let bytes = usize::try_from(self.limits.max_bytes).unwrap_or(usize::MAX);
        let ops = bytes / size_of::<Op>();
        let exprs = bytes / size_of::<ExprNode>();
        opts.max_inlined_ops = opts.max_inlined_ops.min(ops);
        opts.verify.max_ops = opts.verify.max_ops.min(ops);
        opts.max_generated_exprs = opts.max_generated_exprs.min(exprs);
        opts.verify.max_expr_nodes = opts.verify.max_expr_nodes.min(exprs);
        opts.verify.max_operands = opts.verify.max_operands.min(bytes / size_of::<ExprId>());
    }

    pub fn check_ir(&mut self, ir: &VerifiedIr, output: bool) -> Result<(), SimError> {
        let mut t = Tables { bytes: 0, output };
        let p = ir.program();
        t.table(&p.qregs)?;
        t.table(&p.vars)?;
        t.table(&p.hardware_qubits)?;
        t.table(&p.blocks)?;
        t.table(&p.exprs)?;
        t.table(&p.gates)?;
        for reg in ir.qregs() {
            self.work(1)?;
            t.text(&reg.name)?;
        }
        for var in ir.vars() {
            self.work(1)?;
            t.text(&var.name)?;
        }
        self.work(ir.exprs().len())?;
        for expr in ir.exprs() {
            match expr {
                ExprNode::UnsignedInt(n, _) => t.add(n.as_str().len())?,
                ExprNode::MathCall { args, .. } => t.table(args)?,
                _ => {}
            }
        }
        for block in ir.blocks() {
            self.work(1)?;
            self.work(block.ops.len())?;
            t.table(&block.ops)?;
            for op in &block.ops {
                match op {
                    Op::GateCall {
                        params,
                        targets,
                        modifiers,
                        ..
                    } => t.call(self, params, targets, modifiers)?,
                    Op::Barrier {
                        targets: BarrierTargets::Qubits(q),
                        ..
                    } => t.table(q)?,
                    _ => {}
                }
            }
        }
        for gate in ir.gates() {
            self.work(1)?;
            t.text(&gate.name)?;
            for names in [&gate.params, &gate.qubits] {
                self.work(names.len())?;
                t.table(names)?;
                for name in names {
                    t.text(name)?;
                }
            }
            if let GateDefKind::Composite { body } = &gate.kind {
                self.work(body.len())?;
                t.table(body)?;
                for op in body {
                    match op {
                        GateBodyOp::GateCall {
                            params,
                            targets,
                            modifiers,
                            ..
                        } => t.call(self, params, targets, modifiers)?,
                        GateBodyOp::Barrier {
                            targets: GateBarrierTargets::Qubits(q),
                            ..
                        } => t.table(q)?,
                        _ => {}
                    }
                }
            }
        }
        self.ir_bytes = self.ir_bytes.max(t.bytes);
        self.check_peak()
    }
}

// Input lengths estimate copying cost. For the owned output, include any
// spare capacity still live during compilation.
struct Tables {
    bytes: usize,
    output: bool,
}
impl Tables {
    fn add(&mut self, n: usize) -> Result<(), SimError> {
        self.bytes = self.bytes.checked_add(n).ok_or(SimError::Overflow)?;
        Ok(())
    }
    fn table<T>(&mut self, v: &Vec<T>) -> Result<(), SimError> {
        let n = if self.output { v.capacity() } else { v.len() };
        self.add(n.checked_mul(size_of::<T>()).ok_or(SimError::Overflow)?)
    }
    fn text(&mut self, s: &String) -> Result<(), SimError> {
        self.add(if self.output { s.capacity() } else { s.len() })
    }
    fn call<Q>(
        &mut self,
        budget: &mut Budget,
        params: &Vec<Param>,
        targets: &Vec<Q>,
        modifiers: &Vec<Modifier<Q>>,
    ) -> Result<(), SimError> {
        self.table(params)?;
        self.table(targets)?;
        self.table(modifiers)?;
        budget.work(modifiers.len())?;
        for m in modifiers {
            if let Modifier::Controls(group) = m {
                self.table(group)?;
            }
        }
        Ok(())
    }
}
