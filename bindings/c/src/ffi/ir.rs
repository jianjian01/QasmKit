//! IR C11 ABI types, circuit summary/transforms/stats, and zero-allocation flat-table traversal.

use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use qasmkit_ir::{
    AssignTarget, BarrierTargets, BinaryOp, BlockId, CircuitStats, ClassicalType, DepthEstimate,
    ExprId, ExprNode, GateBarrierTargets, GateBodyOp, GateDefKind, GateId, GateTarget,
    IrCapabilities, IrProfile, MathFunc, Modifier, Op, Param, QubitOperand, QubitRegId,
    StandardGate, UnaryOp, VarId,
};

use crate::core::QasmError;
use crate::core::ir::{
    Circuit, DEFAULT_BIGINT_LIMB_WORK_BUDGET, InlineBasisKind, InlineOptionsData, LiftInputKind,
    ToQasm2Options, ToQasm3Options, UGateConventionKind, VerifyOptionsData, decimal_to_limbs_le,
};

use super::{
    OptionsStruct, QK_STATUS_BUFFER_TOO_SMALL, QK_STATUS_INVALID_ARGUMENT, QK_STATUS_OK,
    QK_STATUS_UNSUPPORTED, QK_VERSION_AUTO, QkError, QkSpan, QkStatus, QkStrView, QkString,
    QkVersion, clear_out_ptr, clear_out_string, ffi_try_status, ffi_try_with_err,
    init_options_struct, read_options_struct, span_from_core, version_to_core,
};

/// Top-level IR operation kind (frozen values in ABI Major v1).
pub type QkOpKind = u32;
/// Gate application (`Op::GateCall`).
pub const QK_OP_GATE_CALL: QkOpKind = 0;
/// Single-qubit measurement (`Op::Measure`).
pub const QK_OP_MEASURE: QkOpKind = 1;
/// Single-qubit reset to `|0>` (`Op::Reset`).
pub const QK_OP_RESET: QkOpKind = 2;
/// Ordering barrier (`Op::Barrier`).
pub const QK_OP_BARRIER: QkOpKind = 3;
/// Classical conditional branch (`Op::If`).
pub const QK_OP_IF: QkOpKind = 4;

/// Coarse execution profile of a verified circuit (append-only).
pub type QkIrProfile = u32;
/// Pure unitary circuit.
pub const QK_PROFILE_PURE_UNITARY: QkIrProfile = 0;
/// Static terminal-measurement circuit.
pub const QK_PROFILE_STATIC: QkIrProfile = 1;
/// Dynamic feedback circuit (mid-circuit measurement, reset, or branching).
pub const QK_PROFILE_DYNAMIC_FEEDBACK: QkIrProfile = 2;
/// Full hybrid classical-quantum circuit.
pub const QK_PROFILE_FULL_HYBRID: QkIrProfile = 3;

/// Capability bitmask for verified circuits (bit positions frozen, append-only).
pub type QkIrCapabilities = u32;
/// Contains at least one measurement.
pub const QK_CAP_MEASURE: QkIrCapabilities = 1 << 0;
/// Measurement in a branch or later use of a measured qubit.
pub const QK_CAP_MID_CIRCUIT_MEASURE: QkIrCapabilities = 1 << 1;
/// Contains at least one qubit reset.
pub const QK_CAP_RESET: QkIrCapabilities = 1 << 2;
/// Contains a single-branch `if` without `else`.
pub const QK_CAP_FORWARD_BRANCH: QkIrCapabilities = 1 << 3;
/// Contains an `if/else` or multi-way branch.
pub const QK_CAP_ELSE_OR_SWITCH: QkIrCapabilities = 1 << 4;
/// Requires classical computation beyond simple register equality.
pub const QK_CAP_CLASSICAL_COMPUTE: QkIrCapabilities = 1 << 6;
/// Gate angle or power depends on mutable classical storage.
pub const QK_CAP_DYNAMIC_ANGLES: QkIrCapabilities = 1 << 7;
/// Reachable gate call carries a non-empty modifier chain.
pub const QK_CAP_GATE_MODIFIERS: QkIrCapabilities = 1 << 8;
/// Reachable path calls an un-inlined composite user gate.
pub const QK_CAP_USER_GATES: QkIrCapabilities = 1 << 9;
/// Reachable path calls an opaque gate.
pub const QK_CAP_OPAQUE_GATES: QkIrCapabilities = 1 << 10;
/// Reachable path contains an explicit `GPhase`.
pub const QK_CAP_GLOBAL_PHASE: QkIrCapabilities = 1 << 11;
/// At least one logical qubit has a physical hardware binding.
pub const QK_CAP_HARDWARE_QUBITS: QkIrCapabilities = 1 << 14;
/// Gate modifier power falls outside bounded static integer class.
pub const QK_CAP_GENERAL_POWER: QkIrCapabilities = 1 << 21;

/// Standard gate catalog (strictly mapped to `qasmkit_ir::StandardGate`, append-only).
pub type QkStandardGate = u32;
/// Global phase `e^{i gamma}`.
pub const QK_GATE_GPHASE: QkStandardGate = 0;
/// Single-qubit identity `I`.
pub const QK_GATE_ID: QkStandardGate = 1;
/// Universal single-qubit Euler gate `U(theta, phi, lambda)`.
pub const QK_GATE_U: QkStandardGate = 2;
/// Pauli-X.
pub const QK_GATE_X: QkStandardGate = 3;
/// Pauli-Y.
pub const QK_GATE_Y: QkStandardGate = 4;
/// Pauli-Z.
pub const QK_GATE_Z: QkStandardGate = 5;
/// Hadamard.
pub const QK_GATE_H: QkStandardGate = 6;
/// Phase gate `S`.
pub const QK_GATE_S: QkStandardGate = 7;
/// Adjoint phase gate `Sdg`.
pub const QK_GATE_SDG: QkStandardGate = 8;
/// `T` gate.
pub const QK_GATE_T: QkStandardGate = 9;
/// Adjoint `Tdg` gate.
pub const QK_GATE_TDG: QkStandardGate = 10;
/// Square root of Pauli-X `SX`.
pub const QK_GATE_SX: QkStandardGate = 11;
/// Adjoint square root of Pauli-X `SXdg`.
pub const QK_GATE_SXDG: QkStandardGate = 12;
/// Phase rotation `P(lambda)`.
pub const QK_GATE_P: QkStandardGate = 13;
/// X-axis rotation `RX(theta)`.
pub const QK_GATE_RX: QkStandardGate = 14;
/// Y-axis rotation `RY(theta)`.
pub const QK_GATE_RY: QkStandardGate = 15;
/// Z-axis rotation `RZ(phi)`.
pub const QK_GATE_RZ: QkStandardGate = 16;
/// Controlled-X (`CNOT`).
pub const QK_GATE_CX: QkStandardGate = 17;
/// Controlled-Y.
pub const QK_GATE_CY: QkStandardGate = 18;
/// Controlled-Z.
pub const QK_GATE_CZ: QkStandardGate = 19;
/// Controlled-Hadamard.
pub const QK_GATE_CH: QkStandardGate = 20;
/// Controlled-SX.
pub const QK_GATE_CSX: QkStandardGate = 21;
/// Two-qubit SWAP.
pub const QK_GATE_SWAP: QkStandardGate = 22;
/// Controlled-RX.
pub const QK_GATE_CRX: QkStandardGate = 23;
/// Controlled-RY.
pub const QK_GATE_CRY: QkStandardGate = 24;
/// Controlled-RZ.
pub const QK_GATE_CRZ: QkStandardGate = 25;
/// Controlled phase `CP(lambda)`.
pub const QK_GATE_CP: QkStandardGate = 26;
/// Controlled 4-parameter universal gate `CU(theta, phi, lambda, gamma)`.
pub const QK_GATE_CU: QkStandardGate = 27;
/// Two-qubit XX Ising coupling.
pub const QK_GATE_RXX: QkStandardGate = 28;
/// Two-qubit YY Ising coupling.
pub const QK_GATE_RYY: QkStandardGate = 29;
/// Two-qubit ZZ Ising coupling.
pub const QK_GATE_RZZ: QkStandardGate = 30;
/// Doubly-controlled X (Toffoli).
pub const QK_GATE_CCX: QkStandardGate = 31;
/// Controlled-SWAP (Fredkin).
pub const QK_GATE_CSWAP: QkStandardGate = 32;

/// Classical storage type kind.
pub type QkClassicalTypeKind = u32;
/// Scalar classical bit (`ClassicalType::Bit`).
pub const QK_CLASSICAL_BIT: QkClassicalTypeKind = 0;
/// Little-endian classical bit register (`ClassicalType::BitReg(width)`).
pub const QK_CLASSICAL_BIT_REG: QkClassicalTypeKind = 1;

/// Gate angle/power parameter kind.
pub type QkParamKind = u32;
/// Constant `f64` radians value.
pub const QK_PARAM_FLOAT: QkParamKind = 0;
/// Expression pool reference (`ExprId`).
pub const QK_PARAM_EXPR: QkParamKind = 1;

/// Classical assignment target kind.
pub type QkAssignTargetKind = u32;
/// Whole classical variable (`VarId`).
pub const QK_ASSIGN_VAR: QkAssignTargetKind = 0;
/// Single bit inside a classical register (`VarId`, `bit_index`).
pub const QK_ASSIGN_CLBIT: QkAssignTargetKind = 1;

/// Gate callee target kind.
pub type QkGateTargetKind = u32;
/// Built-in standard gate (`QkStandardGate`).
pub const QK_GATE_TARGET_STANDARD: QkGateTargetKind = 0;
/// User-defined composite or opaque gate (`GateId`).
pub const QK_GATE_TARGET_USER: QkGateTargetKind = 1;

/// Top-level barrier target kind.
pub type QkBarrierKind = u32;
/// Barrier over all qubits (`0..num_qubits`).
pub const QK_BARRIER_ALL: QkBarrierKind = 0;
/// Barrier over a prefix of qubits (`0..prefix_count`).
pub const QK_BARRIER_PREFIX: QkBarrierKind = 1;
/// Barrier over an explicit list of qubits.
pub const QK_BARRIER_QUBITS: QkBarrierKind = 2;

/// Gate modifier kind.
pub type QkModifierKind = u32;
/// Hermitian adjoint (`inv @`).
pub const QK_MODIFIER_INV: QkModifierKind = 0;
/// Matrix power (`pow(k) @`).
pub const QK_MODIFIER_POW: QkModifierKind = 1;
/// Positive/negative control group (`ctrl` / `negctrl`).
pub const QK_MODIFIER_CONTROLS: QkModifierKind = 2;

/// User gate definition kind.
pub type QkGateDefKind = u32;
/// Composite gate with body operations.
pub const QK_GATE_DEF_COMPOSITE: QkGateDefKind = 0;
/// Opaque black-box gate.
pub const QK_GATE_DEF_OPAQUE: QkGateDefKind = 1;

/// Operation kind inside a composite gate body.
pub type QkGateBodyOpKind = u32;
/// Gate call inside a composite gate body.
pub const QK_GATE_BODY_OP_GATE_CALL: QkGateBodyOpKind = 0;
/// Barrier inside a composite gate body.
pub const QK_GATE_BODY_OP_BARRIER: QkGateBodyOpKind = 1;

/// Expression node kind (covers all 11 `ExprNode` variants, append-only).
pub type QkExprKind = u32;
/// Boolean literal.
pub const QK_EXPR_BOOL: QkExprKind = 0;
/// Arbitrary-width unsigned integer literal.
pub const QK_EXPR_UNSIGNED_INT: QkExprKind = 1;
/// Signed 64-bit integer literal.
pub const QK_EXPR_INT: QkExprKind = 2;
/// IEEE-754 double literal.
pub const QK_EXPR_FLOAT: QkExprKind = 3;
/// Mathematical constant `pi`.
pub const QK_EXPR_PI: QkExprKind = 4;
/// Global classical variable read.
pub const QK_EXPR_VAR: QkExprKind = 5;
/// Single classical bit read.
pub const QK_EXPR_CLBIT: QkExprKind = 6;
/// Formal gate parameter read inside a gate body.
pub const QK_EXPR_GATE_PARAM: QkExprKind = 7;
/// Unary operation.
pub const QK_EXPR_UNARY: QkExprKind = 8;
/// Binary operation.
pub const QK_EXPR_BINARY: QkExprKind = 9;
/// Built-in math function call.
pub const QK_EXPR_MATH_CALL: QkExprKind = 10;

/// Unary operator kind.
pub type QkUnaryOp = u32;
/// Numeric negation (`-x`).
pub const QK_UNARY_NEG: QkUnaryOp = 0;
/// Bitwise complement (`~x`).
pub const QK_UNARY_BIT_NOT: QkUnaryOp = 1;
/// Logical negation (`!x`).
pub const QK_UNARY_LOGICAL_NOT: QkUnaryOp = 2;

/// Binary operator kind.
pub type QkBinaryOp = u32;
/// Addition (`+`).
pub const QK_BINARY_ADD: QkBinaryOp = 0;
/// Subtraction (`-`).
pub const QK_BINARY_SUB: QkBinaryOp = 1;
/// Multiplication (`*`).
pub const QK_BINARY_MUL: QkBinaryOp = 2;
/// Division (`/`).
pub const QK_BINARY_DIV: QkBinaryOp = 3;
/// Remainder (`%`).
pub const QK_BINARY_REM: QkBinaryOp = 4;
/// Exponentiation (`**`).
pub const QK_BINARY_POW: QkBinaryOp = 5;
/// Bitwise AND (`&`).
pub const QK_BINARY_BIT_AND: QkBinaryOp = 6;
/// Bitwise OR (`|`).
pub const QK_BINARY_BIT_OR: QkBinaryOp = 7;
/// Bitwise XOR (`^`).
pub const QK_BINARY_BIT_XOR: QkBinaryOp = 8;
/// Shift left (`<<`).
pub const QK_BINARY_SHL: QkBinaryOp = 9;
/// Shift right (`>>`).
pub const QK_BINARY_SHR: QkBinaryOp = 10;
/// Equality (`==`).
pub const QK_BINARY_EQ: QkBinaryOp = 11;
/// Inequality (`!=`).
pub const QK_BINARY_NE: QkBinaryOp = 12;
/// Less than (`<`).
pub const QK_BINARY_LT: QkBinaryOp = 13;
/// Less than or equal (`<=`).
pub const QK_BINARY_LE: QkBinaryOp = 14;
/// Greater than (`>`).
pub const QK_BINARY_GT: QkBinaryOp = 15;
/// Greater than or equal (`>=`).
pub const QK_BINARY_GE: QkBinaryOp = 16;
/// Logical AND (`&&`).
pub const QK_BINARY_LOGICAL_AND: QkBinaryOp = 17;
/// Logical OR (`||`).
pub const QK_BINARY_LOGICAL_OR: QkBinaryOp = 18;

/// Built-in math function kind.
pub type QkMathFunc = u32;
/// `sin(x)`.
pub const QK_MATH_SIN: QkMathFunc = 0;
/// `cos(x)`.
pub const QK_MATH_COS: QkMathFunc = 1;
/// `tan(x)`.
pub const QK_MATH_TAN: QkMathFunc = 2;
/// `exp(x)`.
pub const QK_MATH_EXP: QkMathFunc = 3;
/// `ln(x)`.
pub const QK_MATH_LN: QkMathFunc = 4;
/// `sqrt(x)`.
pub const QK_MATH_SQRT: QkMathFunc = 5;
/// `arcsin(x)`.
pub const QK_MATH_ARCSIN: QkMathFunc = 6;
/// `arccos(x)`.
pub const QK_MATH_ARCCOS: QkMathFunc = 7;
/// `arctan(x)`.
pub const QK_MATH_ARCTAN: QkMathFunc = 8;
/// `abs(x)`.
pub const QK_MATH_ABS: QkMathFunc = 9;
/// `ceiling(x)`.
pub const QK_MATH_CEILING: QkMathFunc = 10;
/// `floor(x)`.
pub const QK_MATH_FLOOR: QkMathFunc = 11;
/// `mod(x, y)`.
pub const QK_MATH_MOD: QkMathFunc = 12;
/// `popcount(x)`.
pub const QK_MATH_POPCOUNT: QkMathFunc = 13;

/// Target gate basis for gate inlining (`qk_circuit_inline_gates`).
pub type QkInlineBasis = u32;
/// Inline composite user gates while preserving all standard and opaque gates.
pub const QK_INLINE_BASIS_ALL_STANDARD: QkInlineBasis = 0;
/// Inline and decompose into `{u, cx, gphase}`.
pub const QK_INLINE_BASIS_UNIVERSAL_U_CX: QkInlineBasis = 1;
/// Inline and decompose into a caller-specified list of [`QkStandardGate`]s.
pub const QK_INLINE_BASIS_CUSTOM: QkInlineBasis = 2;

/// OpenQASM 2 primitive `U` gate convention.
pub type QkUGateConvention = u32;
/// Qiskit real-leading-entry convention (default).
pub const QK_UGATE_QISKIT: QkUGateConvention = 0;
/// OpenQASM 2 specification SU(2) convention.
pub const QK_UGATE_SPEC_SU2: QkUGateConvention = 1;

/// Initial quantum state contract when lifting IR to OpenQASM 3.
pub type QkLiftInput = u32;
/// Prove reset on every path before first use (default).
pub const QK_LIFT_REQUIRE_RESET: QkLiftInput = 0;
/// Host supplies initial state; emit no extra resets.
pub const QK_LIFT_HOST_PREPARED: QkLiftInput = 1;
/// Authorize emitting explicit `reset` statements for uninitialized wires.
pub const QK_LIFT_RESET_TO_ZERO: QkLiftInput = 2;

/// Forward-compatible options for gate inlining (`qk_circuit_inline_gates`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkInlineOptions {
    /// Size of this struct in bytes (`sizeof(QkInlineOptions)`).
    pub struct_size: usize,
    /// Target basis preset (`QK_INLINE_BASIS_*`).
    pub basis: QkInlineBasis,
    /// Custom basis gate array (used when `basis == QK_INLINE_BASIS_CUSTOM`).
    pub custom_basis_gates: *const QkStandardGate,
    /// Number of gates in `custom_basis_gates`.
    pub custom_basis_count: usize,
    /// Whether `allow_opaque` overrides the default.
    pub has_allow_opaque: bool,
    /// Allow unmodified opaque gate calls in output (default `true`).
    pub allow_opaque: bool,
    /// Whether `max_inlined_ops` overrides the default.
    pub has_max_inlined_ops: bool,
    /// Maximum emitted operations.
    pub max_inlined_ops: u64,
    /// Whether `max_call_depth` overrides the default.
    pub has_max_call_depth: bool,
    /// Maximum composite call nesting depth.
    pub max_call_depth: u64,
    /// Whether `max_pow_unroll` overrides the default.
    pub has_max_pow_unroll: bool,
    /// Maximum integer power unrolling count.
    pub max_pow_unroll: u32,
    /// Whether `max_generated_exprs` overrides the default.
    pub has_max_generated_exprs: bool,
    /// Maximum generated expression nodes.
    pub max_generated_exprs: u64,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum cumulative pass work.
    pub max_work: u64,
    /// Whether `prune_unused_gates` overrides the default.
    pub has_prune_unused_gates: bool,
    /// Drop unreferenced gate definitions after inlining (default `true`).
    pub prune_unused_gates: bool,
}

impl OptionsStruct for QkInlineOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            basis: QK_INLINE_BASIS_ALL_STANDARD,
            custom_basis_gates: ptr::null(),
            custom_basis_count: 0,
            has_allow_opaque: false,
            allow_opaque: true,
            has_max_inlined_ops: false,
            max_inlined_ops: 0,
            has_max_call_depth: false,
            max_call_depth: 0,
            has_max_pow_unroll: false,
            max_pow_unroll: 0,
            has_max_generated_exprs: false,
            max_generated_exprs: 0,
            has_max_work: false,
            max_work: 0,
            has_prune_unused_gates: false,
            prune_unused_gates: true,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for IR verification (`qk_circuit_builder_build`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkVerifyOptions {
    /// Size of this struct in bytes (`sizeof(QkVerifyOptions)`).
    pub struct_size: usize,
    /// Whether `max_ops` overrides the default.
    pub has_max_ops: bool,
    /// Maximum IR operations.
    pub max_ops: u64,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum verification work.
    pub max_work: u64,
    /// Whether `max_operands` overrides the default.
    pub has_max_operands: bool,
    /// Maximum total operands.
    pub max_operands: u64,
    /// Whether `max_expr_nodes` overrides the default.
    pub has_max_expr_nodes: bool,
    /// Maximum expression nodes.
    pub max_expr_nodes: u64,
    /// Whether `max_expr_depth` overrides the default.
    pub has_max_expr_depth: bool,
    /// Maximum expression tree depth.
    pub max_expr_depth: u64,
    /// Whether `allow_non_finite_const` overrides the default.
    pub has_allow_non_finite_const: bool,
    /// Allow non-finite floating-point constants.
    pub allow_non_finite_const: bool,
}

impl OptionsStruct for QkVerifyOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            has_max_ops: false,
            max_ops: 0,
            has_max_work: false,
            max_work: 0,
            has_max_operands: false,
            max_operands: 0,
            has_max_expr_nodes: false,
            max_expr_nodes: 0,
            has_max_expr_depth: false,
            max_expr_depth: 0,
            has_allow_non_finite_const: false,
            allow_non_finite_const: false,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for circuit statistics (`qk_circuit_stats`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkStatsOptions {
    /// Size of this struct in bytes (`sizeof(QkStatsOptions)`).
    pub struct_size: usize,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum cumulative stats work.
    pub max_work: u64,
}

impl OptionsStruct for QkStatsOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            has_max_work: false,
            max_work: 0,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for lifting IR to OpenQASM 2.0 (`qk_circuit_to_qasm2`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkToQasm2Options {
    /// Size of this struct in bytes (`sizeof(QkToQasm2Options)`).
    pub struct_size: usize,
    /// Primitive `U` convention (`QK_UGATE_*`).
    pub u_convention: QkUGateConvention,
    /// Whether `drop_uncontrolled_gphase` overrides the default.
    pub has_drop_uncontrolled_gphase: bool,
    /// Explicitly drop uncontrolled global phase.
    pub drop_uncontrolled_gphase: bool,
    /// Whether `synthesize_standard_gate_defs` overrides the default.
    pub has_synthesize_standard_gate_defs: bool,
    /// Emit self-contained gate definitions instead of `include "qelib1.inc";`.
    pub synthesize_standard_gate_defs: bool,
    /// Whether `max_statements` overrides the default.
    pub has_max_statements: bool,
    /// Maximum emitted statements.
    pub max_statements: u64,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum lifting work.
    pub max_work: u64,
    /// Whether `max_barrier_qubits` overrides the default.
    pub has_max_barrier_qubits: bool,
    /// Maximum expanded barrier qubits.
    pub max_barrier_qubits: u64,
    /// Whether `max_bytes` overrides the default.
    pub has_max_bytes: bool,
    /// Maximum UTF-8 output bytes.
    pub max_bytes: u64,
}

impl OptionsStruct for QkToQasm2Options {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            u_convention: QK_UGATE_QISKIT,
            has_drop_uncontrolled_gphase: false,
            drop_uncontrolled_gphase: false,
            has_synthesize_standard_gate_defs: false,
            synthesize_standard_gate_defs: false,
            has_max_statements: false,
            max_statements: 0,
            has_max_work: false,
            max_work: 0,
            has_max_barrier_qubits: false,
            max_barrier_qubits: 0,
            has_max_bytes: false,
            max_bytes: 0,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for lifting IR to OpenQASM 3.x (`qk_circuit_to_qasm3`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkToQasm3Options {
    /// Size of this struct in bytes (`sizeof(QkToQasm3Options)`).
    pub struct_size: usize,
    /// Target OpenQASM 3 version (`QK_VERSION_AUTO` -> 3.0, or `QK_VERSION_QASM30` / `QK_VERSION_QASM31`).
    pub version: QkVersion,
    /// Whether `input` overrides the default.
    pub has_input: bool,
    /// Initial quantum state contract (`QK_LIFT_*`).
    pub input: QkLiftInput,
    /// Whether `max_bytes` overrides the default.
    pub has_max_bytes: bool,
    /// Maximum UTF-8 output bytes.
    pub max_bytes: u64,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum lifting work.
    pub max_work: u64,
}

impl OptionsStruct for QkToQasm3Options {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            version: QK_VERSION_AUTO,
            has_input: false,
            input: QK_LIFT_REQUIRE_RESET,
            has_max_bytes: false,
            max_bytes: 0,
            has_max_work: false,
            max_work: 0,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Complete syntactic and structural circuit statistics summary (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkCircuitStatsSummary {
    /// Total logical qubits.
    pub num_qubits: u32,
    /// Number of declared quantum registers.
    pub num_qregs: usize,
    /// Total declared classical bits.
    pub num_clbits: u64,
    /// Number of declared classical variables/registers.
    pub num_vars: usize,
    /// Number of composite user gate definitions.
    pub num_gate_defs: usize,
    /// Number of opaque gate definitions.
    pub num_opaque_defs: usize,
    /// Number of reachable basic blocks.
    pub num_blocks: usize,
    /// Total operations across reachable blocks.
    pub total_ops: usize,
    /// Reachable 1-qubit gate calls.
    pub single_qubit_gates: usize,
    /// Reachable 2-qubit gate calls.
    pub two_qubit_gates: usize,
    /// Reachable >=3-qubit gate calls.
    pub multi_qubit_gates: usize,
    /// Reachable `measure` operations.
    pub measure_count: usize,
    /// Reachable `reset` operations.
    pub reset_count: usize,
    /// Reachable `barrier` operations.
    pub barrier_count: usize,
    /// Reachable control-flow (`if`) operations.
    pub control_flow_ops: usize,
    /// `true` for `DepthEstimate::Exact`, `false` for `DepthEstimate::Dynamic`.
    pub has_exact_depth: bool,
    /// Exact logical quantum layer count (valid when `has_exact_depth == true`).
    pub exact_depth: u64,
    /// Cached capability bitmask (`QK_CAP_*`).
    pub capabilities: QkIrCapabilities,
    /// Coarse execution profile (`QK_PROFILE_*`).
    pub profile: QkIrProfile,
}

/// Read-only view of a declared quantum register (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkQregView {
    /// Borrowed register name (valid while parent `QkCircuit` is alive).
    pub name: QkStrView,
    /// Starting global logical qubit offset.
    pub offset: u32,
    /// Number of qubits in this register.
    pub len: u32,
    /// Source span of the register declaration.
    pub span: QkSpan,
}

/// Read-only view of a declared classical variable or bit register (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkClassicalVarView {
    /// Borrowed variable name (valid while parent `QkCircuit` is alive).
    pub name: QkStrView,
    /// Storage type kind (`QK_CLASSICAL_BIT` or `QK_CLASSICAL_BIT_REG`).
    pub kind: QkClassicalTypeKind,
    /// Register width (`1` for `QK_CLASSICAL_BIT`, `n` for `QK_CLASSICAL_BIT_REG`).
    pub width: u32,
    /// Whether writes to this variable are forbidden.
    pub is_const: bool,
    /// Whether an initializer expression is attached.
    pub has_init: bool,
    /// Initializer expression ID (valid when `has_init == true`).
    pub init_expr_id: u32,
    /// Source span of the declaration.
    pub span: QkSpan,
}

/// Gate parameter value (either constant float or expression ID).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkParam {
    /// Parameter kind (`QK_PARAM_FLOAT` or `QK_PARAM_EXPR`).
    pub kind: QkParamKind,
    /// Constant value (valid when `kind == QK_PARAM_FLOAT`).
    pub float_value: f64,
    /// Expression pool ID (valid when `kind == QK_PARAM_EXPR`).
    pub expr_id: u32,
}

/// Classical assignment target for measurement.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkAssignTarget {
    /// Target kind (`QK_ASSIGN_VAR` or `QK_ASSIGN_CLBIT`).
    pub kind: QkAssignTargetKind,
    /// Classical variable ID.
    pub var_id: u32,
    /// Bit index within register (valid when `kind == QK_ASSIGN_CLBIT`).
    pub bit_index: u32,
}

/// Single control qubit and activation polarity.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkControl {
    /// Control qubit ID (logical `QubitId` for top-level ops, formal `GateQubitId` inside gate bodies).
    pub qubit: u32,
    /// `true` for `ctrl` (`|1>`), `false` for `negctrl` (`|0>`).
    pub value: bool,
}

/// Read-only view of a gate modifier (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkModifierView {
    /// Modifier kind (`QK_MODIFIER_INV`, `QK_MODIFIER_POW`, or `QK_MODIFIER_CONTROLS`).
    pub kind: QkModifierKind,
    /// Power exponent (valid when `kind == QK_MODIFIER_POW`).
    pub pow_exponent: QkParam,
    /// Number of controls in this group (valid when `kind == QK_MODIFIER_CONTROLS`).
    pub control_count: usize,
}

/// Input descriptor for attaching a modifier in [`super::ir_builder::QkCircuitBuilder`].
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkModifierInput {
    /// Modifier kind (`QK_MODIFIER_INV`, `QK_MODIFIER_POW`, or `QK_MODIFIER_CONTROLS`).
    pub kind: QkModifierKind,
    /// Power exponent (used when `kind == QK_MODIFIER_POW`).
    pub pow_exponent: QkParam,
    /// Array of controls (used when `kind == QK_MODIFIER_CONTROLS`).
    pub controls: *const QkControl,
    /// Number of entries in `controls`.
    pub control_count: usize,
}

/// Payload for `QK_OP_GATE_CALL`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkOpGateCallView {
    /// Callee kind (`QK_GATE_TARGET_STANDARD` or `QK_GATE_TARGET_USER`).
    pub target_kind: QkGateTargetKind,
    /// Standard gate ID (valid when `target_kind == QK_GATE_TARGET_STANDARD`).
    pub standard_gate: QkStandardGate,
    /// User gate ID (valid when `target_kind == QK_GATE_TARGET_USER`).
    pub user_gate_id: u32,
    /// Number of modifiers attached to this call.
    pub modifier_count: usize,
    /// Number of classical angle parameters.
    pub param_count: usize,
    /// Number of bare target qubits (excluding modifier controls).
    pub target_qubit_count: usize,
}

/// Payload for `QK_OP_MEASURE`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkOpMeasureView {
    /// Measured logical qubit ID.
    pub qubit: u32,
    /// Whether measurement result is assigned to a classical target.
    pub has_target: bool,
    /// Assignment target (valid when `has_target == true`).
    pub target: QkAssignTarget,
}

/// Payload for `QK_OP_RESET`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkOpResetView {
    /// Reset logical qubit ID.
    pub qubit: u32,
}

/// Payload for `QK_OP_BARRIER`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkOpBarrierView {
    /// Barrier target kind (`QK_BARRIER_ALL`, `QK_BARRIER_PREFIX`, or `QK_BARRIER_QUBITS`).
    pub barrier_kind: QkBarrierKind,
    /// Prefix length (valid when `barrier_kind == QK_BARRIER_PREFIX`).
    pub prefix_count: u32,
    /// Explicit qubit count (valid when `barrier_kind == QK_BARRIER_QUBITS`).
    pub qubit_count: usize,
}

/// Payload for `QK_OP_IF`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkOpIfView {
    /// Condition expression ID.
    pub condition_expr_id: u32,
    /// Block ID executed when condition evaluates to true.
    pub then_block_id: u32,
    /// Whether an `else` block is present.
    pub has_else_block: bool,
    /// Block ID executed when condition evaluates to false (valid when `has_else_block == true`).
    pub else_block_id: u32,
}

/// Tagged union payload for [`QkOpView`].
#[repr(C)]
#[derive(Copy, Clone)]
pub union QkOpPayload {
    /// Valid when `QkOpView::kind == QK_OP_GATE_CALL`.
    pub gate_call: QkOpGateCallView,
    /// Valid when `QkOpView::kind == QK_OP_MEASURE`.
    pub measure: QkOpMeasureView,
    /// Valid when `QkOpView::kind == QK_OP_RESET`.
    pub reset: QkOpResetView,
    /// Valid when `QkOpView::kind == QK_OP_BARRIER`.
    pub barrier: QkOpBarrierView,
    /// Valid when `QkOpView::kind == QK_OP_IF`.
    pub if_op: QkOpIfView,
}

/// Read-only view of a top-level IR operation (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone)]
pub struct QkOpView {
    /// Operation discriminator (`QK_OP_*`).
    pub kind: QkOpKind,
    /// Source span of the operation.
    pub span: QkSpan,
    /// Active payload selected by `kind`.
    pub payload: QkOpPayload,
}

/// Read-only view of a user-defined composite or opaque gate declaration.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkGateDefView {
    /// Borrowed gate name (valid while parent `QkCircuit` is alive).
    pub name: QkStrView,
    /// Gate definition kind (`QK_GATE_DEF_COMPOSITE` or `QK_GATE_DEF_OPAQUE`).
    pub kind: QkGateDefKind,
    /// Number of formal real parameters.
    pub param_count: usize,
    /// Number of formal qubit parameters.
    pub qubit_count: usize,
    /// Number of body operations (`0` for opaque gates).
    pub body_op_count: usize,
    /// Source span of the gate declaration.
    pub span: QkSpan,
}

/// Payload for `QK_GATE_BODY_OP_BARRIER`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkGateBodyBarrierView {
    /// `true` for `GateBarrierTargets::AllParams`, `false` for explicit formal qubits.
    pub all_params: bool,
    /// Explicit formal qubit count (valid when `all_params == false`).
    pub qubit_count: usize,
}

/// Tagged union payload for [`QkGateBodyOpView`].
#[repr(C)]
#[derive(Copy, Clone)]
pub union QkGateBodyOpPayload {
    /// Valid when `kind == QK_GATE_BODY_OP_GATE_CALL`.
    pub gate_call: QkOpGateCallView,
    /// Valid when `kind == QK_GATE_BODY_OP_BARRIER`.
    pub barrier: QkGateBodyBarrierView,
}

/// Read-only view of an operation inside a composite gate body (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone)]
pub struct QkGateBodyOpView {
    /// Discriminator (`QK_GATE_BODY_OP_GATE_CALL` or `QK_GATE_BODY_OP_BARRIER`).
    pub kind: QkGateBodyOpKind,
    /// Source span of the operation.
    pub span: QkSpan,
    /// Active payload selected by `kind`.
    pub payload: QkGateBodyOpPayload,
}

/// Payload for `QK_EXPR_UNSIGNED_INT`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkExprUnsignedIntView {
    /// Whether the integer fits in `uint64_t`.
    pub fits_u64: bool,
    /// Exact `uint64_t` value (valid when `fits_u64 == true`).
    pub u64_value: u64,
}

/// Payload for `QK_EXPR_CLBIT`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkExprClbitView {
    /// Owning classical variable ID.
    pub var_id: u32,
    /// Zero-based bit index within the variable.
    pub bit_index: u32,
}

/// Payload for `QK_EXPR_UNARY`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkExprUnaryView {
    /// Operator kind (`QK_UNARY_*`).
    pub op: QkUnaryOp,
    /// Child operand expression ID.
    pub operand_expr_id: u32,
}

/// Payload for `QK_EXPR_BINARY`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkExprBinaryView {
    /// Operator kind (`QK_BINARY_*`).
    pub op: QkBinaryOp,
    /// Left-hand child expression ID.
    pub lhs_expr_id: u32,
    /// Right-hand child expression ID.
    pub rhs_expr_id: u32,
}

/// Payload for `QK_EXPR_MATH_CALL`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkExprMathCallView {
    /// Function kind (`QK_MATH_*`).
    pub func: QkMathFunc,
    /// Number of argument expressions (read via `qk_circuit_expr_call_arg_get`).
    pub arg_count: usize,
}

/// Tagged union payload for [`QkExprView`].
#[repr(C)]
#[derive(Copy, Clone)]
pub union QkExprPayload {
    /// Valid when `kind == QK_EXPR_BOOL`.
    pub bool_value: bool,
    /// Valid when `kind == QK_EXPR_UNSIGNED_INT`.
    pub uint_value: QkExprUnsignedIntView,
    /// Valid when `kind == QK_EXPR_INT`.
    pub int_value: i64,
    /// Valid when `kind == QK_EXPR_FLOAT`.
    pub float_value: f64,
    /// Valid when `kind == QK_EXPR_VAR`.
    pub var_id: u32,
    /// Valid when `kind == QK_EXPR_CLBIT`.
    pub clbit: QkExprClbitView,
    /// Valid when `kind == QK_EXPR_GATE_PARAM`.
    pub gate_param_index: u32,
    /// Valid when `kind == QK_EXPR_UNARY`.
    pub unary: QkExprUnaryView,
    /// Valid when `kind == QK_EXPR_BINARY`.
    pub binary: QkExprBinaryView,
    /// Valid when `kind == QK_EXPR_MATH_CALL`.
    pub math_call: QkExprMathCallView,
}

/// Read-only view of an IR expression node (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone)]
pub struct QkExprView {
    /// Expression discriminator (`QK_EXPR_*`).
    pub kind: QkExprKind,
    /// Source span of the expression.
    pub span: QkSpan,
    /// Active payload selected by `kind`.
    pub payload: QkExprPayload,
}

/// Opaque handle holding an immutable verified IR circuit.
///
/// Immutable and thread-safe (`Send + Sync`) once constructed.
pub struct QkCircuit {
    pub(crate) inner: Circuit,
}

impl QkCircuit {
    pub(crate) fn into_raw(circuit: Circuit) -> *mut Self {
        Box::into_raw(Box::new(Self { inner: circuit }))
    }
}

/// Opaque handle holding computed circuit statistics.
///
/// Immutable and thread-safe (`Send + Sync`) once constructed.
pub struct QkCircuitStats {
    inner: CircuitStats,
}

// ---------------------------------------------------------------------------
// Core <-> FFI enum conversion helpers
// ---------------------------------------------------------------------------

pub(crate) fn standard_gate_from_core(g: StandardGate) -> Result<QkStandardGate, QkStatus> {
    Ok(match g {
        StandardGate::GPhase => QK_GATE_GPHASE,
        StandardGate::Id => QK_GATE_ID,
        StandardGate::U => QK_GATE_U,
        StandardGate::X => QK_GATE_X,
        StandardGate::Y => QK_GATE_Y,
        StandardGate::Z => QK_GATE_Z,
        StandardGate::H => QK_GATE_H,
        StandardGate::S => QK_GATE_S,
        StandardGate::Sdg => QK_GATE_SDG,
        StandardGate::T => QK_GATE_T,
        StandardGate::Tdg => QK_GATE_TDG,
        StandardGate::Sx => QK_GATE_SX,
        StandardGate::Sxdg => QK_GATE_SXDG,
        StandardGate::P => QK_GATE_P,
        StandardGate::Rx => QK_GATE_RX,
        StandardGate::Ry => QK_GATE_RY,
        StandardGate::Rz => QK_GATE_RZ,
        StandardGate::Cx => QK_GATE_CX,
        StandardGate::Cy => QK_GATE_CY,
        StandardGate::Cz => QK_GATE_CZ,
        StandardGate::Ch => QK_GATE_CH,
        StandardGate::Csx => QK_GATE_CSX,
        StandardGate::Swap => QK_GATE_SWAP,
        StandardGate::Crx => QK_GATE_CRX,
        StandardGate::Cry => QK_GATE_CRY,
        StandardGate::Crz => QK_GATE_CRZ,
        StandardGate::Cp => QK_GATE_CP,
        StandardGate::Cu => QK_GATE_CU,
        StandardGate::Rxx => QK_GATE_RXX,
        StandardGate::Ryy => QK_GATE_RYY,
        StandardGate::Rzz => QK_GATE_RZZ,
        StandardGate::Ccx => QK_GATE_CCX,
        StandardGate::Cswap => QK_GATE_CSWAP,
        _ => return Err(QK_STATUS_UNSUPPORTED),
    })
}

pub(crate) fn standard_gate_to_core(g: QkStandardGate) -> Result<StandardGate, QasmError> {
    Ok(match g {
        QK_GATE_GPHASE => StandardGate::GPhase,
        QK_GATE_ID => StandardGate::Id,
        QK_GATE_U => StandardGate::U,
        QK_GATE_X => StandardGate::X,
        QK_GATE_Y => StandardGate::Y,
        QK_GATE_Z => StandardGate::Z,
        QK_GATE_H => StandardGate::H,
        QK_GATE_S => StandardGate::S,
        QK_GATE_SDG => StandardGate::Sdg,
        QK_GATE_T => StandardGate::T,
        QK_GATE_TDG => StandardGate::Tdg,
        QK_GATE_SX => StandardGate::Sx,
        QK_GATE_SXDG => StandardGate::Sxdg,
        QK_GATE_P => StandardGate::P,
        QK_GATE_RX => StandardGate::Rx,
        QK_GATE_RY => StandardGate::Ry,
        QK_GATE_RZ => StandardGate::Rz,
        QK_GATE_CX => StandardGate::Cx,
        QK_GATE_CY => StandardGate::Cy,
        QK_GATE_CZ => StandardGate::Cz,
        QK_GATE_CH => StandardGate::Ch,
        QK_GATE_CSX => StandardGate::Csx,
        QK_GATE_SWAP => StandardGate::Swap,
        QK_GATE_CRX => StandardGate::Crx,
        QK_GATE_CRY => StandardGate::Cry,
        QK_GATE_CRZ => StandardGate::Crz,
        QK_GATE_CP => StandardGate::Cp,
        QK_GATE_CU => StandardGate::Cu,
        QK_GATE_RXX => StandardGate::Rxx,
        QK_GATE_RYY => StandardGate::Ryy,
        QK_GATE_RZZ => StandardGate::Rzz,
        QK_GATE_CCX => StandardGate::Ccx,
        QK_GATE_CSWAP => StandardGate::Cswap,
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkStandardGate value: {other}"
            )));
        }
    })
}

pub(crate) const fn profile_from_core(p: IrProfile) -> QkIrProfile {
    match p {
        IrProfile::PureUnitary => QK_PROFILE_PURE_UNITARY,
        IrProfile::Static => QK_PROFILE_STATIC,
        IrProfile::DynamicFeedback => QK_PROFILE_DYNAMIC_FEEDBACK,
        IrProfile::FullHybrid => QK_PROFILE_FULL_HYBRID,
    }
}

pub(crate) const fn capabilities_from_core(c: IrCapabilities) -> QkIrCapabilities {
    let mut bits: u32 = 0;
    if c.contains(IrCapabilities::MEASURE) {
        bits |= QK_CAP_MEASURE;
    }
    if c.contains(IrCapabilities::MID_CIRCUIT_MEASURE) {
        bits |= QK_CAP_MID_CIRCUIT_MEASURE;
    }
    if c.contains(IrCapabilities::RESET) {
        bits |= QK_CAP_RESET;
    }
    if c.contains(IrCapabilities::FORWARD_BRANCH) {
        bits |= QK_CAP_FORWARD_BRANCH;
    }
    if c.contains(IrCapabilities::ELSE_OR_SWITCH) {
        bits |= QK_CAP_ELSE_OR_SWITCH;
    }
    if c.contains(IrCapabilities::CLASSICAL_COMPUTE) {
        bits |= QK_CAP_CLASSICAL_COMPUTE;
    }
    if c.contains(IrCapabilities::DYNAMIC_ANGLES) {
        bits |= QK_CAP_DYNAMIC_ANGLES;
    }
    if c.contains(IrCapabilities::GATE_MODIFIERS) {
        bits |= QK_CAP_GATE_MODIFIERS;
    }
    if c.contains(IrCapabilities::USER_GATES) {
        bits |= QK_CAP_USER_GATES;
    }
    if c.contains(IrCapabilities::OPAQUE_GATES) {
        bits |= QK_CAP_OPAQUE_GATES;
    }
    if c.contains(IrCapabilities::GLOBAL_PHASE) {
        bits |= QK_CAP_GLOBAL_PHASE;
    }
    if c.contains(IrCapabilities::HARDWARE_QUBITS) {
        bits |= QK_CAP_HARDWARE_QUBITS;
    }
    if c.contains(IrCapabilities::GENERAL_POWER) {
        bits |= QK_CAP_GENERAL_POWER;
    }
    bits
}

pub(crate) const fn param_from_core(p: Param) -> QkParam {
    match p {
        Param::Float(v) => QkParam {
            kind: QK_PARAM_FLOAT,
            float_value: v,
            expr_id: 0,
        },
        Param::Expr(id) => QkParam {
            kind: QK_PARAM_EXPR,
            float_value: 0.0,
            expr_id: id.index() as u32,
        },
    }
}

pub(crate) fn param_to_core(p: QkParam) -> Result<Param, QasmError> {
    match p.kind {
        QK_PARAM_FLOAT => Ok(Param::Float(p.float_value)),
        QK_PARAM_EXPR => Ok(Param::Expr(ExprId::new(p.expr_id))),
        other => Err(QasmError::invalid_argument(format!(
            "invalid QkParamKind value: {other}"
        ))),
    }
}

fn qubit_operand_to_u32(op: QubitOperand) -> Result<u32, QkStatus> {
    match op {
        QubitOperand::Static(q) => Ok(q.index() as u32),
        _ => Err(QK_STATUS_UNSUPPORTED),
    }
}

fn unary_op_from_core(op: UnaryOp) -> Result<QkUnaryOp, QkStatus> {
    Ok(match op {
        UnaryOp::Neg => QK_UNARY_NEG,
        UnaryOp::BitNot => QK_UNARY_BIT_NOT,
        UnaryOp::LogicalNot => QK_UNARY_LOGICAL_NOT,
        _ => return Err(QK_STATUS_UNSUPPORTED),
    })
}

pub(crate) fn unary_op_to_core(op: QkUnaryOp) -> Result<UnaryOp, QasmError> {
    Ok(match op {
        QK_UNARY_NEG => UnaryOp::Neg,
        QK_UNARY_BIT_NOT => UnaryOp::BitNot,
        QK_UNARY_LOGICAL_NOT => UnaryOp::LogicalNot,
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkUnaryOp value: {other}"
            )));
        }
    })
}

fn binary_op_from_core(op: BinaryOp) -> Result<QkBinaryOp, QkStatus> {
    Ok(match op {
        BinaryOp::Add => QK_BINARY_ADD,
        BinaryOp::Sub => QK_BINARY_SUB,
        BinaryOp::Mul => QK_BINARY_MUL,
        BinaryOp::Div => QK_BINARY_DIV,
        BinaryOp::Rem => QK_BINARY_REM,
        BinaryOp::Pow => QK_BINARY_POW,
        BinaryOp::BitAnd => QK_BINARY_BIT_AND,
        BinaryOp::BitOr => QK_BINARY_BIT_OR,
        BinaryOp::BitXor => QK_BINARY_BIT_XOR,
        BinaryOp::Shl => QK_BINARY_SHL,
        BinaryOp::Shr => QK_BINARY_SHR,
        BinaryOp::Eq => QK_BINARY_EQ,
        BinaryOp::Ne => QK_BINARY_NE,
        BinaryOp::Lt => QK_BINARY_LT,
        BinaryOp::Le => QK_BINARY_LE,
        BinaryOp::Gt => QK_BINARY_GT,
        BinaryOp::Ge => QK_BINARY_GE,
        BinaryOp::LogicalAnd => QK_BINARY_LOGICAL_AND,
        BinaryOp::LogicalOr => QK_BINARY_LOGICAL_OR,
        _ => return Err(QK_STATUS_UNSUPPORTED),
    })
}

pub(crate) fn binary_op_to_core(op: QkBinaryOp) -> Result<BinaryOp, QasmError> {
    Ok(match op {
        QK_BINARY_ADD => BinaryOp::Add,
        QK_BINARY_SUB => BinaryOp::Sub,
        QK_BINARY_MUL => BinaryOp::Mul,
        QK_BINARY_DIV => BinaryOp::Div,
        QK_BINARY_REM => BinaryOp::Rem,
        QK_BINARY_POW => BinaryOp::Pow,
        QK_BINARY_BIT_AND => BinaryOp::BitAnd,
        QK_BINARY_BIT_OR => BinaryOp::BitOr,
        QK_BINARY_BIT_XOR => BinaryOp::BitXor,
        QK_BINARY_SHL => BinaryOp::Shl,
        QK_BINARY_SHR => BinaryOp::Shr,
        QK_BINARY_EQ => BinaryOp::Eq,
        QK_BINARY_NE => BinaryOp::Ne,
        QK_BINARY_LT => BinaryOp::Lt,
        QK_BINARY_LE => BinaryOp::Le,
        QK_BINARY_GT => BinaryOp::Gt,
        QK_BINARY_GE => BinaryOp::Ge,
        QK_BINARY_LOGICAL_AND => BinaryOp::LogicalAnd,
        QK_BINARY_LOGICAL_OR => BinaryOp::LogicalOr,
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkBinaryOp value: {other}"
            )));
        }
    })
}

fn math_func_from_core(func: MathFunc) -> Result<QkMathFunc, QkStatus> {
    Ok(match func {
        MathFunc::Sin => QK_MATH_SIN,
        MathFunc::Cos => QK_MATH_COS,
        MathFunc::Tan => QK_MATH_TAN,
        MathFunc::Exp => QK_MATH_EXP,
        MathFunc::Ln => QK_MATH_LN,
        MathFunc::Sqrt => QK_MATH_SQRT,
        MathFunc::ArcSin => QK_MATH_ARCSIN,
        MathFunc::ArcCos => QK_MATH_ARCCOS,
        MathFunc::ArcTan => QK_MATH_ARCTAN,
        MathFunc::Abs => QK_MATH_ABS,
        MathFunc::Ceiling => QK_MATH_CEILING,
        MathFunc::Floor => QK_MATH_FLOOR,
        MathFunc::Mod => QK_MATH_MOD,
        MathFunc::Popcount => QK_MATH_POPCOUNT,
        _ => return Err(QK_STATUS_UNSUPPORTED),
    })
}

pub(crate) fn math_func_to_core(func: QkMathFunc) -> Result<MathFunc, QasmError> {
    Ok(match func {
        QK_MATH_SIN => MathFunc::Sin,
        QK_MATH_COS => MathFunc::Cos,
        QK_MATH_TAN => MathFunc::Tan,
        QK_MATH_EXP => MathFunc::Exp,
        QK_MATH_LN => MathFunc::Ln,
        QK_MATH_SQRT => MathFunc::Sqrt,
        QK_MATH_ARCSIN => MathFunc::ArcSin,
        QK_MATH_ARCCOS => MathFunc::ArcCos,
        QK_MATH_ARCTAN => MathFunc::ArcTan,
        QK_MATH_ABS => MathFunc::Abs,
        QK_MATH_CEILING => MathFunc::Ceiling,
        QK_MATH_FLOOR => MathFunc::Floor,
        QK_MATH_MOD => MathFunc::Mod,
        QK_MATH_POPCOUNT => MathFunc::Popcount,
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkMathFunc value: {other}"
            )));
        }
    })
}

pub(crate) fn to_qasm2_options_to_core(
    raw: &QkToQasm2Options,
) -> Result<ToQasm2Options, QasmError> {
    let u_convention = match raw.u_convention {
        QK_UGATE_QISKIT => Some(UGateConventionKind::Qiskit),
        QK_UGATE_SPEC_SU2 => Some(UGateConventionKind::SpecSu2),
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkUGateConvention value: {other}"
            )));
        }
    };
    Ok(ToQasm2Options {
        u_convention,
        drop_uncontrolled_gphase: raw
            .has_drop_uncontrolled_gphase
            .then_some(raw.drop_uncontrolled_gphase),
        synthesize_standard_gate_defs: raw
            .has_synthesize_standard_gate_defs
            .then_some(raw.synthesize_standard_gate_defs),
        max_statements: raw.has_max_statements.then_some(raw.max_statements),
        max_work: raw.has_max_work.then_some(raw.max_work),
        max_barrier_qubits: raw.has_max_barrier_qubits.then_some(raw.max_barrier_qubits),
        max_bytes: raw.has_max_bytes.then_some(raw.max_bytes),
    })
}

pub(crate) fn to_qasm3_options_to_core(
    raw: &QkToQasm3Options,
) -> Result<ToQasm3Options, QasmError> {
    let version = version_to_core(raw.version)?;
    let input = if raw.has_input {
        Some(match raw.input {
            QK_LIFT_REQUIRE_RESET => LiftInputKind::RequireReset,
            QK_LIFT_HOST_PREPARED => LiftInputKind::HostPrepared,
            QK_LIFT_RESET_TO_ZERO => LiftInputKind::ResetToZero,
            other => {
                return Err(QasmError::invalid_argument(format!(
                    "invalid QkLiftInput value: {other}"
                )));
            }
        })
    } else {
        None
    };
    Ok(ToQasm3Options {
        version,
        input,
        max_bytes: raw.has_max_bytes.then_some(raw.max_bytes),
        max_work: raw.has_max_work.then_some(raw.max_work),
    })
}

pub(crate) fn verify_options_to_core(raw: &QkVerifyOptions) -> VerifyOptionsData {
    VerifyOptionsData {
        max_ops: raw.has_max_ops.then_some(raw.max_ops),
        max_work: raw.has_max_work.then_some(raw.max_work),
        max_operands: raw.has_max_operands.then_some(raw.max_operands),
        max_expr_nodes: raw.has_max_expr_nodes.then_some(raw.max_expr_nodes),
        max_expr_depth: raw.has_max_expr_depth.then_some(raw.max_expr_depth),
        allow_non_finite_const: raw
            .has_allow_non_finite_const
            .then_some(raw.allow_non_finite_const),
    }
}

unsafe fn inline_options_to_core(raw: &QkInlineOptions) -> Result<InlineOptionsData, QasmError> {
    let basis = match raw.basis {
        QK_INLINE_BASIS_ALL_STANDARD => InlineBasisKind::AllStandard,
        QK_INLINE_BASIS_UNIVERSAL_U_CX => InlineBasisKind::UniversalUCx,
        QK_INLINE_BASIS_CUSTOM => {
            if raw.custom_basis_count > 0 && raw.custom_basis_gates.is_null() {
                return Err(QasmError::invalid_argument(
                    "custom_basis_gates is null while custom_basis_count > 0",
                ));
            }
            let mut gates = Vec::new();
            if raw.custom_basis_count > 0 {
                gates
                    .try_reserve_exact(raw.custom_basis_count)
                    .map_err(|_| QasmError::budget("cannot allocate custom basis gate list"))?;
                let slice = unsafe {
                    std::slice::from_raw_parts(raw.custom_basis_gates, raw.custom_basis_count)
                };
                for &g in slice {
                    gates.push(standard_gate_to_core(g)?);
                }
            }
            InlineBasisKind::Custom(gates)
        }
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkInlineBasis value: {other}"
            )));
        }
    };
    Ok(InlineOptionsData {
        basis,
        allow_opaque: raw.has_allow_opaque.then_some(raw.allow_opaque),
        max_inlined_ops: raw.has_max_inlined_ops.then_some(raw.max_inlined_ops),
        max_call_depth: raw.has_max_call_depth.then_some(raw.max_call_depth),
        max_pow_unroll: raw.has_max_pow_unroll.then_some(raw.max_pow_unroll),
        max_generated_exprs: raw
            .has_max_generated_exprs
            .then_some(raw.max_generated_exprs),
        max_work: raw.has_max_work.then_some(raw.max_work),
        prune_unused_gates: raw.has_prune_unused_gates.then_some(raw.prune_unused_gates),
    })
}

// ---------------------------------------------------------------------------
// Options initialization exports
// ---------------------------------------------------------------------------

/// Initializes a caller-allocated [`QkInlineOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer with `opts->struct_size` set to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_inline_options_init(opts: *mut QkInlineOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkVerifyOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer with `opts->struct_size` set to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_verify_options_init(opts: *mut QkVerifyOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkStatsOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer with `opts->struct_size` set to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_stats_options_init(opts: *mut QkStatsOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkToQasm2Options`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer with `opts->struct_size` set to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_to_qasm2_options_init(opts: *mut QkToQasm2Options) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkToQasm3Options`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer with `opts->struct_size` set to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_to_qasm3_options_init(opts: *mut QkToQasm3Options) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

// ---------------------------------------------------------------------------
// Circuit summary, transforms, stats, and export
// ---------------------------------------------------------------------------

/// Returns the total number of logical qubits (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_num_qubits(c: *const QkCircuit) -> u32 {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.num_qubits() }
}

/// Returns the total number of declared classical bits (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_num_clbits(c: *const QkCircuit) -> u64 {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.num_clbits() }
}

/// Returns the coarse execution profile (`QK_PROFILE_PURE_UNITARY` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_profile(c: *const QkCircuit) -> QkIrProfile {
    if c.is_null() {
        return QK_PROFILE_PURE_UNITARY;
    }
    profile_from_core(unsafe { (*c).inner.verified_ir().profile() })
}

/// Returns the capability bitmask (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_capabilities(c: *const QkCircuit) -> QkIrCapabilities {
    if c.is_null() {
        return 0;
    }
    capabilities_from_core(unsafe { (*c).inner.capabilities() })
}

/// Queries the physical hardware qubit binding of `logical_qubit`.
///
/// Returns `QK_STATUS_INVALID_ARGUMENT` if `c` or output pointers are null or
/// `logical_qubit >= num_qubits`. Otherwise returns `QK_STATUS_OK` and sets
/// `*out_has_physical` (`false` when unbound).
///
/// # Safety
/// `c`, `out_has_physical`, and `out_physical` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_physical_qubit(
    c: *const QkCircuit,
    logical_qubit: u32,
    out_has_physical: *mut bool,
    out_physical: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_has_physical.is_null() || out_physical.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        match unsafe { (*c).inner.physical_qubit(logical_qubit) } {
            Ok(Some(phys)) => {
                unsafe {
                    *out_has_physical = true;
                    *out_physical = phys;
                }
                QK_STATUS_OK
            }
            Ok(None) => {
                unsafe {
                    *out_has_physical = false;
                    *out_physical = 0;
                }
                QK_STATUS_OK
            }
            Err(_) => QK_STATUS_INVALID_ARGUMENT,
        }
    })
}

/// Computes syntactic and structural circuit statistics without expanding user gates.
///
/// # Safety
/// `c` and `out_stats` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats(
    c: *const QkCircuit,
    options: *const QkStatsOptions,
    out_stats: *mut *mut QkCircuitStats,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_stats);
        ffi_try_with_err(out_err, || {
            if c.is_null() || out_stats.is_null() {
                return Err(QasmError::invalid_argument(
                    "c and out_stats must not be null",
                ));
            }
            let raw = read_options_struct(options)?;
            let max_work = raw.has_max_work.then_some(raw.max_work);
            let stats = (*c).inner.stats(max_work)?;
            *out_stats = Box::into_raw(Box::new(QkCircuitStats { inner: stats }));
            Ok(())
        })
    }
}

/// Inlines composite user gates and optionally decomposes into a target gate basis.
///
/// # Safety
/// `c` and `out_circuit` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_inline_gates(
    c: *const QkCircuit,
    options: *const QkInlineOptions,
    out_circuit: *mut *mut QkCircuit,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_circuit);
        ffi_try_with_err(out_err, || {
            if c.is_null() || out_circuit.is_null() {
                return Err(QasmError::invalid_argument(
                    "c and out_circuit must not be null",
                ));
            }
            let raw = read_options_struct(options)?;
            let core_opts = inline_options_to_core(&raw)?;
            let inlined = (*c).inner.inline_gates(&core_opts)?;
            *out_circuit = QkCircuit::into_raw(inlined);
            Ok(())
        })
    }
}

/// Lifts and emits a verified circuit as canonical OpenQASM 2.0 source text.
///
/// # Safety
/// `c` and `out_source` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_to_qasm2(
    c: *const QkCircuit,
    options: *const QkToQasm2Options,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if c.is_null() || out_source.is_null() {
                return Err(QasmError::invalid_argument(
                    "c and out_source must not be null",
                ));
            }
            let raw = read_options_struct(options)?;
            let core_opts = to_qasm2_options_to_core(&raw)?;
            let text = (*c).inner.to_qasm2(&core_opts)?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}

/// Lifts and emits a verified circuit as canonical OpenQASM 3.0 / 3.1 source text.
///
/// # Safety
/// `c` and `out_source` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_to_qasm3(
    c: *const QkCircuit,
    options: *const QkToQasm3Options,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if c.is_null() || out_source.is_null() {
                return Err(QasmError::invalid_argument(
                    "c and out_source must not be null",
                ));
            }
            let raw = read_options_struct(options)?;
            let core_opts = to_qasm3_options_to_core(&raw)?;
            let text = (*c).inner.to_qasm3(&core_opts)?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}

/// Frees a [`QkCircuit`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `c` must be `NULL` or a valid pointer returned by a QasmKit C API function and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_free(c: *mut QkCircuit) {
    if c.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(c));
    }));
}

/// Reads the summary fields of a [`QkCircuitStats`] handle.
///
/// # Safety
/// `stats` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_summary(
    stats: *const QkCircuitStats,
    out: *mut QkCircuitStatsSummary,
) -> QkStatus {
    ffi_try_status(|| {
        if stats.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let s = unsafe { &(*stats).inner };
        let (has_exact_depth, exact_depth) = match s.depth {
            DepthEstimate::Exact(d) => (true, d),
            DepthEstimate::Dynamic => (false, 0),
        };
        unsafe {
            *out = QkCircuitStatsSummary {
                num_qubits: s.num_qubits,
                num_qregs: s.num_qregs,
                num_clbits: s.num_clbits,
                num_vars: s.num_vars,
                num_gate_defs: s.num_gate_defs,
                num_opaque_defs: s.num_opaque_defs,
                num_blocks: s.num_blocks,
                total_ops: s.total_ops,
                single_qubit_gates: s.single_qubit_gates,
                two_qubit_gates: s.two_qubit_gates,
                multi_qubit_gates: s.multi_qubit_gates,
                measure_count: s.measure_count,
                reset_count: s.reset_count,
                barrier_count: s.barrier_count,
                control_flow_ops: s.control_flow_ops,
                has_exact_depth,
                exact_depth,
                capabilities: capabilities_from_core(s.capabilities),
                profile: profile_from_core(s.profile),
            };
        }
        QK_STATUS_OK
    })
}

/// Returns the number of non-zero standard gate count entries (`0` if `stats == NULL`).
///
/// # Safety
/// `stats` must be `NULL` or a valid pointer to a [`QkCircuitStats`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_standard_gate_count_len(
    stats: *const QkCircuitStats,
) -> usize {
    if stats.is_null() {
        return 0;
    }
    unsafe { (*stats).inner.standard_gate_counts.len() }
}

/// Reads the `idx`-th `(standard_gate, count)` entry from `stats`.
///
/// # Safety
/// `stats`, `out_gate`, and `out_count` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_standard_gate_count_get(
    stats: *const QkCircuitStats,
    idx: usize,
    out_gate: *mut QkStandardGate,
    out_count: *mut usize,
) -> QkStatus {
    ffi_try_status(|| {
        if stats.is_null() || out_gate.is_null() || out_count.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let s = unsafe { &(*stats).inner };
        let Some(&(gate, count)) = s.standard_gate_counts.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Ok(c_gate) = standard_gate_from_core(gate) else {
            return QK_STATUS_UNSUPPORTED;
        };
        unsafe {
            *out_gate = c_gate;
            *out_count = count;
        }
        QK_STATUS_OK
    })
}

/// Returns the number of non-zero user gate count entries (`0` if `stats == NULL`).
///
/// # Safety
/// `stats` must be `NULL` or a valid pointer to a [`QkCircuitStats`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_user_gate_count_len(
    stats: *const QkCircuitStats,
) -> usize {
    if stats.is_null() {
        return 0;
    }
    unsafe { (*stats).inner.user_gate_counts.len() }
}

/// Reads the `idx`-th `(user_gate_id, count)` entry from `stats`.
///
/// # Safety
/// `stats`, `out_gate_id`, and `out_count` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_user_gate_count_get(
    stats: *const QkCircuitStats,
    idx: usize,
    out_gate_id: *mut u32,
    out_count: *mut usize,
) -> QkStatus {
    ffi_try_status(|| {
        if stats.is_null() || out_gate_id.is_null() || out_count.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let s = unsafe { &(*stats).inner };
        let Some(&(gate_id, count)) = s.user_gate_counts.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_gate_id = gate_id.index() as u32;
            *out_count = count;
        }
        QK_STATUS_OK
    })
}

/// Frees a [`QkCircuitStats`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `stats` must be `NULL` or a valid pointer returned by [`qk_circuit_stats`] and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_stats_free(stats: *mut QkCircuitStats) {
    if stats.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(stats));
    }));
}

// ---------------------------------------------------------------------------
// Zero-allocation flat-table read-only IR traversal
// ---------------------------------------------------------------------------

/// Returns the entry basic block ID of `c` (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_entry_block(c: *const QkCircuit) -> u32 {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().entry().index() as u32 }
}

/// Returns the number of declared quantum registers (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_qreg_count(c: *const QkCircuit) -> usize {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().qregs().len() }
}

/// Reads the `qreg_id`-th quantum register descriptor (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_qreg_get(
    c: *const QkCircuit,
    qreg_id: u32,
    out: *mut QkQregView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(reg) = (unsafe { (*c).inner.verified_ir().qreg(QubitRegId::new(qreg_id)) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkQregView {
                name: QkStrView::from_str(&reg.name),
                offset: reg.offset,
                len: reg.len,
                span: span_from_core(reg.span),
            };
        }
        QK_STATUS_OK
    })
}

/// Returns the number of declared classical variables/registers (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_var_count(c: *const QkCircuit) -> usize {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().vars().len() }
}

/// Reads the `var_id`-th classical variable descriptor (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_var_get(
    c: *const QkCircuit,
    var_id: u32,
    out: *mut QkClassicalVarView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(var) = (unsafe { (*c).inner.verified_ir().var(VarId::new(var_id)) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let (kind, width) = match var.ty {
            ClassicalType::Bit => (QK_CLASSICAL_BIT, 1),
            ClassicalType::BitReg(n) => (QK_CLASSICAL_BIT_REG, n),
            _ => return QK_STATUS_UNSUPPORTED,
        };
        let (has_init, init_expr_id) = match var.init {
            Some(id) => (true, id.index() as u32),
            None => (false, 0),
        };
        unsafe {
            *out = QkClassicalVarView {
                name: QkStrView::from_str(&var.name),
                kind,
                width,
                is_const: var.is_const,
                has_init,
                init_expr_id,
                span: span_from_core(var.span),
            };
        }
        QK_STATUS_OK
    })
}

/// Returns the total number of basic blocks in `c` (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_block_count(c: *const QkCircuit) -> usize {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().blocks().len() }
}

/// Reads the number of operations in `block_id`.
///
/// Returns `QK_STATUS_INVALID_ARGUMENT` if `c` or `out_count` is null or `block_id` is out of range.
///
/// # Safety
/// `c` and `out_count` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_block_op_count(
    c: *const QkCircuit,
    block_id: u32,
    out_count: *mut usize,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_count.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(block) = (unsafe { (*c).inner.verified_ir().block(BlockId::new(block_id)) })
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_count = block.ops.len();
        }
        QK_STATUS_OK
    })
}

fn fill_gate_call_view(
    target: GateTarget,
    modifier_count: usize,
    param_count: usize,
    target_qubit_count: usize,
) -> Result<QkOpGateCallView, QkStatus> {
    let (target_kind, standard_gate, user_gate_id) = match target {
        GateTarget::Standard(g) => (QK_GATE_TARGET_STANDARD, standard_gate_from_core(g)?, 0),
        GateTarget::User(id) => (QK_GATE_TARGET_USER, 0, id.index() as u32),
        _ => return Err(QK_STATUS_UNSUPPORTED),
    };
    Ok(QkOpGateCallView {
        target_kind,
        standard_gate,
        user_gate_id,
        modifier_count,
        param_count,
        target_qubit_count,
    })
}

/// Reads the `op_idx`-th operation in `block_id` (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_block_op_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    out: *mut QkOpView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(block) = (unsafe { (*c).inner.verified_ir().block(BlockId::new(block_id)) })
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(op) = block.ops.get(op_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let view = match op {
            Op::GateCall {
                target,
                modifiers,
                params,
                targets,
                span,
            } => {
                let gate_call = match fill_gate_call_view(
                    *target,
                    modifiers.len(),
                    params.len(),
                    targets.len(),
                ) {
                    Ok(v) => v,
                    Err(st) => return st,
                };
                QkOpView {
                    kind: QK_OP_GATE_CALL,
                    span: span_from_core(*span),
                    payload: QkOpPayload { gate_call },
                }
            }
            Op::Measure {
                qubit,
                target,
                span,
            } => {
                let q = match qubit_operand_to_u32(*qubit) {
                    Ok(v) => v,
                    Err(st) => return st,
                };
                let (has_target, assign_target) = match target {
                    Some(AssignTarget::Var(var_id)) => (
                        true,
                        QkAssignTarget {
                            kind: QK_ASSIGN_VAR,
                            var_id: var_id.index() as u32,
                            bit_index: 0,
                        },
                    ),
                    Some(AssignTarget::Clbit(clbit)) => (
                        true,
                        QkAssignTarget {
                            kind: QK_ASSIGN_CLBIT,
                            var_id: clbit.var.index() as u32,
                            bit_index: clbit.index,
                        },
                    ),
                    Some(_) => return QK_STATUS_UNSUPPORTED,
                    None => (
                        false,
                        QkAssignTarget {
                            kind: QK_ASSIGN_VAR,
                            var_id: 0,
                            bit_index: 0,
                        },
                    ),
                };
                QkOpView {
                    kind: QK_OP_MEASURE,
                    span: span_from_core(*span),
                    payload: QkOpPayload {
                        measure: QkOpMeasureView {
                            qubit: q,
                            has_target,
                            target: assign_target,
                        },
                    },
                }
            }
            Op::Reset { qubit, span } => {
                let q = match qubit_operand_to_u32(*qubit) {
                    Ok(v) => v,
                    Err(st) => return st,
                };
                QkOpView {
                    kind: QK_OP_RESET,
                    span: span_from_core(*span),
                    payload: QkOpPayload {
                        reset: QkOpResetView { qubit: q },
                    },
                }
            }
            Op::Barrier { targets, span } => {
                let (barrier_kind, prefix_count, qubit_count) = match targets {
                    BarrierTargets::All => (QK_BARRIER_ALL, 0, 0),
                    BarrierTargets::Prefix(n) => (QK_BARRIER_PREFIX, *n, 0),
                    BarrierTargets::Qubits(qs) => (QK_BARRIER_QUBITS, 0, qs.len()),
                    _ => return QK_STATUS_UNSUPPORTED,
                };
                QkOpView {
                    kind: QK_OP_BARRIER,
                    span: span_from_core(*span),
                    payload: QkOpPayload {
                        barrier: QkOpBarrierView {
                            barrier_kind,
                            prefix_count,
                            qubit_count,
                        },
                    },
                }
            }
            Op::If {
                condition,
                then_block,
                else_block,
                span,
            } => {
                let (has_else_block, else_block_id) = match else_block {
                    Some(b) => (true, b.index() as u32),
                    None => (false, 0),
                };
                QkOpView {
                    kind: QK_OP_IF,
                    span: span_from_core(*span),
                    payload: QkOpPayload {
                        if_op: QkOpIfView {
                            condition_expr_id: condition.index() as u32,
                            then_block_id: then_block.index() as u32,
                            has_else_block,
                            else_block_id,
                        },
                    },
                }
            }
            _ => return QK_STATUS_UNSUPPORTED,
        };
        unsafe {
            *out = view;
        }
        QK_STATUS_OK
    })
}

fn fill_modifier_view<Q>(modifier: &Modifier<Q>) -> Result<QkModifierView, QkStatus> {
    Ok(match modifier {
        Modifier::Inv => QkModifierView {
            kind: QK_MODIFIER_INV,
            pow_exponent: QkParam {
                kind: QK_PARAM_FLOAT,
                float_value: 0.0,
                expr_id: 0,
            },
            control_count: 0,
        },
        Modifier::Pow(param) => QkModifierView {
            kind: QK_MODIFIER_POW,
            pow_exponent: param_from_core(*param),
            control_count: 0,
        },
        Modifier::Controls(ctrls) => QkModifierView {
            kind: QK_MODIFIER_CONTROLS,
            pow_exponent: QkParam {
                kind: QK_PARAM_FLOAT,
                float_value: 0.0,
                expr_id: 0,
            },
            control_count: ctrls.len(),
        },
        _ => return Err(QK_STATUS_UNSUPPORTED),
    })
}

/// Reads the `param_idx`-th parameter of a top-level `QK_OP_GATE_CALL`.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_op_param_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    param_idx: usize,
    out: *mut QkParam,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(Op::GateCall { params, .. }) = (unsafe {
            (*c).inner
                .verified_ir()
                .block(BlockId::new(block_id))
                .and_then(|b| b.ops.get(op_idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&param) = params.get(param_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = param_from_core(param);
        }
        QK_STATUS_OK
    })
}

/// Reads the `target_idx`-th bare target logical qubit of a top-level `QK_OP_GATE_CALL`.
///
/// # Safety
/// `c` and `out_qubit` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_op_target_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    target_idx: usize,
    out_qubit: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_qubit.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(Op::GateCall { targets, .. }) = (unsafe {
            (*c).inner
                .verified_ir()
                .block(BlockId::new(block_id))
                .and_then(|b| b.ops.get(op_idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&target) = targets.get(target_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Ok(q) = qubit_operand_to_u32(target) else {
            return QK_STATUS_UNSUPPORTED;
        };
        unsafe {
            *out_qubit = q;
        }
        QK_STATUS_OK
    })
}

/// Reads the `idx`-th explicit logical qubit of a top-level `QK_OP_BARRIER` (`QK_BARRIER_QUBITS`).
///
/// # Safety
/// `c` and `out_qubit` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_op_barrier_qubit_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    idx: usize,
    out_qubit: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_qubit.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(Op::Barrier {
            targets: BarrierTargets::Qubits(qs),
            ..
        }) = (unsafe {
            (*c).inner
                .verified_ir()
                .block(BlockId::new(block_id))
                .and_then(|b| b.ops.get(op_idx))
        })
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&target) = qs.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Ok(q) = qubit_operand_to_u32(target) else {
            return QK_STATUS_UNSUPPORTED;
        };
        unsafe {
            *out_qubit = q;
        }
        QK_STATUS_OK
    })
}

/// Reads the `mod_idx`-th modifier of a top-level `QK_OP_GATE_CALL`.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_op_modifier_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    mod_idx: usize,
    out: *mut QkModifierView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(Op::GateCall { modifiers, .. }) = (unsafe {
            (*c).inner
                .verified_ir()
                .block(BlockId::new(block_id))
                .and_then(|b| b.ops.get(op_idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(modifier) = modifiers.get(mod_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        match fill_modifier_view(modifier) {
            Ok(v) => {
                unsafe {
                    *out = v;
                }
                QK_STATUS_OK
            }
            Err(st) => st,
        }
    })
}

/// Reads the `ctrl_idx`-th control qubit of a `QK_MODIFIER_CONTROLS` modifier on a top-level `QK_OP_GATE_CALL`.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_op_modifier_control_get(
    c: *const QkCircuit,
    block_id: u32,
    op_idx: usize,
    mod_idx: usize,
    ctrl_idx: usize,
    out: *mut QkControl,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(Op::GateCall { modifiers, .. }) = (unsafe {
            (*c).inner
                .verified_ir()
                .block(BlockId::new(block_id))
                .and_then(|b| b.ops.get(op_idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(Modifier::Controls(ctrls)) = modifiers.get(mod_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(ctrl) = ctrls.get(ctrl_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Ok(q) = qubit_operand_to_u32(ctrl.qubit) else {
            return QK_STATUS_UNSUPPORTED;
        };
        unsafe {
            *out = QkControl {
                qubit: q,
                value: ctrl.value,
            };
        }
        QK_STATUS_OK
    })
}

// ---------------------------------------------------------------------------
// User gate definitions & gate body operations
// ---------------------------------------------------------------------------

/// Returns the number of user-defined composite and opaque gates (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_def_count(c: *const QkCircuit) -> usize {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().gates().len() }
}

/// Reads the `gate_id`-th user gate declaration (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_def_get(
    c: *const QkCircuit,
    gate_id: u32,
    out: *mut QkGateDefView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(def) = (unsafe { (*c).inner.verified_ir().gate(GateId::new(gate_id)) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let (kind, body_op_count) = match &def.kind {
            GateDefKind::Composite { body } => (QK_GATE_DEF_COMPOSITE, body.len()),
            GateDefKind::Opaque => (QK_GATE_DEF_OPAQUE, 0),
            _ => return QK_STATUS_UNSUPPORTED,
        };
        unsafe {
            *out = QkGateDefView {
                name: QkStrView::from_str(&def.name),
                kind,
                param_count: def.params.len(),
                qubit_count: def.qubits.len(),
                body_op_count,
                span: span_from_core(def.span),
            };
        }
        QK_STATUS_OK
    })
}

/// Reads the `idx`-th formal parameter name of a user gate definition.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_def_param_name(
    c: *const QkCircuit,
    gate_id: u32,
    idx: usize,
    out: *mut QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(name) = (unsafe {
            (*c).inner
                .verified_ir()
                .gate(GateId::new(gate_id))
                .and_then(|g| g.params.get(idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkStrView::from_str(name);
        }
        QK_STATUS_OK
    })
}

/// Reads the `idx`-th formal qubit name of a user gate definition.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_def_qubit_name(
    c: *const QkCircuit,
    gate_id: u32,
    idx: usize,
    out: *mut QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(name) = (unsafe {
            (*c).inner
                .verified_ir()
                .gate(GateId::new(gate_id))
                .and_then(|g| g.qubits.get(idx))
        }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkStrView::from_str(name);
        }
        QK_STATUS_OK
    })
}

fn get_gate_body_op(c: &QkCircuit, gate_id: u32, body_op_idx: usize) -> Option<&GateBodyOp> {
    let def = c.inner.verified_ir().gate(GateId::new(gate_id))?;
    match &def.kind {
        GateDefKind::Composite { body } => body.get(body_op_idx),
        _ => None,
    }
}

/// Reads the `body_op_idx`-th operation in a composite gate's body (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    out: *mut QkGateBodyOpView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(op) = get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let view = match op {
            GateBodyOp::GateCall {
                target,
                modifiers,
                params,
                targets,
                span,
            } => {
                let gate_call = match fill_gate_call_view(
                    *target,
                    modifiers.len(),
                    params.len(),
                    targets.len(),
                ) {
                    Ok(v) => v,
                    Err(st) => return st,
                };
                QkGateBodyOpView {
                    kind: QK_GATE_BODY_OP_GATE_CALL,
                    span: span_from_core(*span),
                    payload: QkGateBodyOpPayload { gate_call },
                }
            }
            GateBodyOp::Barrier { targets, span } => {
                let (all_params, qubit_count) = match targets {
                    GateBarrierTargets::AllParams => (true, 0),
                    GateBarrierTargets::Qubits(qs) => (false, qs.len()),
                    _ => return QK_STATUS_UNSUPPORTED,
                };
                QkGateBodyOpView {
                    kind: QK_GATE_BODY_OP_BARRIER,
                    span: span_from_core(*span),
                    payload: QkGateBodyOpPayload {
                        barrier: QkGateBodyBarrierView {
                            all_params,
                            qubit_count,
                        },
                    },
                }
            }
            _ => return QK_STATUS_UNSUPPORTED,
        };
        unsafe {
            *out = view;
        }
        QK_STATUS_OK
    })
}

/// Reads the `param_idx`-th parameter of a composite gate body `GateCall`.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_param_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    param_idx: usize,
    out: *mut QkParam,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(GateBodyOp::GateCall { params, .. }) =
            get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx)
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&param) = params.get(param_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = param_from_core(param);
        }
        QK_STATUS_OK
    })
}

/// Reads the `target_idx`-th formal qubit ID of a composite gate body `GateCall`.
///
/// # Safety
/// `c` and `out_gate_qubit` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_target_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    target_idx: usize,
    out_gate_qubit: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_gate_qubit.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(GateBodyOp::GateCall { targets, .. }) =
            get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx)
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&q) = targets.get(target_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_gate_qubit = q.index() as u32;
        }
        QK_STATUS_OK
    })
}

/// Reads the `mod_idx`-th modifier of a composite gate body `GateCall`.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_modifier_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    mod_idx: usize,
    out: *mut QkModifierView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(GateBodyOp::GateCall { modifiers, .. }) =
            get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx)
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(modifier) = modifiers.get(mod_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        match fill_modifier_view(modifier) {
            Ok(v) => {
                unsafe {
                    *out = v;
                }
                QK_STATUS_OK
            }
            Err(st) => st,
        }
    })
}

/// Reads the `ctrl_idx`-th formal control qubit of a composite gate body modifier.
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_modifier_control_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    mod_idx: usize,
    ctrl_idx: usize,
    out: *mut QkControl,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(GateBodyOp::GateCall { modifiers, .. }) =
            get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx)
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(Modifier::Controls(ctrls)) = modifiers.get(mod_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(ctrl) = ctrls.get(ctrl_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkControl {
                qubit: ctrl.qubit.index() as u32,
                value: ctrl.value,
            };
        }
        QK_STATUS_OK
    })
}

/// Reads the `idx`-th explicit formal qubit ID of a composite gate body `Barrier`.
///
/// # Safety
/// `c` and `out_gate_qubit` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_gate_body_op_barrier_qubit_get(
    c: *const QkCircuit,
    gate_id: u32,
    body_op_idx: usize,
    idx: usize,
    out_gate_qubit: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_gate_qubit.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(GateBodyOp::Barrier {
            targets: GateBarrierTargets::Qubits(qs),
            ..
        }) = get_gate_body_op(unsafe { &*c }, gate_id, body_op_idx)
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&q) = qs.get(idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_gate_qubit = q.index() as u32;
        }
        QK_STATUS_OK
    })
}

// ---------------------------------------------------------------------------
// Expression pool read-only access & bigint conversion
// ---------------------------------------------------------------------------

/// Returns the number of expression nodes in the circuit's expression pool (`0` if `c == NULL`).
///
/// # Safety
/// `c` must be `NULL` or a valid pointer to a [`QkCircuit`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_expr_count(c: *const QkCircuit) -> usize {
    if c.is_null() {
        return 0;
    }
    unsafe { (*c).inner.verified_ir().exprs().len() }
}

/// Reads the `expr_id`-th expression node (zero-allocation).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_expr_get(
    c: *const QkCircuit,
    expr_id: u32,
    out: *mut QkExprView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(node) = (unsafe { (*c).inner.verified_ir().expr(ExprId::new(expr_id)) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let view = match node {
            ExprNode::Bool(v, span) => QkExprView {
                kind: QK_EXPR_BOOL,
                span: span_from_core(*span),
                payload: QkExprPayload { bool_value: *v },
            },
            ExprNode::UnsignedInt(u, span) => {
                let (fits_u64, u64_value) = match u.to_u64() {
                    Some(v) => (true, v),
                    None => (false, 0),
                };
                QkExprView {
                    kind: QK_EXPR_UNSIGNED_INT,
                    span: span_from_core(*span),
                    payload: QkExprPayload {
                        uint_value: QkExprUnsignedIntView {
                            fits_u64,
                            u64_value,
                        },
                    },
                }
            }
            ExprNode::Int(v, span) => QkExprView {
                kind: QK_EXPR_INT,
                span: span_from_core(*span),
                payload: QkExprPayload { int_value: *v },
            },
            ExprNode::Float(v, span) => QkExprView {
                kind: QK_EXPR_FLOAT,
                span: span_from_core(*span),
                payload: QkExprPayload { float_value: *v },
            },
            ExprNode::Pi(span) => QkExprView {
                kind: QK_EXPR_PI,
                span: span_from_core(*span),
                payload: QkExprPayload { float_value: 0.0 },
            },
            ExprNode::Var(var_id, span) => QkExprView {
                kind: QK_EXPR_VAR,
                span: span_from_core(*span),
                payload: QkExprPayload {
                    var_id: var_id.index() as u32,
                },
            },
            ExprNode::Clbit(clbit, span) => QkExprView {
                kind: QK_EXPR_CLBIT,
                span: span_from_core(*span),
                payload: QkExprPayload {
                    clbit: QkExprClbitView {
                        var_id: clbit.var.index() as u32,
                        bit_index: clbit.index,
                    },
                },
            },
            ExprNode::GateParam(param_id, span) => QkExprView {
                kind: QK_EXPR_GATE_PARAM,
                span: span_from_core(*span),
                payload: QkExprPayload {
                    gate_param_index: param_id.index() as u32,
                },
            },
            ExprNode::Unary { op, operand, span } => {
                let Ok(c_op) = unary_op_from_core(*op) else {
                    return QK_STATUS_UNSUPPORTED;
                };
                QkExprView {
                    kind: QK_EXPR_UNARY,
                    span: span_from_core(*span),
                    payload: QkExprPayload {
                        unary: QkExprUnaryView {
                            op: c_op,
                            operand_expr_id: operand.index() as u32,
                        },
                    },
                }
            }
            ExprNode::Binary { op, lhs, rhs, span } => {
                let Ok(c_op) = binary_op_from_core(*op) else {
                    return QK_STATUS_UNSUPPORTED;
                };
                QkExprView {
                    kind: QK_EXPR_BINARY,
                    span: span_from_core(*span),
                    payload: QkExprPayload {
                        binary: QkExprBinaryView {
                            op: c_op,
                            lhs_expr_id: lhs.index() as u32,
                            rhs_expr_id: rhs.index() as u32,
                        },
                    },
                }
            }
            ExprNode::MathCall { func, args, span } => {
                let Ok(c_func) = math_func_from_core(*func) else {
                    return QK_STATUS_UNSUPPORTED;
                };
                QkExprView {
                    kind: QK_EXPR_MATH_CALL,
                    span: span_from_core(*span),
                    payload: QkExprPayload {
                        math_call: QkExprMathCallView {
                            func: c_func,
                            arg_count: args.len(),
                        },
                    },
                }
            }
            _ => return QK_STATUS_UNSUPPORTED,
        };
        unsafe {
            *out = view;
        }
        QK_STATUS_OK
    })
}

/// Zero-allocation primary view of an `QK_EXPR_UNSIGNED_INT` literal's canonical
/// base-10 ASCII digits (borrowed from `c`).
///
/// # Safety
/// `c` and `out` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_expr_uint_decimal_view(
    c: *const QkCircuit,
    expr_id: u32,
    out: *mut QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(ExprNode::UnsignedInt(u, _)) =
            (unsafe { (*c).inner.verified_ir().expr(ExprId::new(expr_id)) })
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out = QkStrView::from_str(u.as_str());
        }
        QK_STATUS_OK
    })
}

/// Fallible, work-budgeted conversion of an `QK_EXPR_UNSIGNED_INT` literal into
/// little-endian `uint64_t` limbs.
///
/// Protocol:
/// - Always writes the required limb count (`>= 1`) into `*out_total_limbs` when conversion succeeds.
/// - If `buf_len < *out_total_limbs` (including `out_buf == NULL && buf_len == 0` size query),
///   returns `QK_STATUS_BUFFER_TOO_SMALL` and performs **no writes** to `out_buf`.
/// - If `buf_len > 0 && out_buf == NULL`, returns `QK_STATUS_INVALID_ARGUMENT`.
///
/// # Safety
/// - `c` and `out_total_limbs` must be valid pointers.
/// - If `buf_len > 0`, `out_buf` must point to `buf_len` writable `u64` elements.
/// - `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_expr_uint_to_limbs_le(
    c: *const QkCircuit,
    expr_id: u32,
    out_buf: *mut u64,
    buf_len: usize,
    out_total_limbs: *mut usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        super::clear_out_err(out_err);
        let res = catch_unwind(AssertUnwindSafe(|| -> Result<QkStatus, QasmError> {
            if c.is_null() || out_total_limbs.is_null() {
                return Err(QasmError::invalid_argument(
                    "c and out_total_limbs must not be null",
                ));
            }
            if buf_len > 0 && out_buf.is_null() {
                return Err(QasmError::invalid_argument(
                    "out_buf is null while buf_len > 0",
                ));
            }
            let Some(ExprNode::UnsignedInt(u, _)) =
                (*c).inner.verified_ir().expr(ExprId::new(expr_id))
            else {
                return Err(QasmError::invalid_argument(format!(
                    "expr_id {expr_id} is invalid or not an UnsignedInt expression"
                )));
            };
            let limbs = decimal_to_limbs_le(u.as_str(), DEFAULT_BIGINT_LIMB_WORK_BUDGET)?;
            *out_total_limbs = limbs.len();
            if buf_len < limbs.len() {
                return Ok(QK_STATUS_BUFFER_TOO_SMALL);
            }
            ptr::copy_nonoverlapping(limbs.as_ptr(), out_buf, limbs.len());
            Ok(QK_STATUS_OK)
        }));
        match res {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => super::write_out_err(out_err, err),
            Err(payload) => {
                let err = QasmError::internal_panic(super::panic_payload_message(payload));
                super::write_out_err(out_err, err)
            }
        }
    }
}

/// Reads the `arg_idx`-th argument expression ID of an `QK_EXPR_MATH_CALL` expression.
///
/// # Safety
/// `c` and `out_arg_expr_id` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_expr_call_arg_get(
    c: *const QkCircuit,
    expr_id: u32,
    arg_idx: usize,
    out_arg_expr_id: *mut u32,
) -> QkStatus {
    ffi_try_status(|| {
        if c.is_null() || out_arg_expr_id.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Some(ExprNode::MathCall { args, .. }) =
            (unsafe { (*c).inner.verified_ir().expr(ExprId::new(expr_id)) })
        else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let Some(&arg) = args.get(arg_idx) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *out_arg_expr_id = arg.index() as u32;
        }
        QK_STATUS_OK
    })
}
