//! Full programmatic IR circuit builder C11 ABI (`QkCircuitBuilder`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use qasmkit_common::{Span, UnsignedInt};
use qasmkit_ir::{
    AssignTarget, BarrierTargets, BlockId, ClassicalType, ClbitRef, Control, ExprId, ExprNode,
    GateBarrierTargets, GateId, GateParamId, GateQubitId, GateTarget, Modifier, Param, QubitId,
    QubitOperand, VarId,
};

use crate::core::QasmError;
use crate::core::ir::CircuitBuilder;

use super::ir::{
    QK_ASSIGN_CLBIT, QK_ASSIGN_VAR, QK_BARRIER_ALL, QK_BARRIER_PREFIX, QK_BARRIER_QUBITS,
    QK_CLASSICAL_BIT, QK_CLASSICAL_BIT_REG, QK_GATE_TARGET_STANDARD, QK_GATE_TARGET_USER,
    QK_MODIFIER_CONTROLS, QK_MODIFIER_INV, QK_MODIFIER_POW, QkAssignTarget, QkBarrierKind,
    QkBinaryOp, QkCircuit, QkClassicalTypeKind, QkGateTargetKind, QkMathFunc, QkModifierInput,
    QkParam, QkStandardGate, QkUnaryOp, QkVerifyOptions, binary_op_to_core, math_func_to_core,
    param_to_core, standard_gate_to_core, unary_op_to_core, verify_options_to_core,
};
use super::{
    QkError, QkStatus, QkStrView, clear_out_ptr, ffi_try_with_err, read_options_struct,
    str_view_to_str,
};

/// Opaque mutable handle for incremental programmatic IR construction.
///
/// Exclusive-mutable (not thread-safe). Call [`qk_circuit_builder_build`] to
/// produce an immutable verified [`QkCircuit`]; building does not consume the
/// builder.
pub struct QkCircuitBuilder {
    inner: CircuitBuilder,
}

unsafe fn read_str_view_array(
    ptr: *const QkStrView,
    count: usize,
    name: &str,
) -> Result<Vec<String>, QasmError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(QasmError::invalid_argument(format!(
            "{name} is null while count > 0"
        )));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| QasmError::budget(format!("cannot allocate {name} buffer")))?;
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    for &view in slice {
        let s = unsafe { str_view_to_str(view)? };
        out.push(s.to_string());
    }
    Ok(out)
}

unsafe fn read_u32_array(ptr: *const u32, count: usize, name: &str) -> Result<Vec<u32>, QasmError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(QasmError::invalid_argument(format!(
            "{name} is null while count > 0"
        )));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| QasmError::budget(format!("cannot allocate {name} buffer")))?;
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    out.extend_from_slice(slice);
    Ok(out)
}

unsafe fn read_params_array(ptr: *const QkParam, count: usize) -> Result<Vec<Param>, QasmError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(QasmError::invalid_argument(
            "params is null while param_count > 0",
        ));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| QasmError::budget("cannot allocate params buffer"))?;
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    for &p in slice {
        out.push(param_to_core(p)?);
    }
    Ok(out)
}

unsafe fn read_modifiers_array<Q>(
    ptr: *const QkModifierInput,
    count: usize,
    map_qubit: impl Fn(u32) -> Q,
) -> Result<Vec<Modifier<Q>>, QasmError> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(QasmError::invalid_argument(
            "modifiers is null while modifier_count > 0",
        ));
    }
    let mut out = Vec::new();
    out.try_reserve_exact(count)
        .map_err(|_| QasmError::budget("cannot allocate modifiers buffer"))?;
    let slice = unsafe { std::slice::from_raw_parts(ptr, count) };
    for m in slice {
        match m.kind {
            QK_MODIFIER_INV => out.push(Modifier::Inv),
            QK_MODIFIER_POW => out.push(Modifier::Pow(param_to_core(m.pow_exponent)?)),
            QK_MODIFIER_CONTROLS => {
                if m.control_count > 0 && m.controls.is_null() {
                    return Err(QasmError::invalid_argument(
                        "modifier controls is null while control_count > 0",
                    ));
                }
                let mut ctrls = Vec::new();
                ctrls
                    .try_reserve_exact(m.control_count)
                    .map_err(|_| QasmError::budget("cannot allocate modifier controls buffer"))?;
                if m.control_count > 0 {
                    let cslice = unsafe { std::slice::from_raw_parts(m.controls, m.control_count) };
                    for c in cslice {
                        ctrls.push(Control::new(map_qubit(c.qubit), c.value));
                    }
                }
                out.push(Modifier::Controls(ctrls));
            }
            other => {
                return Err(QasmError::invalid_argument(format!(
                    "invalid QkModifierKind value: {other}"
                )));
            }
        }
    }
    Ok(out)
}

fn gate_target_to_core(
    target_kind: QkGateTargetKind,
    std_gate: QkStandardGate,
    user_gate_id: u32,
) -> Result<GateTarget, QasmError> {
    match target_kind {
        QK_GATE_TARGET_STANDARD => Ok(GateTarget::Standard(standard_gate_to_core(std_gate)?)),
        QK_GATE_TARGET_USER => Ok(GateTarget::User(GateId::new(user_gate_id))),
        other => Err(QasmError::invalid_argument(format!(
            "invalid QkGateTargetKind value: {other}"
        ))),
    }
}

/// Allocates a new empty [`QkCircuitBuilder`] containing one entry block (`block_id == 0`).
///
/// # Safety
/// `out_builder` must be a valid writable pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_new(
    out_builder: *mut *mut QkCircuitBuilder,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_builder);
        ffi_try_with_err(out_err, || {
            if out_builder.is_null() {
                return Err(QasmError::invalid_argument("out_builder must not be null"));
            }
            *out_builder = Box::into_raw(Box::new(QkCircuitBuilder {
                inner: CircuitBuilder::new(),
            }));
            Ok(())
        })
    }
}

/// Frees a [`QkCircuitBuilder`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `b` must be `NULL` or a valid pointer returned by [`qk_circuit_builder_new`] and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_free(b: *mut QkCircuitBuilder) {
    if b.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(b));
    }));
}

/// Declares a quantum register of length `len` and writes its `qreg_id` to `*out_qreg_id`.
///
/// # Safety
/// `b` and `out_qreg_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_add_qreg(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    len: u32,
    out_qreg_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_qreg_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_qreg_id must not be null",
                ));
            }
            let reg_name = str_view_to_str(name)?;
            *out_qreg_id = (*b).inner.add_qreg(reg_name, len)?;
            Ok(())
        })
    }
}

/// Resolves `(qreg_id, index)` to a logical qubit ID (`QubitId`).
///
/// # Safety
/// `b` and `out_qubit_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_qubit(
    b: *const QkCircuitBuilder,
    qreg_id: u32,
    index: u32,
    out_qubit_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_qubit_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_qubit_id must not be null",
                ));
            }
            *out_qubit_id = (*b).inner.qubit(qreg_id, index)?;
            Ok(())
        })
    }
}

/// Binds a logical qubit to a physical hardware qubit index.
///
/// # Safety
/// `b` must be a valid pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_bind_physical_qubit(
    b: *mut QkCircuitBuilder,
    logical_qubit: u32,
    physical_qubit: u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            (*b).inner
                .bind_physical_qubit(logical_qubit, physical_qubit)
        })
    }
}

/// Declares a mutable scalar classical bit variable.
///
/// # Safety
/// `b` and `out_var_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_add_bit(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    out_var_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_var_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_var_id must not be null",
                ));
            }
            let var_name = str_view_to_str(name)?;
            *out_var_id = (*b).inner.add_bit(var_name)?;
            Ok(())
        })
    }
}

/// Declares a mutable classical bit register of length `len`.
///
/// # Safety
/// `b` and `out_var_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_add_bit_reg(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    len: u32,
    out_var_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_var_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_var_id must not be null",
                ));
            }
            let var_name = str_view_to_str(name)?;
            *out_var_id = (*b).inner.add_bit_reg(var_name, len)?;
            Ok(())
        })
    }
}

/// Declares a classical variable with explicit type, `const` qualifier, and optional initializer.
///
/// # Safety
/// `b` and `out_var_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_add_var(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    kind: QkClassicalTypeKind,
    width: u32,
    is_const: bool,
    has_init: bool,
    init_expr_id: u32,
    out_var_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_var_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_var_id must not be null",
                ));
            }
            let var_name = str_view_to_str(name)?;
            let ty = match kind {
                QK_CLASSICAL_BIT => ClassicalType::Bit,
                QK_CLASSICAL_BIT_REG => ClassicalType::BitReg(width),
                other => {
                    return Err(QasmError::invalid_argument(format!(
                        "invalid QkClassicalTypeKind value: {other}"
                    )));
                }
            };
            let init = has_init.then_some(init_expr_id);
            *out_var_id = (*b).inner.add_var(var_name, ty, is_const, init)?;
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// Expression pool builders (all 11 ExprNode kinds)
// ---------------------------------------------------------------------------

/// Appends a boolean literal expression node (`ExprNode::Bool`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_bool(
    b: *mut QkCircuitBuilder,
    value: bool,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::Bool(value, Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends an arbitrary-width unsigned integer literal expression node (`ExprNode::UnsignedInt`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_uint_decimal(
    b: *mut QkCircuitBuilder,
    decimal: QkStrView,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            let text = str_view_to_str(decimal)?;
            let uint = UnsignedInt::from_decimal_str(text).ok_or_else(|| {
                QasmError::invalid_argument(format!("invalid unsigned decimal literal: `{text}`"))
            })?;
            *out_expr_id = (*b)
                .inner
                .add_expr(ExprNode::UnsignedInt(uint, Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends a signed 64-bit integer literal expression node (`ExprNode::Int`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_int(
    b: *mut QkCircuitBuilder,
    value: i64,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::Int(value, Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends a double-precision float literal expression node (`ExprNode::Float`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_float(
    b: *mut QkCircuitBuilder,
    value: f64,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::Float(value, Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends a `pi` constant expression node (`ExprNode::Pi`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_pi(
    b: *mut QkCircuitBuilder,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::Pi(Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends a classical variable reference expression node (`ExprNode::Var`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_var(
    b: *mut QkCircuitBuilder,
    var_id: u32,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b)
                .inner
                .add_expr(ExprNode::Var(VarId::new(var_id), Span::DUMMY))?;
            Ok(())
        })
    }
}

/// Appends a single classical bit reference expression node (`ExprNode::Clbit`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_clbit(
    b: *mut QkCircuitBuilder,
    var_id: u32,
    bit_index: u32,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::Clbit(
                ClbitRef::new(VarId::new(var_id), bit_index),
                Span::DUMMY,
            ))?;
            Ok(())
        })
    }
}

/// Appends a formal gate parameter reference expression node (`ExprNode::GateParam`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_gate_param(
    b: *mut QkCircuitBuilder,
    param_index: u32,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            *out_expr_id = (*b).inner.add_expr(ExprNode::GateParam(
                GateParamId::new(param_index),
                Span::DUMMY,
            ))?;
            Ok(())
        })
    }
}

/// Appends a unary operator expression node (`ExprNode::Unary`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_unary(
    b: *mut QkCircuitBuilder,
    op: QkUnaryOp,
    operand_expr_id: u32,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            let core_op = unary_op_to_core(op)?;
            *out_expr_id = (*b).inner.add_expr(ExprNode::Unary {
                op: core_op,
                operand: ExprId::new(operand_expr_id),
                span: Span::DUMMY,
            })?;
            Ok(())
        })
    }
}

/// Appends a binary operator expression node (`ExprNode::Binary`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_binary(
    b: *mut QkCircuitBuilder,
    op: QkBinaryOp,
    lhs_expr_id: u32,
    rhs_expr_id: u32,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            let core_op = binary_op_to_core(op)?;
            *out_expr_id = (*b).inner.add_expr(ExprNode::Binary {
                op: core_op,
                lhs: ExprId::new(lhs_expr_id),
                rhs: ExprId::new(rhs_expr_id),
                span: Span::DUMMY,
            })?;
            Ok(())
        })
    }
}

/// Appends a built-in math function call expression node (`ExprNode::MathCall`).
///
/// # Safety
/// `b` and `out_expr_id` must be valid pointers; `arg_expr_ids` may be `NULL` only when `arg_count == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_expr_math_call(
    b: *mut QkCircuitBuilder,
    func: QkMathFunc,
    arg_expr_ids: *const u32,
    arg_count: usize,
    out_expr_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_expr_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_expr_id must not be null",
                ));
            }
            let core_func = math_func_to_core(func)?;
            let raw_args = read_u32_array(arg_expr_ids, arg_count, "arg_expr_ids")?;
            let args = raw_args.into_iter().map(ExprId::new).collect();
            *out_expr_id = (*b).inner.add_expr(ExprNode::MathCall {
                func: core_func,
                args,
                span: Span::DUMMY,
            })?;
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// Custom gate definitions (opaque and composite)
// ---------------------------------------------------------------------------

/// Declares an opaque user gate with the given formal parameter and qubit names.
///
/// # Safety
/// `b` and `out_gate_id` must be valid pointers; array pointers may be `NULL` only when their counts are `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_declare_opaque_gate(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    param_names: *const QkStrView,
    param_count: usize,
    qubit_names: *const QkStrView,
    qubit_count: usize,
    out_gate_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_gate_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_gate_id must not be null",
                ));
            }
            let gate_name = str_view_to_str(name)?;
            let params = read_str_view_array(param_names, param_count, "param_names")?;
            let qubits = read_str_view_array(qubit_names, qubit_count, "qubit_names")?;
            *out_gate_id = (*b).inner.declare_opaque_gate(gate_name, params, qubits)?;
            Ok(())
        })
    }
}

/// Declares a composite user gate with an initially empty body.
///
/// # Safety
/// `b` and `out_gate_id` must be valid pointers; array pointers may be `NULL` only when their counts are `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_begin_composite_gate(
    b: *mut QkCircuitBuilder,
    name: QkStrView,
    param_names: *const QkStrView,
    param_count: usize,
    qubit_names: *const QkStrView,
    qubit_count: usize,
    out_gate_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_gate_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_gate_id must not be null",
                ));
            }
            let gate_name = str_view_to_str(name)?;
            let params = read_str_view_array(param_names, param_count, "param_names")?;
            let qubits = read_str_view_array(qubit_names, qubit_count, "qubit_names")?;
            *out_gate_id = (*b).inner.begin_composite_gate(gate_name, params, qubits)?;
            Ok(())
        })
    }
}

/// Appends a gate call operation to a composite gate's body.
///
/// # Safety
/// `b` must be a valid pointer; array pointers may be `NULL` only when their counts are `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_gate_body_add_gate(
    b: *mut QkCircuitBuilder,
    gate_id: u32,
    target_kind: QkGateTargetKind,
    std_gate: QkStandardGate,
    user_gate_id: u32,
    modifiers: *const QkModifierInput,
    modifier_count: usize,
    params: *const QkParam,
    param_count: usize,
    gate_qubit_ids: *const u32,
    target_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let target = gate_target_to_core(target_kind, std_gate, user_gate_id)?;
            let mods = read_modifiers_array(modifiers, modifier_count, GateQubitId::new)?;
            let core_params = read_params_array(params, param_count)?;
            let raw_targets = read_u32_array(gate_qubit_ids, target_count, "gate_qubit_ids")?;
            let targets = raw_targets.into_iter().map(GateQubitId::new).collect();
            (*b).inner
                .gate_body_add_gate(gate_id, target, mods, core_params, targets)
        })
    }
}

/// Appends a barrier operation to a composite gate's body.
///
/// # Safety
/// `b` must be a valid pointer; `gate_qubit_ids` may be `NULL` when `all_params == true` or `qubit_count == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_gate_body_add_barrier(
    b: *mut QkCircuitBuilder,
    gate_id: u32,
    all_params: bool,
    gate_qubit_ids: *const u32,
    qubit_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let targets = if all_params {
                GateBarrierTargets::AllParams
            } else {
                let raw = read_u32_array(gate_qubit_ids, qubit_count, "gate_qubit_ids")?;
                GateBarrierTargets::Qubits(raw.into_iter().map(GateQubitId::new).collect())
            };
            (*b).inner.gate_body_add_barrier(gate_id, targets)
        })
    }
}

// ---------------------------------------------------------------------------
// Blocks & top-level operations
// ---------------------------------------------------------------------------

/// Returns the entry basic block ID (`0` if `b == NULL`).
///
/// # Safety
/// `b` must be `NULL` or a valid pointer to a [`QkCircuitBuilder`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_entry_block(b: *const QkCircuitBuilder) -> u32 {
    if b.is_null() {
        return 0;
    }
    unsafe { (*b).inner.entry_block() }
}

/// Allocates a new empty basic block and writes its `block_id` to `*out_block_id`.
///
/// # Safety
/// `b` and `out_block_id` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_add_block(
    b: *mut QkCircuitBuilder,
    out_block_id: *mut u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_block_id.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_block_id must not be null",
                ));
            }
            *out_block_id = (*b).inner.add_block()?;
            Ok(())
        })
    }
}

/// Appends a gate call operation to `block_id`.
///
/// # Safety
/// `b` must be a valid pointer; array pointers may be `NULL` only when their counts are `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_block_add_gate(
    b: *mut QkCircuitBuilder,
    block_id: u32,
    target_kind: QkGateTargetKind,
    std_gate: QkStandardGate,
    user_gate_id: u32,
    modifiers: *const QkModifierInput,
    modifier_count: usize,
    params: *const QkParam,
    param_count: usize,
    target_qubits: *const u32,
    target_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let target = gate_target_to_core(target_kind, std_gate, user_gate_id)?;
            let mods = read_modifiers_array(modifiers, modifier_count, |q| {
                QubitOperand::Static(QubitId::new(q))
            })?;
            let core_params = read_params_array(params, param_count)?;
            let raw_targets = read_u32_array(target_qubits, target_count, "target_qubits")?;
            let targets = raw_targets
                .into_iter()
                .map(|q| QubitOperand::Static(QubitId::new(q)))
                .collect();
            (*b).inner
                .block_add_gate(block_id, target, mods, core_params, targets)
        })
    }
}

/// Appends a measurement operation to `block_id`.
///
/// # Safety
/// `b` must be a valid pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_block_add_measure(
    b: *mut QkCircuitBuilder,
    block_id: u32,
    qubit: u32,
    has_target: bool,
    target: QkAssignTarget,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let assign = if has_target {
                Some(match target.kind {
                    QK_ASSIGN_VAR => AssignTarget::Var(VarId::new(target.var_id)),
                    QK_ASSIGN_CLBIT => AssignTarget::Clbit(ClbitRef::new(
                        VarId::new(target.var_id),
                        target.bit_index,
                    )),
                    other => {
                        return Err(QasmError::invalid_argument(format!(
                            "invalid QkAssignTargetKind value: {other}"
                        )));
                    }
                })
            } else {
                None
            };
            (*b).inner
                .block_add_measure(block_id, QubitId::new(qubit), assign)
        })
    }
}

/// Appends a single-qubit reset operation to `block_id`.
///
/// # Safety
/// `b` must be a valid pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_block_add_reset(
    b: *mut QkCircuitBuilder,
    block_id: u32,
    qubit: u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            (*b).inner.block_add_reset(block_id, QubitId::new(qubit))
        })
    }
}

/// Appends a barrier operation to `block_id`.
///
/// # Safety
/// `b` must be a valid pointer; `qubits` may be `NULL` when `barrier_kind != QK_BARRIER_QUBITS` or `qubit_count == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_block_add_barrier(
    b: *mut QkCircuitBuilder,
    block_id: u32,
    barrier_kind: QkBarrierKind,
    prefix_count: u32,
    qubits: *const u32,
    qubit_count: usize,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let targets = match barrier_kind {
                QK_BARRIER_ALL => BarrierTargets::All,
                QK_BARRIER_PREFIX => BarrierTargets::Prefix(prefix_count),
                QK_BARRIER_QUBITS => {
                    let raw = read_u32_array(qubits, qubit_count, "qubits")?;
                    BarrierTargets::Qubits(
                        raw.into_iter()
                            .map(|q| QubitOperand::Static(QubitId::new(q)))
                            .collect(),
                    )
                }
                other => {
                    return Err(QasmError::invalid_argument(format!(
                        "invalid QkBarrierKind value: {other}"
                    )));
                }
            };
            (*b).inner.block_add_barrier(block_id, targets)
        })
    }
}

/// Appends a structured `if` / `if-else` branch operation to `block_id`.
///
/// # Safety
/// `b` must be a valid pointer; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_block_add_if_else(
    b: *mut QkCircuitBuilder,
    block_id: u32,
    condition_expr_id: u32,
    then_block_id: u32,
    has_else_block: bool,
    else_block_id: u32,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if b.is_null() {
                return Err(QasmError::invalid_argument("b must not be null"));
            }
            let else_block = has_else_block.then(|| BlockId::new(else_block_id));
            (*b).inner.block_add_if_else(
                block_id,
                ExprId::new(condition_expr_id),
                BlockId::new(then_block_id),
                else_block,
            )
        })
    }
}

/// Non-consumingly clones and verifies the builder into an immutable [`QkCircuit`].
///
/// # Safety
/// `b` and `out_circuit` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_circuit_builder_build(
    b: *const QkCircuitBuilder,
    options: *const QkVerifyOptions,
    out_circuit: *mut *mut QkCircuit,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_circuit);
        ffi_try_with_err(out_err, || {
            if b.is_null() || out_circuit.is_null() {
                return Err(QasmError::invalid_argument(
                    "b and out_circuit must not be null",
                ));
            }
            let raw = read_options_struct(options)?;
            let core_opts = verify_options_to_core(&raw);
            let circuit = (*b).inner.build(&core_opts)?;
            *out_circuit = QkCircuit::into_raw(circuit);
            Ok(())
        })
    }
}
