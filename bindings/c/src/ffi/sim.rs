//! Simulator C11 ABI bindings (execution plans, parameterized sweeps, sampling,
//! Pauli expectation, resource estimates, and zero-copy statevector views).

use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use qasmkit_sim::{Complex, Complex32, ParameterSlot, ResourceEstimate, ResourceLimits};

use crate::core::QasmError;
use crate::core::sim::{
    ExecutionPlan, OutputKindValue, ParameterizedPlan, PauliKind, PauliTermInput, PrecisionKind,
    SampleAlgorithmRequest, SampleResult, SimCompileOptions, SimResourceLimits, SimRunOptions,
    Simulator, Statevector, Statevector32, check_resource_estimate, make_expr_slot, make_gate_slot,
    sampling_algorithm_from_parts, sampling_algorithm_to_parts,
};

use super::ir::{QkCircuit, QkStandardGate, standard_gate_to_core};
use super::{
    OptionsStruct, QK_STATUS_INVALID_ARGUMENT, QK_STATUS_OK, QkError, QkSpan, QkStatus, QkStrView,
    QkString, clear_out_ptr, clear_out_string, ffi_try_status, ffi_try_with_err,
    init_options_struct, read_options_struct, span_from_core,
};

/// Floating-point amplitude precision (`QkPrecision`).
pub type QkPrecision = u32;
/// 64-bit IEEE-754 double precision (`f64`, 16 bytes/amplitude).
pub const QK_PRECISION_DOUBLE: QkPrecision = 0;
/// 32-bit IEEE-754 single precision (`f32`, 8 bytes/amplitude).
pub const QK_PRECISION_SINGLE: QkPrecision = 1;

/// Target execution output kind (`QkOutputKind`).
pub type QkOutputKind = u32;
/// Full statevector / Pauli expectation execution.
pub const QK_OUTPUT_STATEVECTOR: QkOutputKind = 0;
/// Statevector-based classical sampling.
pub const QK_OUTPUT_SAMPLES: QkOutputKind = 1;
/// Exact Clifford stabilizer tableau sampling.
pub const QK_OUTPUT_STABILIZER_SAMPLES: QkOutputKind = 2;

/// Sampling backend selection request for `qk_simulator_sample`.
pub type QkSampleAlgorithmRequest = u32;
/// Automatically select stabilizer or statevector sampling (`sample_auto`).
pub const QK_SAMPLE_ALGO_AUTO: QkSampleAlgorithmRequest = 0;
/// Force statevector sampling (`sample`).
pub const QK_SAMPLE_ALGO_STATEVECTOR: QkSampleAlgorithmRequest = 1;
/// Force Clifford stabilizer sampling (`sample_stabilizer`).
pub const QK_SAMPLE_ALGO_STABILIZER: QkSampleAlgorithmRequest = 2;

/// Selected joint sampling algorithm reported in metadata and resource estimates.
pub type QkSamplingAlgorithm = u32;
/// Independent state-vector trajectory per shot.
pub const QK_SAMPLING_TRAJECTORY: QkSamplingAlgorithm = 0;
/// Independent packed Clifford stabilizer tableau per shot.
pub const QK_SAMPLING_STABILIZER: QkSamplingAlgorithm = 1;
/// Shared terminal Clifford stabilizer projection.
pub const QK_SAMPLING_STABILIZER_JOINT: QkSamplingAlgorithm = 2;
/// Independent sampling of disconnected static components using full CDF tables.
pub const QK_SAMPLING_COMPONENTS: QkSamplingAlgorithm = 3;
/// Component sampling projecting each component onto its observed qubits.
pub const QK_SAMPLING_COMPONENT_MARGINALS: QkSamplingAlgorithm = 4;
/// Constant all-zero classical output without statevector allocation.
pub const QK_SAMPLING_CONSTANT: QkSamplingAlgorithm = 5;
/// Cumulative distribution table over all basis states.
pub const QK_SAMPLING_FULL_CDF: QkSamplingAlgorithm = 6;
/// Cumulative distribution table over observed qubits.
pub const QK_SAMPLING_MARGINAL_CDF: QkSamplingAlgorithm = 7;
/// Batched sorted-threshold state scan (see `sorted_batch_size`).
pub const QK_SAMPLING_SORTED: QkSamplingAlgorithm = 8;

/// Single-qubit Pauli operator (`QkPauli`).
pub type QkPauli = u32;
/// Identity `I`.
pub const QK_PAULI_I: QkPauli = 0;
/// Pauli `X`.
pub const QK_PAULI_X: QkPauli = 1;
/// Pauli `Y`.
pub const QK_PAULI_Y: QkPauli = 2;
/// Pauli `Z`.
pub const QK_PAULI_Z: QkPauli = 3;

/// Parameter slot kind (`QkParameterSlotKind`).
pub type QkParameterSlotKind = u32;
/// Direct `Param::Float` argument in an `Op::GateCall`.
pub const QK_PARAM_SLOT_GATE: QkParameterSlotKind = 0;
/// `ExprNode::Float` leaf in the IR expression pool.
pub const QK_PARAM_SLOT_EXPRESSION: QkParameterSlotKind = 1;

/// Double-precision complex amplitude with guaranteed C layout matching
/// `qasmkit_sim::Complex`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct QkComplexF64 {
    /// Real component.
    pub re: f64,
    /// Imaginary component.
    pub im: f64,
}

/// Single-precision complex amplitude with guaranteed C layout matching
/// `qasmkit_sim::Complex32`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct QkComplexF32 {
    /// Real component.
    pub re: f32,
    /// Imaginary component.
    pub im: f32,
}

// Compile-time layout assertions guaranteeing zero-copy slice soundness between
// `qasmkit_sim::Complex(32)` and `QkComplexF64` / `QkComplexF32`.
const _: () = {
    use std::mem::{align_of, offset_of};

    assert!(size_of::<QkComplexF64>() == size_of::<Complex>());
    assert!(align_of::<QkComplexF64>() == align_of::<Complex>());
    assert!(offset_of!(QkComplexF64, re) == offset_of!(Complex, re));
    assert!(offset_of!(QkComplexF64, im) == offset_of!(Complex, im));

    assert!(size_of::<QkComplexF32>() == size_of::<Complex32>());
    assert!(align_of::<QkComplexF32>() == align_of::<Complex32>());
    assert!(offset_of!(QkComplexF32, re) == offset_of!(Complex32, re));
    assert!(offset_of!(QkComplexF32, im) == offset_of!(Complex32, im));
};

/// Single-qubit Pauli factor `(qubit, pauli)` within a [`QkPauliTerm`].
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QkPauliOp {
    /// Logical qubit index.
    pub qubit: u32,
    /// Single-qubit Pauli operator (`QK_PAULI_*`).
    pub pauli: QkPauli,
}

/// One weighted tensor-product Pauli observable term.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkPauliTerm {
    /// Real scalar coefficient.
    pub coeff: f64,
    /// Pointer to `op_count` Pauli factors (may be `NULL` only when `op_count == 0`).
    pub ops: *const QkPauliOp,
    /// Number of Pauli factors in `ops`.
    pub op_count: usize,
}

/// Positional location of a bindable floating-point literal in pre-inlining IR.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QkParameterSlot {
    /// Slot kind (`QK_PARAM_SLOT_GATE` or `QK_PARAM_SLOT_EXPRESSION`).
    pub kind: QkParameterSlotKind,
    /// Block ID (valid when `kind == QK_PARAM_SLOT_GATE`).
    pub block_id: u32,
    /// Zero-based operation index within the block (valid when `kind == QK_PARAM_SLOT_GATE`).
    pub operation: usize,
    /// Zero-based parameter index within the gate call (valid when `kind == QK_PARAM_SLOT_GATE`).
    pub parameter: usize,
    /// Expression ID (valid when `kind == QK_PARAM_SLOT_EXPRESSION`).
    pub expr_id: u32,
}

/// Explicit `(slot, value)` binding pair for `qk_simulator_compile_bound` and
/// `qk_parameterized_plan_bind_slots`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct QkParameterBinding {
    /// Target parameter slot.
    pub slot: QkParameterSlot,
    /// Finite floating-point value to bind.
    pub value: f64,
}

/// Forward-compatible simulator compilation options (`qk_compile_options_init`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkCompileOptions {
    /// Size of this struct in bytes (`sizeof(QkCompileOptions)`).
    pub struct_size: usize,
    /// Amplitude precision (`QK_PRECISION_DOUBLE` or `QK_PRECISION_SINGLE`).
    pub precision: QkPrecision,
    /// Fuse adjacent compatible gates within straight-line regions (default `false`).
    pub fusion: bool,
    /// Share a deterministic snapshot before first measurement/reset (default `false`).
    pub cache_prefix: bool,
    /// Reuse one reference tableau projection for terminal Clifford measurements (default `false`).
    pub stabilizer_joint: bool,
    /// Renumber only referenced qubits for classical sampling plans (default `false`).
    pub compress_qubits: bool,
    /// Independently sample disconnected static components (default `false`).
    pub split_components: bool,
    /// Maximum lowered instructions (default `1_000_000`).
    pub max_instructions: u64,
    /// Maximum compilation work budget (default `10_000_000`).
    pub max_work: u64,
}

impl OptionsStruct for QkCompileOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        let d = SimCompileOptions::default();
        Self {
            struct_size: size_of::<Self>(),
            precision: precision_to_c(d.precision),
            fusion: d.fusion,
            cache_prefix: d.cache_prefix,
            stabilizer_joint: d.stabilizer_joint,
            compress_qubits: d.compress_qubits,
            split_components: d.split_components,
            max_instructions: d.max_instructions,
            max_work: d.max_work,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible simulator resource limits (`qk_resource_limits_init`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkResourceLimits {
    /// Size of this struct in bytes (`sizeof(QkResourceLimits)`).
    pub struct_size: usize,
    /// Maximum concurrent execution threads, including caller (must be >= 1, default `1`).
    pub max_threads: usize,
    /// Maximum simultaneously live managed bytes (default `512 MiB`).
    pub max_bytes: u64,
    /// Maximum number of sampling shots per call (default `1_000_000`).
    pub max_shots: u64,
    /// Maximum single result size in bytes (default `512 MiB`).
    pub max_output_bytes: u64,
    /// Maximum estimated execution work units (default `1 << 34`).
    pub max_execution_work: u64,
}

impl OptionsStruct for QkResourceLimits {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        let d = SimResourceLimits::default();
        Self {
            struct_size: size_of::<Self>(),
            max_threads: d.max_threads,
            max_bytes: d.max_bytes,
            max_shots: d.max_shots,
            max_output_bytes: d.max_output_bytes,
            max_execution_work: d.max_execution_work,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible per-call sampling options (`qk_run_options_init`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkRunOptions {
    /// Size of this struct in bytes (`sizeof(QkRunOptions)`).
    pub struct_size: usize,
    /// Number of samples to draw (must be >= 1, default `1`).
    pub shots: u64,
    /// Root Philox RNG seed (default `0`).
    pub seed: u64,
    /// Retain one classical bitstring per shot in `memory` (default `false`).
    pub memory: bool,
}

impl OptionsStruct for QkRunOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        let d = SimRunOptions::default();
        Self {
            struct_size: size_of::<Self>(),
            shots: d.shots,
            seed: d.seed,
            memory: d.memory,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Pre-allocation resource cost estimate and effective limits (frozen layout in ABI Major v1).
///
/// Returned unchecked by `qk_simulator_estimate_*`; validate via [`qk_resource_estimate_check`].
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QkResourceEstimate {
    /// Amplitude precision (`QK_PRECISION_*`).
    pub precision: QkPrecision,
    /// Maximum concurrent execution threads, including the caller.
    pub threads: usize,
    /// Additional managed buffers for parallel execution.
    pub worker_bytes: u64,
    /// Shared deterministic trajectory snapshot bytes.
    pub prefix_bytes: u64,
    /// Heap storage of the immutable plan.
    pub plan_bytes: u64,
    /// State buffer bytes.
    pub state_bytes: u64,
    /// Sampling shots (`0` for statevector execution).
    pub shots: u64,
    /// Whether `algorithm` is present.
    pub has_algorithm: bool,
    /// Selected sampling algorithm (`QK_SAMPLING_*`, valid when `has_algorithm == true`).
    pub algorithm: QkSamplingAlgorithm,
    /// Batch size when `has_algorithm && algorithm == QK_SAMPLING_SORTED` (`0` otherwise).
    pub sorted_batch_size: usize,
    /// Mutable classical storage for one trajectory.
    pub classical_bytes: u64,
    /// Measurement table or sorted batch bytes.
    pub measurement_bytes: u64,
    /// Temporary count index bytes.
    pub index_bytes: u64,
    /// Classical register layout bytes.
    pub layout_bytes: u64,
    /// Worst-case count storage bytes.
    pub counts_bytes: u64,
    /// Optional per-shot memory bytes.
    pub memory_bytes: u64,
    /// Combined result output bytes.
    pub output_bytes: u64,
    /// Peak simultaneously live managed bytes.
    pub peak_bytes: u64,
    /// Estimated execution work units.
    pub execution_work: u64,
    /// Effective thread limit.
    pub limit_max_threads: usize,
    /// Effective shots limit.
    pub limit_max_shots: u64,
    /// Effective peak bytes limit.
    pub limit_max_bytes: u64,
    /// Effective output bytes limit.
    pub limit_max_output_bytes: u64,
    /// Effective execution work limit.
    pub limit_max_execution_work: u64,
}

/// Execution and reproducibility metadata for a sampling run (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkSampleMetadata {
    /// Precision of simulated amplitudes (`QK_PRECISION_*`).
    pub precision: QkPrecision,
    /// Execution thread count, including the caller.
    pub threads: usize,
    /// Number of shots requested.
    pub shots: u64,
    /// Root Philox random seed.
    pub seed: u64,
    /// Random stream version identifier (static string).
    pub rng: QkStrView,
    /// Selected sampling algorithm (`QK_SAMPLING_*`).
    pub algorithm: QkSamplingAlgorithm,
    /// Batch size when `algorithm == QK_SAMPLING_SORTED` (`0` otherwise).
    pub sorted_batch_size: usize,
    /// Logical circuit qubit width.
    pub num_qubits: usize,
    /// Largest simulated state width in qubits.
    pub execution_width: usize,
    /// Number of circuit evolutions performed.
    pub evolutions: usize,
}

/// Classical register descriptor in a [`QkSampleResult`] layout (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkClassicalRegisterView {
    /// Variable handle in the input IR.
    pub var_id: u32,
    /// Original register/variable name (borrowed from the `QkSampleResult`).
    pub name: QkStrView,
    /// First bit offset from the least-significant end.
    pub offset: usize,
    /// Number of bits in this register.
    pub width: usize,
}

/// Opaque simulator handle (`Send + Sync`, concurrent read-only calls supported).
pub struct QkSimulator {
    inner: Simulator,
}

/// Opaque immutable compiled execution plan handle (`Send + Sync`).
pub struct QkExecutionPlan {
    inner: ExecutionPlan,
}

/// Opaque mutable parameterized execution plan handle (exclusive access required on `bind` / `sweep`).
pub struct QkParameterizedPlan {
    inner: ParameterizedPlan,
}

/// Opaque immutable classical sampling result handle (`Send + Sync`).
pub struct QkSampleResult {
    inner: SampleResult,
}

/// Opaque double-precision (`f64`) statevector handle.
pub struct QkStatevector {
    inner: Statevector,
}

/// Opaque single-precision (`f32`) statevector handle.
pub struct QkStatevector32 {
    inner: Statevector32,
}

// ============================================================================
// Options initialization & ResourceEstimate check
// ============================================================================

/// Initializes a caller-allocated [`QkCompileOptions`] struct using its `struct_size` prefix.
///
/// # Safety
/// `opts` must be a valid writable pointer to at least `opts->struct_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_compile_options_init(opts: *mut QkCompileOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkResourceLimits`] struct using its `struct_size` prefix.
///
/// # Safety
/// `limits` must be a valid writable pointer to at least `limits->struct_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_resource_limits_init(limits: *mut QkResourceLimits) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(limits) })
}

/// Initializes a caller-allocated [`QkRunOptions`] struct using its `struct_size` prefix.
///
/// # Safety
/// `opts` must be a valid writable pointer to at least `opts->struct_size` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_run_options_init(opts: *mut QkRunOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Validates an unchecked [`QkResourceEstimate`] against its embedded effective limits.
///
/// # Safety
/// `est` must be a valid pointer; `out_err` may be `NULL` or a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_resource_estimate_check(
    est: *const QkResourceEstimate,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if est.is_null() {
                return Err(QasmError::invalid_argument("est must not be NULL"));
            }
            let raw = &*est;
            let core_est = estimate_from_c(raw)?;
            check_resource_estimate(&core_est)
        })
    }
}

// ============================================================================
// Simulator lifecycle & compilation
// ============================================================================

/// Creates a new [`QkSimulator`] with optional compilation options and resource limits.
///
/// # Safety
/// `compile_opts` and `limits` may be `NULL`; `out_sim` must be a valid writable pointer;
/// `out_err` may be `NULL` or a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_new(
    compile_opts: *const QkCompileOptions,
    limits: *const QkResourceLimits,
    out_sim: *mut *mut QkSimulator,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sim);
        ffi_try_with_err(out_err, || {
            if out_sim.is_null() {
                return Err(QasmError::invalid_argument("out_sim must not be NULL"));
            }
            let compile = read_compile_options(compile_opts)?;
            let res_limits = read_resource_limits(limits)?;
            let sim = Simulator::new(compile.as_ref(), res_limits.as_ref())?;
            *out_sim = Box::into_raw(Box::new(QkSimulator { inner: sim }));
            Ok(())
        })
    }
}

/// Frees a [`QkSimulator`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `sim` must be `NULL` or a valid pointer returned by [`qk_simulator_new`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_free(sim: *mut QkSimulator) {
    if sim.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(sim));
    }));
}

/// Compiles a verified [`QkCircuit`] into an immutable [`QkExecutionPlan`].
///
/// # Safety
/// `sim`, `circuit`, and `out_plan` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_compile(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    output_kind: QkOutputKind,
    out_plan: *mut *mut QkExecutionPlan,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_plan);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_plan.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_plan must not be NULL",
                ));
            }
            let kind = output_kind_from_c(output_kind)?;
            let plan = (*sim).inner.compile(&(*circuit).inner, kind)?;
            *out_plan = Box::into_raw(Box::new(QkExecutionPlan { inner: plan }));
            Ok(())
        })
    }
}

/// Compiles a verified [`QkCircuit`] after substituting explicit parameter bindings.
///
/// # Safety
/// `sim`, `circuit`, and `out_plan` must be valid pointers; `bindings` may be `NULL`
/// only when `binding_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_compile_bound(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    output_kind: QkOutputKind,
    bindings: *const QkParameterBinding,
    binding_count: usize,
    out_plan: *mut *mut QkExecutionPlan,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_plan);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_plan.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_plan must not be NULL",
                ));
            }
            let kind = output_kind_from_c(output_kind)?;
            let parsed = read_parameter_bindings(bindings, binding_count)?;
            let plan = (*sim)
                .inner
                .compile_bound(&(*circuit).inner, kind, &parsed)?;
            *out_plan = Box::into_raw(Box::new(QkExecutionPlan { inner: plan }));
            Ok(())
        })
    }
}

// ============================================================================
// ExecutionPlan metadata & lifecycle
// ============================================================================

/// Returns logical qubit width of `plan` (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_num_qubits(plan: *const QkExecutionPlan) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.num_qubits() }
}

/// Returns largest local simulated width of `plan` (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_execution_width(plan: *const QkExecutionPlan) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.execution_width() }
}

/// Returns gate count after decomposition and before fusion (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_gate_count(plan: *const QkExecutionPlan) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.gate_count() }
}

/// Returns emitted kernel count after optional fusion (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_kernel_count(plan: *const QkExecutionPlan) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.kernel_count() }
}

/// Returns largest visible IR table estimate in bytes (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_estimated_ir_bytes(
    plan: *const QkExecutionPlan,
) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.estimated_ir_bytes() }
}

/// Returns total number of gate source spans in `plan` (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkExecutionPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_span_count(plan: *const QkExecutionPlan) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.spans().len() }
}

/// Reads the `idx`-th gate source span in `plan`.
///
/// # Safety
/// `plan` and `out_span` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_span_get(
    plan: *const QkExecutionPlan,
    idx: usize,
    out_span: *mut QkSpan,
) -> QkStatus {
    ffi_try_status(|| {
        if plan.is_null() || out_span.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let spans = unsafe { (*plan).inner.spans() };
        let Some(&sp) = spans.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_span = span_from_core(sp);
        }
        QK_STATUS_OK
    })
}

/// Reads the number of source spans associated with `kernel_idx`.
///
/// # Safety
/// `plan` and `out_count` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_kernel_span_count(
    plan: *const QkExecutionPlan,
    kernel_idx: usize,
    out_count: *mut usize,
) -> QkStatus {
    ffi_try_status(|| {
        if plan.is_null() || out_count.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(spans) = (unsafe { (*plan).inner.kernel_spans(kernel_idx) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_count = spans.len();
        }
        QK_STATUS_OK
    })
}

/// Reads the `span_idx`-th source span of kernel `kernel_idx`.
///
/// # Safety
/// `plan` and `out_span` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_kernel_span_get(
    plan: *const QkExecutionPlan,
    kernel_idx: usize,
    span_idx: usize,
    out_span: *mut QkSpan,
) -> QkStatus {
    ffi_try_status(|| {
        if plan.is_null() || out_span.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(spans) = (unsafe { (*plan).inner.kernel_spans(kernel_idx) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&sp) = spans.get(span_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_span = span_from_core(sp);
        }
        QK_STATUS_OK
    })
}

/// Frees a [`QkExecutionPlan`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer returned by `qk_simulator_compile*`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_execution_plan_free(plan: *mut QkExecutionPlan) {
    if plan.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(plan));
    }));
}

// ============================================================================
// Resource estimation (unchecked; validate via qk_resource_estimate_check)
// ============================================================================

/// Estimates pre-allocation resource costs for a compiled plan (unchecked).
///
/// # Safety
/// `sim`, `plan`, and `out_est` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_estimate_resources(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    out_est: *mut QkResourceEstimate,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_est.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_est must not be NULL",
                ));
            }
            let est = (*sim).inner.estimate_resources(&(*plan).inner)?;
            *out_est = estimate_to_c(&est);
            Ok(())
        })
    }
}

/// Estimates pre-allocation resource costs for sampling a compiled plan (unchecked).
///
/// # Safety
/// `sim`, `plan`, and `out_est` must be valid pointers; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_estimate_run_resources(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    run_opts: *const QkRunOptions,
    out_est: *mut QkResourceEstimate,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_est.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_est must not be NULL",
                ));
            }
            let opts = read_run_options(run_opts)?;
            let est = (*sim).inner.estimate_run_resources(&(*plan).inner, opts)?;
            *out_est = estimate_to_c(&est);
            Ok(())
        })
    }
}

/// Estimates pre-allocation resource costs for Pauli expectation evaluation (unchecked).
///
/// # Safety
/// `sim`, `plan`, and `out_est` must be valid pointers; `terms` may be `NULL` only when
/// `term_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_estimate_expectation_resources(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_est: *mut QkResourceEstimate,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_est.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_est must not be NULL",
                ));
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            let est = (*sim)
                .inner
                .estimate_expectation_resources(&(*plan).inner, &parsed_terms)?;
            *out_est = estimate_to_c(&est);
            Ok(())
        })
    }
}

// ============================================================================
// Statevector evolution (from compiled plan or one-shot from circuit)
// ============================================================================

/// Evolves a compiled double-precision statevector plan.
///
/// # Safety
/// `sim`, `plan`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_evolve(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    out_sv: *mut *mut QkStatevector,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.evolve(&(*plan).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector { inner: sv }));
            Ok(())
        })
    }
}

/// Evolves a compiled single-precision statevector plan.
///
/// # Safety
/// `sim`, `plan`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_evolve_single(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    out_sv: *mut *mut QkStatevector32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.evolve_single(&(*plan).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector32 { inner: sv }));
            Ok(())
        })
    }
}

/// Compiles and evolves a circuit in double precision in one call.
///
/// # Safety
/// `sim`, `circuit`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_statevector(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    out_sv: *mut *mut QkStatevector,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.statevector(&(*circuit).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector { inner: sv }));
            Ok(())
        })
    }
}

/// Compiles and evolves a circuit in single precision in one call.
///
/// # Safety
/// `sim`, `circuit`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_statevector32(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    out_sv: *mut *mut QkStatevector32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.statevector32(&(*circuit).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector32 { inner: sv }));
            Ok(())
        })
    }
}

// ============================================================================
// Sampling & Pauli expectation
// ============================================================================

/// Samples a compiled [`QkExecutionPlan`].
///
/// # Safety
/// `sim`, `plan`, and `out_result` must be valid pointers; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_run(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    run_opts: *const QkRunOptions,
    out_result: *mut *mut QkSampleResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_result.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_result must not be NULL",
                ));
            }
            let opts = read_run_options(run_opts)?;
            let res = (*sim).inner.run(&(*plan).inner, opts)?;
            *out_result = Box::into_raw(Box::new(QkSampleResult { inner: res }));
            Ok(())
        })
    }
}

/// Compiles and samples a [`QkCircuit`] using `auto`, `statevector`, or `stabilizer`.
///
/// # Safety
/// `sim`, `circuit`, and `out_result` must be valid pointers; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_sample(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    run_opts: *const QkRunOptions,
    algorithm_req: QkSampleAlgorithmRequest,
    out_result: *mut *mut QkSampleResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_result.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_result must not be NULL",
                ));
            }
            let opts = read_run_options(run_opts)?;
            let req = sample_algo_req_from_c(algorithm_req)?;
            let res = (*sim).inner.sample(&(*circuit).inner, opts, req)?;
            *out_result = Box::into_raw(Box::new(QkSampleResult { inner: res }));
            Ok(())
        })
    }
}

/// Evaluates the Pauli expectation value `<psi|H|psi>` of a compiled statevector plan.
///
/// # Safety
/// `sim`, `plan`, and `out_value` must be valid pointers; `terms` may be `NULL` only when
/// `term_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_expectation(
    sim: *const QkSimulator,
    plan: *const QkExecutionPlan,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_value: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_value.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_value must not be NULL",
                ));
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            let val = (*sim).inner.expectation(&(*plan).inner, &parsed_terms)?;
            *out_value = val;
            Ok(())
        })
    }
}

/// Evaluates the same Pauli observable across multiple compiled statevector plans.
///
/// Writes `plan_count` values into `out_values`. If `out_len < plan_count`, returns
/// `QK_STATUS_BUFFER_TOO_SMALL` without writing to `out_values`.
///
/// # Safety
/// `sim` must be valid; `plans` may be `NULL` only when `plan_count == 0`;
/// `terms` may be `NULL` only when `term_count == 0`; `out_values` may be `NULL` only when
/// `out_len == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_expectation_batch(
    sim: *const QkSimulator,
    plans: *const *const QkExecutionPlan,
    plan_count: usize,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_values: *mut f64,
    out_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() {
                return Err(QasmError::invalid_argument("sim must not be NULL"));
            }
            if plan_count > 0 && plans.is_null() {
                return Err(QasmError::invalid_argument(
                    "plans must not be NULL when plan_count > 0",
                ));
            }
            if out_len < plan_count {
                return Err(QasmError::buffer_too_small(format!(
                    "out_values capacity {out_len} is smaller than plan_count {plan_count}"
                )));
            }
            if plan_count > 0 && out_values.is_null() {
                return Err(QasmError::invalid_argument(
                    "out_values must not be NULL when plan_count > 0",
                ));
            }
            let mut plan_refs = Vec::new();
            plan_refs
                .try_reserve_exact(plan_count)
                .map_err(|_| QasmError::budget("cannot allocate plan reference buffer"))?;
            if plan_count > 0 {
                let raw_plans = std::slice::from_raw_parts(plans, plan_count);
                for (i, &p) in raw_plans.iter().enumerate() {
                    if p.is_null() {
                        return Err(QasmError::invalid_argument(format!(
                            "plans[{i}] must not be NULL"
                        )));
                    }
                    plan_refs.push(&(*p).inner);
                }
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            let values = (*sim).inner.expectation_batch(&plan_refs, &parsed_terms)?;
            if !values.is_empty() {
                let dst = std::slice::from_raw_parts_mut(out_values, plan_count);
                dst.copy_from_slice(&values);
            }
            Ok(())
        })
    }
}

// ============================================================================
// ParameterizedPlan & parameter sweeps
// ============================================================================

/// Compiles a static standard-gate circuit into a reusable [`QkParameterizedPlan`].
///
/// # Safety
/// `sim`, `circuit`, and `out_plan` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_compile_parameterized(
    sim: *const QkSimulator,
    circuit: *const QkCircuit,
    output_kind: QkOutputKind,
    out_plan: *mut *mut QkParameterizedPlan,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_plan);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || circuit.is_null() || out_plan.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, circuit, and out_plan must not be NULL",
                ));
            }
            let kind = output_kind_from_c(output_kind)?;
            let plan = (*sim)
                .inner
                .compile_parameterized(&(*circuit).inner, kind)?;
            *out_plan = Box::into_raw(Box::new(QkParameterizedPlan { inner: plan }));
            Ok(())
        })
    }
}

/// Returns logical qubit width of `plan` (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkParameterizedPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_num_qubits(
    plan: *const QkParameterizedPlan,
) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.num_qubits() }
}

/// Returns largest local simulated width of `plan` (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkParameterizedPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_execution_width(
    plan: *const QkParameterizedPlan,
) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.execution_width() }
}

/// Returns the number of discovered bindable parameter slots (`0` if `plan == NULL`).
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer to a [`QkParameterizedPlan`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_num_parameters(
    plan: *const QkParameterizedPlan,
) -> usize {
    if plan.is_null() {
        return 0;
    }
    unsafe { (*plan).inner.num_parameters() }
}

/// Reads the `idx`-th discovered parameter slot of `plan`.
///
/// # Safety
/// `plan` and `out_slot` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_parameter_get(
    plan: *const QkParameterizedPlan,
    idx: usize,
    out_slot: *mut QkParameterSlot,
) -> QkStatus {
    ffi_try_status(|| {
        if plan.is_null() || out_slot.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(slot) = (unsafe { (*plan).inner.parameter_slot(idx) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_slot = parameter_slot_to_c(slot);
        }
        QK_STATUS_OK
    })
}

/// Updates all discovered parameter slots of `plan` in place by position.
///
/// Requires exclusive mutable access to `plan`.
///
/// # Safety
/// `plan` must be a valid mutable pointer; `values` may be `NULL` only when `len == 0`;
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_bind(
    plan: *mut QkParameterizedPlan,
    values: *const f64,
    len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if plan.is_null() {
                return Err(QasmError::invalid_argument("plan must not be NULL"));
            }
            if len > 0 && values.is_null() {
                return Err(QasmError::invalid_argument(
                    "values must not be NULL when len > 0",
                ));
            }
            let slice = if len == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(values, len)
            };
            (*plan).inner.bind(slice)
        })
    }
}

/// Updates explicitly addressed parameter slots of `plan` in place.
///
/// Omitted slots revert to their original IR literal values. Requires exclusive mutable
/// access to `plan`.
///
/// # Safety
/// `plan` must be a valid mutable pointer; `bindings` may be `NULL` only when `len == 0`;
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_bind_slots(
    plan: *mut QkParameterizedPlan,
    bindings: *const QkParameterBinding,
    len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if plan.is_null() {
                return Err(QasmError::invalid_argument("plan must not be NULL"));
            }
            let parsed = read_parameter_bindings(bindings, len)?;
            (*plan).inner.bind_slots(&parsed)
        })
    }
}

/// Evolves a [`QkParameterizedPlan`] in double precision using its currently bound parameters.
///
/// # Safety
/// `sim`, `plan`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_evolve_parameterized(
    sim: *const QkSimulator,
    plan: *const QkParameterizedPlan,
    out_sv: *mut *mut QkStatevector,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.evolve_parameterized(&(*plan).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector { inner: sv }));
            Ok(())
        })
    }
}

/// Evolves a [`QkParameterizedPlan`] in single precision using its currently bound parameters.
///
/// # Safety
/// `sim`, `plan`, and `out_sv` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_evolve_single_parameterized(
    sim: *const QkSimulator,
    plan: *const QkParameterizedPlan,
    out_sv: *mut *mut QkStatevector32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_sv.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_sv must not be NULL",
                ));
            }
            let sv = (*sim).inner.evolve_single_parameterized(&(*plan).inner)?;
            *out_sv = Box::into_raw(Box::new(QkStatevector32 { inner: sv }));
            Ok(())
        })
    }
}

/// Samples a [`QkParameterizedPlan`] using its currently bound parameters.
///
/// # Safety
/// `sim`, `plan`, and `out_result` must be valid pointers; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_run_parameterized(
    sim: *const QkSimulator,
    plan: *const QkParameterizedPlan,
    run_opts: *const QkRunOptions,
    out_result: *mut *mut QkSampleResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_result.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_result must not be NULL",
                ));
            }
            let opts = read_run_options(run_opts)?;
            let res = (*sim).inner.run_parameterized(&(*plan).inner, opts)?;
            *out_result = Box::into_raw(Box::new(QkSampleResult { inner: res }));
            Ok(())
        })
    }
}

/// Evaluates `<psi|H|psi>` on a [`QkParameterizedPlan`] using its currently bound parameters.
///
/// # Safety
/// `sim`, `plan`, and `out_value` must be valid pointers; `terms` may be `NULL` only when
/// `term_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_expectation_parameterized(
    sim: *const QkSimulator,
    plan: *const QkParameterizedPlan,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_value: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() || out_value.is_null() {
                return Err(QasmError::invalid_argument(
                    "sim, plan, and out_value must not be NULL",
                ));
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            let val = (*sim)
                .inner
                .expectation_parameterized(&(*plan).inner, &parsed_terms)?;
            *out_value = val;
            Ok(())
        })
    }
}

/// Sweeps a flattened row-major matrix of parameter sets and evaluates `<psi|H|psi>` for each.
///
/// Requires exclusive mutable access to `plan` because it binds each point in place.
/// If `out_len < num_sets`, returns `QK_STATUS_BUFFER_TOO_SMALL` without writing to `out_values`.
///
/// # Safety
/// `sim` must be valid; `plan` must be a valid mutable pointer; `flat_params` may be `NULL`
/// only when `flat_len == 0`; `terms` may be `NULL` only when `term_count == 0`;
/// `out_values` may be `NULL` only when `out_len == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_simulator_sweep_expectation(
    sim: *const QkSimulator,
    plan: *mut QkParameterizedPlan,
    flat_params: *const f64,
    flat_len: usize,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_values: *mut f64,
    out_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sim.is_null() || plan.is_null() {
                return Err(QasmError::invalid_argument("sim and plan must not be NULL"));
            }
            if flat_len > 0 && flat_params.is_null() {
                return Err(QasmError::invalid_argument(
                    "flat_params must not be NULL when flat_len > 0",
                ));
            }
            let n_params = (*plan).inner.num_parameters();
            let num_sets = if n_params == 0 {
                if flat_len == 0 {
                    0
                } else {
                    return Err(QasmError::invalid_argument(
                        "circuit has 0 parameter slots, cannot sweep non-empty flat_params",
                    ));
                }
            } else {
                if !flat_len.is_multiple_of(n_params) {
                    return Err(QasmError::invalid_argument(format!(
                        "flat_len {flat_len} is not a multiple of num_parameters ({n_params})"
                    )));
                }
                flat_len / n_params
            };
            if out_len < num_sets {
                return Err(QasmError::buffer_too_small(format!(
                    "out_values capacity {out_len} is smaller than required num_sets {num_sets}"
                )));
            }
            if num_sets > 0 && out_values.is_null() {
                return Err(QasmError::invalid_argument(
                    "out_values must not be NULL when num_sets > 0",
                ));
            }
            let flat_slice = if flat_len == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(flat_params, flat_len)
            };
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            let values =
                (*sim)
                    .inner
                    .sweep_expectation(&mut (*plan).inner, flat_slice, &parsed_terms)?;
            if !values.is_empty() {
                let dst = std::slice::from_raw_parts_mut(out_values, num_sets);
                dst.copy_from_slice(&values);
            }
            Ok(())
        })
    }
}

/// Frees a [`QkParameterizedPlan`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `plan` must be `NULL` or a valid pointer returned by [`qk_simulator_compile_parameterized`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_parameterized_plan_free(plan: *mut QkParameterizedPlan) {
    if plan.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(plan));
    }));
}

// ============================================================================
// SampleResult full readback
// ============================================================================

/// Reads execution and reproducibility metadata from `res`.
///
/// # Safety
/// `res` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_metadata(
    res: *const QkSampleResult,
    out: *mut QkSampleMetadata,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let m = unsafe { &(*res).inner.inner().metadata };
        let (alg_tag, sorted_batch_size) = sampling_algorithm_to_parts(m.algorithm);
        unsafe {
            *out = QkSampleMetadata {
                precision: precision_to_c(m.precision.into()),
                threads: m.threads,
                shots: m.shots,
                seed: m.seed,
                rng: QkStrView::from_str(m.rng),
                algorithm: alg_tag,
                sorted_batch_size,
                num_qubits: m.num_qubits,
                execution_width: m.execution_width,
                evolutions: m.evolutions,
            };
        }
        QK_STATUS_OK
    })
}

/// Returns the total shots accumulated across all counts (`0` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkSampleResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_total_shots(res: *const QkSampleResult) -> u64 {
    if res.is_null() {
        return 0;
    }
    unsafe { (*res).inner.inner().total_shots() }
}

/// Returns the number of classical registers in `res`'s layout (`0` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkSampleResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_layout_count(res: *const QkSampleResult) -> usize {
    if res.is_null() {
        return 0;
    }
    unsafe { (*res).inner.inner().layout.len() }
}

/// Reads the `idx`-th classical register descriptor in `res`.
///
/// # Safety
/// `res` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_layout_get(
    res: *const QkSampleResult,
    idx: usize,
    out: *mut QkClassicalRegisterView,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let layout = unsafe { &(*res).inner.inner().layout };
        let Some(reg) = layout.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkClassicalRegisterView {
                var_id: reg.var.index() as u32,
                name: QkStrView::from_str(&reg.name),
                offset: reg.offset,
                width: reg.width,
            };
        }
        QK_STATUS_OK
    })
}

/// Returns the number of unique bitstring outcomes in `res` (`0` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkSampleResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_counts_len(res: *const QkSampleResult) -> usize {
    if res.is_null() {
        return 0;
    }
    unsafe { (*res).inner.inner().counts.len() }
}

/// Borrows the `idx`-th count entry's little-endian `u64` words, bit width, and multiplicity.
///
/// The returned `out_words` pointer is borrowed from `res` and stays valid until
/// [`qk_sample_result_free`]. When `bit_width == 0`, `*out_words` is `NULL` and
/// `*out_word_len` is `0`.
///
/// # Safety
/// `res`, `out_words`, `out_word_len`, `out_bit_width`, and `out_count` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_counts_get(
    res: *const QkSampleResult,
    idx: usize,
    out_words: *mut *const u64,
    out_word_len: *mut usize,
    out_bit_width: *mut usize,
    out_count: *mut u64,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null()
            || out_words.is_null()
            || out_word_len.is_null()
            || out_bit_width.is_null()
            || out_count.is_null()
        {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let counts = unsafe { &(*res).inner.inner().counts };
        let Some((bits, count)) = counts.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let words = bits.words();
        unsafe {
            *out_words = if words.is_empty() {
                ptr::null()
            } else {
                words.as_ptr()
            };
            *out_word_len = words.len();
            *out_bit_width = bits.width();
            *out_count = *count;
        }
        QK_STATUS_OK
    })
}

/// Formats the `idx`-th count entry's bitstring in MSB-first binary (`"0101..."`).
///
/// # Safety
/// `res` and `out_str` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_counts_format_bitstring(
    res: *const QkSampleResult,
    idx: usize,
    out_str: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_str);
        ffi_try_with_err(out_err, || {
            if res.is_null() || out_str.is_null() {
                return Err(QasmError::invalid_argument(
                    "res and out_str must not be NULL",
                ));
            }
            let counts = &(*res).inner.inner().counts;
            let Some((bits, _)) = counts.get(idx) else {
                return Err(QasmError::invalid_argument("counts index out of range"));
            };
            *out_str = QkString::from_string(bits.to_string());
            Ok(())
        })
    }
}

/// Returns whether per-shot `memory` outcomes were retained (`false` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkSampleResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_has_memory(res: *const QkSampleResult) -> bool {
    if res.is_null() {
        return false;
    }
    unsafe { (*res).inner.inner().memory.is_some() }
}

/// Returns the number of per-shot outcomes in `memory` (`0` if `res == NULL` or no memory).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkSampleResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_memory_len(res: *const QkSampleResult) -> usize {
    if res.is_null() {
        return 0;
    }
    unsafe { (*res).inner.inner().memory.as_ref().map_or(0, Vec::len) }
}

/// Borrows the `shot_idx`-th per-shot bitstring's little-endian `u64` words and bit width.
///
/// # Safety
/// `res`, `out_words`, `out_word_len`, and `out_bit_width` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_memory_get(
    res: *const QkSampleResult,
    shot_idx: usize,
    out_words: *mut *const u64,
    out_word_len: *mut usize,
    out_bit_width: *mut usize,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() || out_words.is_null() || out_word_len.is_null() || out_bit_width.is_null()
        {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(memory) = (unsafe { (*res).inner.inner().memory.as_ref() }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(bits) = memory.get(shot_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let words = bits.words();
        unsafe {
            *out_words = if words.is_empty() {
                ptr::null()
            } else {
                words.as_ptr()
            };
            *out_word_len = words.len();
            *out_bit_width = bits.width();
        }
        QK_STATUS_OK
    })
}

/// Formats the `shot_idx`-th per-shot bitstring in MSB-first binary (`"0101..."`).
///
/// # Safety
/// `res` and `out_str` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_memory_format_bitstring(
    res: *const QkSampleResult,
    shot_idx: usize,
    out_str: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_str);
        ffi_try_with_err(out_err, || {
            if res.is_null() || out_str.is_null() {
                return Err(QasmError::invalid_argument(
                    "res and out_str must not be NULL",
                ));
            }
            let Some(memory) = (*res).inner.inner().memory.as_ref() else {
                return Err(QasmError::invalid_argument(
                    "sample result does not contain per-shot memory",
                ));
            };
            let Some(bits) = memory.get(shot_idx) else {
                return Err(QasmError::invalid_argument("memory index out of range"));
            };
            *out_str = QkString::from_string(bits.to_string());
            Ok(())
        })
    }
}

/// Frees a [`QkSampleResult`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `res` must be `NULL` or a valid pointer returned by a sampling API.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_sample_result_free(res: *mut QkSampleResult) {
    if res.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(res));
    }));
}

// ============================================================================
// Direct Statevector (f64) API
// ============================================================================

/// Allocates the `|0...0>` double-precision statevector for `num_qubits`.
///
/// # Safety
/// `limits` and `out_err` may be `NULL`; `out_sv` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_zero(
    num_qubits: u32,
    limits: *const QkResourceLimits,
    out_sv: *mut *mut QkStatevector,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if out_sv.is_null() {
                return Err(QasmError::invalid_argument("out_sv must not be NULL"));
            }
            let res_limits = read_resource_limits(limits)?;
            let sv = Statevector::zero(num_qubits, res_limits.as_ref())?;
            *out_sv = Box::into_raw(Box::new(QkStatevector { inner: sv }));
            Ok(())
        })
    }
}

/// Constructs a double-precision statevector from normalized amplitudes.
///
/// # Safety
/// `amplitudes` must point to `len` valid [`QkComplexF64`] elements; `limits` and `out_err`
/// may be `NULL`; `out_sv` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_from_amplitudes(
    amplitudes: *const QkComplexF64,
    len: usize,
    limits: *const QkResourceLimits,
    out_sv: *mut *mut QkStatevector,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if out_sv.is_null() {
                return Err(QasmError::invalid_argument("out_sv must not be NULL"));
            }
            if len == 0 || amplitudes.is_null() {
                return Err(QasmError::invalid_argument(
                    "amplitudes must be non-NULL with nonzero power-of-two length",
                ));
            }
            let res_limits = read_resource_limits(limits)?;
            // Soundness: compile-time assertions verify identical size, alignment, and field offsets.
            let slice = std::slice::from_raw_parts(amplitudes.cast::<Complex>(), len);
            let sv = Statevector::from_amplitudes(slice, res_limits.as_ref())?;
            *out_sv = Box::into_raw(Box::new(QkStatevector { inner: sv }));
            Ok(())
        })
    }
}

/// Returns the number of qubits in `sv` (`0` if `sv == NULL`).
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer to a [`QkStatevector`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_num_qubits(sv: *const QkStatevector) -> u32 {
    if sv.is_null() {
        return 0;
    }
    unsafe { (*sv).inner.num_qubits() }
}

/// Returns the number of amplitudes (`2^num_qubits`) in `sv` (`0` if `sv == NULL`).
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer to a [`QkStatevector`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_len(sv: *const QkStatevector) -> usize {
    if sv.is_null() {
        return 0;
    }
    unsafe { (*sv).inner.len() }
}

/// Applies a canonical standard gate in place on `sv`.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `params` may be `NULL` only when `param_count == 0`;
/// `qubits` may be `NULL` only when `qubit_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_apply(
    sv: *mut QkStatevector,
    gate: QkStandardGate,
    params: *const f64,
    param_count: usize,
    qubits: *const u32,
    qubit_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() {
                return Err(QasmError::invalid_argument("sv must not be NULL"));
            }
            if param_count > 0 && params.is_null() {
                return Err(QasmError::invalid_argument(
                    "params must not be NULL when param_count > 0",
                ));
            }
            if qubit_count > 0 && qubits.is_null() {
                return Err(QasmError::invalid_argument(
                    "qubits must not be NULL when qubit_count > 0",
                ));
            }
            let std_gate = standard_gate_to_core(gate)?;
            let param_slice = if param_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(params, param_count)
            };
            let qubit_slice = if qubit_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(qubits, qubit_count)
            };
            (*sv).inner.apply(std_gate, param_slice, qubit_slice)
        })
    }
}

/// Measures `qubit` in the computational basis and collapses `sv` in place.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `out_bit` must be a valid writable pointer;
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_measure(
    sv: *mut QkStatevector,
    qubit: u32,
    threshold: f64,
    out_bit: *mut bool,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_bit.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_bit must not be NULL",
                ));
            }
            let bit = (*sv).inner.measure(qubit, threshold)?;
            *out_bit = bit;
            Ok(())
        })
    }
}

/// Measures and resets `qubit` to `|0>` in place on `sv`.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_reset(
    sv: *mut QkStatevector,
    qubit: u32,
    threshold: f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() {
                return Err(QasmError::invalid_argument("sv must not be NULL"));
            }
            (*sv).inner.reset(qubit, threshold)
        })
    }
}

/// Samples computational-basis outcomes of `qubits` without mutating `sv`.
///
/// # Safety
/// `sv` and `out_result` must be valid pointers; `qubits` may be `NULL` only when
/// `qubit_count == 0`; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_sample(
    sv: *const QkStatevector,
    qubits: *const u32,
    qubit_count: usize,
    run_opts: *const QkRunOptions,
    out_result: *mut *mut QkSampleResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_result.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_result must not be NULL",
                ));
            }
            if qubit_count > 0 && qubits.is_null() {
                return Err(QasmError::invalid_argument(
                    "qubits must not be NULL when qubit_count > 0",
                ));
            }
            let qubit_slice = if qubit_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(qubits, qubit_count)
            };
            let opts = read_run_options(run_opts)?;
            let res = (*sv).inner.sample(qubit_slice, opts)?;
            *out_result = Box::into_raw(Box::new(QkSampleResult { inner: res }));
            Ok(())
        })
    }
}

/// Returns the computational-basis probability at `basis_index`.
///
/// # Safety
/// `sv` and `out_prob` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_probability(
    sv: *const QkStatevector,
    basis_index: u64,
    out_prob: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_prob.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_prob must not be NULL",
                ));
            }
            *out_prob = (*sv).inner.probability(basis_index)?;
            Ok(())
        })
    }
}

/// Copies all computational-basis probabilities into caller-owned `out_buf`.
///
/// If `buf_len < qk_statevector_len(sv)`, returns `QK_STATUS_BUFFER_TOO_SMALL`
/// without writing to `out_buf`.
///
/// # Safety
/// `sv` and `out_buf` must be valid pointers (`out_buf` writable for `buf_len` doubles);
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_copy_probabilities(
    sv: *const QkStatevector,
    out_buf: *mut f64,
    buf_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_buf.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_buf must not be NULL",
                ));
            }
            let len = (*sv).inner.len();
            if buf_len < len {
                return Err(QasmError::buffer_too_small(format!(
                    "out_buf length {buf_len} is smaller than statevector length {len}"
                )));
            }
            let probs = (*sv).inner.probabilities()?;
            let dst = std::slice::from_raw_parts_mut(out_buf, len);
            dst.copy_from_slice(&probs);
            Ok(())
        })
    }
}

/// Copies all double-precision amplitudes into caller-owned `out_buf`.
///
/// If `buf_len < qk_statevector_len(sv)`, returns `QK_STATUS_BUFFER_TOO_SMALL`
/// without writing to `out_buf`.
///
/// # Safety
/// `sv` and `out_buf` must be valid pointers (`out_buf` writable for `buf_len` elements);
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_copy_amplitudes(
    sv: *const QkStatevector,
    out_buf: *mut QkComplexF64,
    buf_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_buf.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_buf must not be NULL",
                ));
            }
            let amps = (*sv).inner.amplitudes();
            if buf_len < amps.len() {
                return Err(QasmError::buffer_too_small(format!(
                    "out_buf length {buf_len} is smaller than statevector length {}",
                    amps.len()
                )));
            }
            let dst = std::slice::from_raw_parts_mut(out_buf, amps.len());
            for (slot, z) in dst.iter_mut().zip(amps.iter()) {
                *slot = QkComplexF64 { re: z.re, im: z.im };
            }
            Ok(())
        })
    }
}

/// Returns a zero-copy read-only view of the double-precision amplitudes in `sv`.
///
/// The returned pointer is borrowed from `sv` and remains valid until `sv` is
/// mutated (`apply`, `measure`, `reset`) or freed (`qk_statevector_free`).
///
/// # Safety
/// `sv`, `out_ptr`, and `out_len` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_amplitudes_view(
    sv: *const QkStatevector,
    out_ptr: *mut *const QkComplexF64,
    out_len: *mut usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = ptr::null();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_ptr.is_null() || out_len.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv, out_ptr, and out_len must not be NULL",
                ));
            }
            let amps = (*sv).inner.amplitudes();
            // Soundness: compile-time assertions verify identical size, alignment, and field offsets.
            *out_ptr = amps.as_ptr().cast::<QkComplexF64>();
            *out_len = amps.len();
            Ok(())
        })
    }
}

/// Evaluates `<psi|H|psi>` directly on `sv`.
///
/// # Safety
/// `sv` and `out_value` must be valid pointers; `terms` may be `NULL` only when
/// `term_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_expectation(
    sv: *const QkStatevector,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_value: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_value.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_value must not be NULL",
                ));
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            *out_value = (*sv).inner.expectation(&parsed_terms)?;
            Ok(())
        })
    }
}

/// Frees a [`QkStatevector`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer returned by a `QkStatevector` constructor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector_free(sv: *mut QkStatevector) {
    if sv.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(sv));
    }));
}

// ============================================================================
// Direct Statevector32 (f32) API (symmetric with QkStatevector)
// ============================================================================

/// Allocates the `|0...0>` single-precision statevector for `num_qubits`.
///
/// # Safety
/// `limits` and `out_err` may be `NULL`; `out_sv` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_zero(
    num_qubits: u32,
    limits: *const QkResourceLimits,
    out_sv: *mut *mut QkStatevector32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if out_sv.is_null() {
                return Err(QasmError::invalid_argument("out_sv must not be NULL"));
            }
            let res_limits = read_resource_limits(limits)?;
            let sv = Statevector32::zero(num_qubits, res_limits.as_ref())?;
            *out_sv = Box::into_raw(Box::new(QkStatevector32 { inner: sv }));
            Ok(())
        })
    }
}

/// Constructs a single-precision statevector from normalized amplitudes.
///
/// # Safety
/// `amplitudes` must point to `len` valid [`QkComplexF32`] elements; `limits` and `out_err`
/// may be `NULL`; `out_sv` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_from_amplitudes(
    amplitudes: *const QkComplexF32,
    len: usize,
    limits: *const QkResourceLimits,
    out_sv: *mut *mut QkStatevector32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_sv);
        ffi_try_with_err(out_err, || {
            if out_sv.is_null() {
                return Err(QasmError::invalid_argument("out_sv must not be NULL"));
            }
            if len == 0 || amplitudes.is_null() {
                return Err(QasmError::invalid_argument(
                    "amplitudes must be non-NULL with nonzero power-of-two length",
                ));
            }
            let res_limits = read_resource_limits(limits)?;
            // Soundness: compile-time assertions verify identical size, alignment, and field offsets.
            let slice = std::slice::from_raw_parts(amplitudes.cast::<Complex32>(), len);
            let sv = Statevector32::from_amplitudes(slice, res_limits.as_ref())?;
            *out_sv = Box::into_raw(Box::new(QkStatevector32 { inner: sv }));
            Ok(())
        })
    }
}

/// Returns the number of qubits in `sv` (`0` if `sv == NULL`).
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer to a [`QkStatevector32`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_num_qubits(sv: *const QkStatevector32) -> u32 {
    if sv.is_null() {
        return 0;
    }
    unsafe { (*sv).inner.num_qubits() }
}

/// Returns the number of amplitudes (`2^num_qubits`) in `sv` (`0` if `sv == NULL`).
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer to a [`QkStatevector32`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_len(sv: *const QkStatevector32) -> usize {
    if sv.is_null() {
        return 0;
    }
    unsafe { (*sv).inner.len() }
}

/// Applies a canonical standard gate in place on `sv`.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `params` may be `NULL` only when `param_count == 0`;
/// `qubits` may be `NULL` only when `qubit_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_apply(
    sv: *mut QkStatevector32,
    gate: QkStandardGate,
    params: *const f64,
    param_count: usize,
    qubits: *const u32,
    qubit_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() {
                return Err(QasmError::invalid_argument("sv must not be NULL"));
            }
            if param_count > 0 && params.is_null() {
                return Err(QasmError::invalid_argument(
                    "params must not be NULL when param_count > 0",
                ));
            }
            if qubit_count > 0 && qubits.is_null() {
                return Err(QasmError::invalid_argument(
                    "qubits must not be NULL when qubit_count > 0",
                ));
            }
            let std_gate = standard_gate_to_core(gate)?;
            let param_slice = if param_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(params, param_count)
            };
            let qubit_slice = if qubit_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(qubits, qubit_count)
            };
            (*sv).inner.apply(std_gate, param_slice, qubit_slice)
        })
    }
}

/// Measures `qubit` in the computational basis and collapses `sv` in place.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `out_bit` must be a valid writable pointer;
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_measure(
    sv: *mut QkStatevector32,
    qubit: u32,
    threshold: f64,
    out_bit: *mut bool,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_bit.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_bit must not be NULL",
                ));
            }
            let bit = (*sv).inner.measure(qubit, threshold)?;
            *out_bit = bit;
            Ok(())
        })
    }
}

/// Measures and resets `qubit` to `|0>` in place on `sv`.
///
/// # Safety
/// `sv` must be a valid mutable pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_reset(
    sv: *mut QkStatevector32,
    qubit: u32,
    threshold: f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() {
                return Err(QasmError::invalid_argument("sv must not be NULL"));
            }
            (*sv).inner.reset(qubit, threshold)
        })
    }
}

/// Samples computational-basis outcomes of `qubits` without mutating `sv`.
///
/// # Safety
/// `sv` and `out_result` must be valid pointers; `qubits` may be `NULL` only when
/// `qubit_count == 0`; `run_opts` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_sample(
    sv: *const QkStatevector32,
    qubits: *const u32,
    qubit_count: usize,
    run_opts: *const QkRunOptions,
    out_result: *mut *mut QkSampleResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_result.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_result must not be NULL",
                ));
            }
            if qubit_count > 0 && qubits.is_null() {
                return Err(QasmError::invalid_argument(
                    "qubits must not be NULL when qubit_count > 0",
                ));
            }
            let qubit_slice = if qubit_count == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(qubits, qubit_count)
            };
            let opts = read_run_options(run_opts)?;
            let res = (*sv).inner.sample(qubit_slice, opts)?;
            *out_result = Box::into_raw(Box::new(QkSampleResult { inner: res }));
            Ok(())
        })
    }
}

/// Returns the computational-basis probability at `basis_index`.
///
/// # Safety
/// `sv` and `out_prob` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_probability(
    sv: *const QkStatevector32,
    basis_index: u64,
    out_prob: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_prob.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_prob must not be NULL",
                ));
            }
            *out_prob = (*sv).inner.probability(basis_index)?;
            Ok(())
        })
    }
}

/// Copies all computational-basis probabilities into caller-owned `out_buf`.
///
/// If `buf_len < qk_statevector32_len(sv)`, returns `QK_STATUS_BUFFER_TOO_SMALL`
/// without writing to `out_buf`.
///
/// # Safety
/// `sv` and `out_buf` must be valid pointers (`out_buf` writable for `buf_len` doubles);
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_copy_probabilities(
    sv: *const QkStatevector32,
    out_buf: *mut f64,
    buf_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_buf.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_buf must not be NULL",
                ));
            }
            let len = (*sv).inner.len();
            if buf_len < len {
                return Err(QasmError::buffer_too_small(format!(
                    "out_buf length {buf_len} is smaller than statevector32 length {len}"
                )));
            }
            let probs = (*sv).inner.probabilities()?;
            let dst = std::slice::from_raw_parts_mut(out_buf, len);
            dst.copy_from_slice(&probs);
            Ok(())
        })
    }
}

/// Copies all single-precision amplitudes into caller-owned `out_buf`.
///
/// If `buf_len < qk_statevector32_len(sv)`, returns `QK_STATUS_BUFFER_TOO_SMALL`
/// without writing to `out_buf`.
///
/// # Safety
/// `sv` and `out_buf` must be valid pointers (`out_buf` writable for `buf_len` elements);
/// `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_copy_amplitudes(
    sv: *const QkStatevector32,
    out_buf: *mut QkComplexF32,
    buf_len: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_buf.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_buf must not be NULL",
                ));
            }
            let amps = (*sv).inner.amplitudes();
            if buf_len < amps.len() {
                return Err(QasmError::buffer_too_small(format!(
                    "out_buf length {buf_len} is smaller than statevector32 length {}",
                    amps.len()
                )));
            }
            let dst = std::slice::from_raw_parts_mut(out_buf, amps.len());
            for (slot, z) in dst.iter_mut().zip(amps.iter()) {
                *slot = QkComplexF32 { re: z.re, im: z.im };
            }
            Ok(())
        })
    }
}

/// Returns a zero-copy read-only view of the single-precision amplitudes in `sv`.
///
/// The returned pointer is borrowed from `sv` and remains valid until `sv` is
/// mutated (`apply`, `measure`, `reset`) or freed (`qk_statevector32_free`).
///
/// # Safety
/// `sv`, `out_ptr`, and `out_len` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_amplitudes_view(
    sv: *const QkStatevector32,
    out_ptr: *mut *const QkComplexF32,
    out_len: *mut usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        if !out_ptr.is_null() {
            *out_ptr = ptr::null();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_ptr.is_null() || out_len.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv, out_ptr, and out_len must not be NULL",
                ));
            }
            let amps = (*sv).inner.amplitudes();
            // Soundness: compile-time assertions verify identical size, alignment, and field offsets.
            *out_ptr = amps.as_ptr().cast::<QkComplexF32>();
            *out_len = amps.len();
            Ok(())
        })
    }
}

/// Evaluates `<psi|H|psi>` directly on `sv`.
///
/// # Safety
/// `sv` and `out_value` must be valid pointers; `terms` may be `NULL` only when
/// `term_count == 0`; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_expectation(
    sv: *const QkStatevector32,
    terms: *const QkPauliTerm,
    term_count: usize,
    out_value: *mut f64,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if sv.is_null() || out_value.is_null() {
                return Err(QasmError::invalid_argument(
                    "sv and out_value must not be NULL",
                ));
            }
            let parsed_terms = read_pauli_terms(terms, term_count)?;
            *out_value = (*sv).inner.expectation(&parsed_terms)?;
            Ok(())
        })
    }
}

/// Frees a [`QkStatevector32`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `sv` must be `NULL` or a valid pointer returned by a `QkStatevector32` constructor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_statevector32_free(sv: *mut QkStatevector32) {
    if sv.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(sv));
    }));
}

// ============================================================================
// Internal conversion helpers
// ============================================================================

const fn precision_to_c(p: PrecisionKind) -> QkPrecision {
    match p {
        PrecisionKind::Double => QK_PRECISION_DOUBLE,
        PrecisionKind::Single => QK_PRECISION_SINGLE,
    }
}

fn precision_from_c(p: QkPrecision) -> Result<PrecisionKind, QasmError> {
    match p {
        QK_PRECISION_DOUBLE => Ok(PrecisionKind::Double),
        QK_PRECISION_SINGLE => Ok(PrecisionKind::Single),
        _ => Err(QasmError::invalid_argument(format!(
            "invalid QkPrecision value: {p}"
        ))),
    }
}

fn output_kind_from_c(kind: QkOutputKind) -> Result<OutputKindValue, QasmError> {
    match kind {
        QK_OUTPUT_STATEVECTOR => Ok(OutputKindValue::Statevector),
        QK_OUTPUT_SAMPLES => Ok(OutputKindValue::Samples),
        QK_OUTPUT_STABILIZER_SAMPLES => Ok(OutputKindValue::StabilizerSamples),
        _ => Err(QasmError::invalid_argument(format!(
            "invalid QkOutputKind value: {kind}"
        ))),
    }
}

fn sample_algo_req_from_c(
    req: QkSampleAlgorithmRequest,
) -> Result<SampleAlgorithmRequest, QasmError> {
    match req {
        QK_SAMPLE_ALGO_AUTO => Ok(SampleAlgorithmRequest::Auto),
        QK_SAMPLE_ALGO_STATEVECTOR => Ok(SampleAlgorithmRequest::Statevector),
        QK_SAMPLE_ALGO_STABILIZER => Ok(SampleAlgorithmRequest::Stabilizer),
        _ => Err(QasmError::invalid_argument(format!(
            "invalid QkSampleAlgorithmRequest value: {req}"
        ))),
    }
}

fn pauli_from_c(p: QkPauli) -> Result<PauliKind, QasmError> {
    match p {
        QK_PAULI_I => Ok(PauliKind::I),
        QK_PAULI_X => Ok(PauliKind::X),
        QK_PAULI_Y => Ok(PauliKind::Y),
        QK_PAULI_Z => Ok(PauliKind::Z),
        _ => Err(QasmError::invalid_argument(format!(
            "invalid QkPauli value: {p}"
        ))),
    }
}

fn parameter_slot_to_c(slot: ParameterSlot) -> QkParameterSlot {
    match slot {
        ParameterSlot::Gate {
            block,
            operation,
            parameter,
        } => QkParameterSlot {
            kind: QK_PARAM_SLOT_GATE,
            block_id: block.index() as u32,
            operation,
            parameter,
            expr_id: 0,
        },
        ParameterSlot::Expression(expr) => QkParameterSlot {
            kind: QK_PARAM_SLOT_EXPRESSION,
            block_id: 0,
            operation: 0,
            parameter: 0,
            expr_id: expr.index() as u32,
        },
    }
}

fn parameter_slot_from_c(slot: QkParameterSlot) -> Result<ParameterSlot, QasmError> {
    match slot.kind {
        QK_PARAM_SLOT_GATE => Ok(make_gate_slot(
            slot.block_id,
            slot.operation,
            slot.parameter,
        )),
        QK_PARAM_SLOT_EXPRESSION => Ok(make_expr_slot(slot.expr_id)),
        _ => Err(QasmError::invalid_argument(format!(
            "invalid QkParameterSlotKind value: {}",
            slot.kind
        ))),
    }
}

fn estimate_to_c(est: &ResourceEstimate) -> QkResourceEstimate {
    let (has_algorithm, algorithm, sorted_batch_size) = match est.algorithm {
        Some(alg) => {
            let (tag, batch) = sampling_algorithm_to_parts(alg);
            (true, tag, batch)
        }
        None => (false, 0, 0),
    };
    QkResourceEstimate {
        precision: precision_to_c(est.precision.into()),
        threads: est.threads,
        worker_bytes: est.worker_bytes,
        prefix_bytes: est.prefix_bytes,
        plan_bytes: est.plan_bytes,
        state_bytes: est.state_bytes,
        shots: est.shots,
        has_algorithm,
        algorithm,
        sorted_batch_size,
        classical_bytes: est.classical_bytes,
        measurement_bytes: est.measurement_bytes,
        index_bytes: est.index_bytes,
        layout_bytes: est.layout_bytes,
        counts_bytes: est.counts_bytes,
        memory_bytes: est.memory_bytes,
        output_bytes: est.output_bytes,
        peak_bytes: est.peak_bytes,
        execution_work: est.execution_work,
        limit_max_threads: est.limits.max_threads,
        limit_max_shots: est.limits.max_shots,
        limit_max_bytes: est.limits.max_bytes,
        limit_max_output_bytes: est.limits.max_output_bytes,
        limit_max_execution_work: est.limits.max_execution_work,
    }
}

fn estimate_from_c(raw: &QkResourceEstimate) -> Result<ResourceEstimate, QasmError> {
    let precision = precision_from_c(raw.precision)?.into();
    let algorithm = if raw.has_algorithm {
        Some(
            sampling_algorithm_from_parts(raw.algorithm, raw.sorted_batch_size).ok_or_else(
                || {
                    QasmError::invalid_argument(format!(
                        "invalid QkSamplingAlgorithm value: {}",
                        raw.algorithm
                    ))
                },
            )?,
        )
    } else {
        None
    };
    let limits = ResourceLimits::default()
        .with_max_threads(raw.limit_max_threads)
        .with_max_shots(raw.limit_max_shots)
        .with_max_bytes(raw.limit_max_bytes)
        .with_max_output_bytes(raw.limit_max_output_bytes)
        .with_max_execution_work(raw.limit_max_execution_work);
    Ok(ResourceEstimate {
        precision,
        threads: raw.threads,
        worker_bytes: raw.worker_bytes,
        prefix_bytes: raw.prefix_bytes,
        plan_bytes: raw.plan_bytes,
        state_bytes: raw.state_bytes,
        shots: raw.shots,
        algorithm,
        classical_bytes: raw.classical_bytes,
        measurement_bytes: raw.measurement_bytes,
        index_bytes: raw.index_bytes,
        layout_bytes: raw.layout_bytes,
        counts_bytes: raw.counts_bytes,
        memory_bytes: raw.memory_bytes,
        output_bytes: raw.output_bytes,
        peak_bytes: raw.peak_bytes,
        execution_work: raw.execution_work,
        limits,
    })
}

unsafe fn read_compile_options(
    ptr: *const QkCompileOptions,
) -> Result<Option<SimCompileOptions>, QasmError> {
    if ptr.is_null() {
        return Ok(None);
    }
    let raw = unsafe { read_options_struct(ptr)? };
    Ok(Some(SimCompileOptions {
        precision: precision_from_c(raw.precision)?,
        fusion: raw.fusion,
        cache_prefix: raw.cache_prefix,
        stabilizer_joint: raw.stabilizer_joint,
        compress_qubits: raw.compress_qubits,
        split_components: raw.split_components,
        max_instructions: raw.max_instructions,
        max_work: raw.max_work,
    }))
}

unsafe fn read_resource_limits(
    ptr: *const QkResourceLimits,
) -> Result<Option<SimResourceLimits>, QasmError> {
    if ptr.is_null() {
        return Ok(None);
    }
    let raw = unsafe { read_options_struct(ptr)? };
    Ok(Some(SimResourceLimits {
        max_threads: raw.max_threads,
        max_bytes: raw.max_bytes,
        max_shots: raw.max_shots,
        max_output_bytes: raw.max_output_bytes,
        max_execution_work: raw.max_execution_work,
    }))
}

unsafe fn read_run_options(ptr: *const QkRunOptions) -> Result<SimRunOptions, QasmError> {
    if ptr.is_null() {
        return Ok(SimRunOptions::default());
    }
    let raw = unsafe { read_options_struct(ptr)? };
    Ok(SimRunOptions {
        shots: raw.shots,
        seed: raw.seed,
        memory: raw.memory,
    })
}

unsafe fn read_pauli_terms(
    terms: *const QkPauliTerm,
    term_count: usize,
) -> Result<Vec<PauliTermInput>, QasmError> {
    if term_count == 0 {
        return Ok(Vec::new());
    }
    if terms.is_null() {
        return Err(QasmError::invalid_argument(
            "terms must not be NULL when term_count > 0",
        ));
    }
    let raw_terms = unsafe { std::slice::from_raw_parts(terms, term_count) };
    let mut out = Vec::new();
    out.try_reserve_exact(term_count)
        .map_err(|_| QasmError::budget("cannot allocate Pauli terms buffer"))?;
    for (i, t) in raw_terms.iter().enumerate() {
        if t.op_count > 0 && t.ops.is_null() {
            return Err(QasmError::invalid_argument(format!(
                "terms[{i}].ops must not be NULL when op_count > 0"
            )));
        }
        let mut ops = Vec::new();
        ops.try_reserve_exact(t.op_count)
            .map_err(|_| QasmError::budget("cannot allocate Pauli ops buffer"))?;
        if t.op_count > 0 {
            let raw_ops = unsafe { std::slice::from_raw_parts(t.ops, t.op_count) };
            for op in raw_ops {
                ops.push((op.qubit, pauli_from_c(op.pauli)?));
            }
        }
        out.push(PauliTermInput {
            coeff: t.coeff,
            ops,
        });
    }
    Ok(out)
}

unsafe fn read_parameter_bindings(
    bindings: *const QkParameterBinding,
    count: usize,
) -> Result<Vec<(ParameterSlot, f64)>, QasmError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if bindings.is_null() {
        return Err(QasmError::invalid_argument(
            "bindings must not be NULL when count > 0",
        ));
    }
    let raw = unsafe { std::slice::from_raw_parts(bindings, count) };
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| QasmError::budget("cannot allocate parameter bindings buffer"))?;
    for b in raw {
        out.push((parameter_slot_from_c(b.slot)?, b.value));
    }
    Ok(out)
}
