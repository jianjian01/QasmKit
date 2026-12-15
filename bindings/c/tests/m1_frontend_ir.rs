use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;

use qasmkit_c::ffi::frontend::{
    QK_INCLUDE_FOUND, QK_INCLUDE_NOT_FOUND, QkAnalysisResult, QkAnalyzeOptions, QkIncludeEntry,
    QkIncludeSink, QkIncludeStatus, QkProgram, qk_analysis_diagnostic_count,
    qk_analysis_diagnostic_get, qk_analysis_diagnostic_label_get, qk_analysis_free, qk_analysis_ok,
    qk_analysis_program, qk_analysis_render_diagnostics, qk_analysis_version, qk_analyze,
    qk_analyze_options_init, qk_include_sink_set_content, qk_normalize, qk_program_emit,
    qk_program_free, qk_program_to_ir, qk_program_version, qk_qasm2_to_qasm3, qk_qasm3_to_qasm2,
};
use qasmkit_c::ffi::ir::{
    QK_BARRIER_ALL, QK_BARRIER_QUBITS, QK_BINARY_EQ, QK_CAP_FORWARD_BRANCH, QK_CAP_GATE_MODIFIERS,
    QK_CAP_HARDWARE_QUBITS, QK_CAP_MEASURE, QK_CAP_USER_GATES, QK_CLASSICAL_BIT,
    QK_CLASSICAL_BIT_REG, QK_EXPR_BINARY, QK_EXPR_UNSIGNED_INT, QK_GATE_CX, QK_GATE_DEF_COMPOSITE,
    QK_GATE_DEF_OPAQUE, QK_GATE_H, QK_GATE_RX, QK_GATE_TARGET_STANDARD, QK_GATE_TARGET_USER,
    QK_GATE_X, QK_INLINE_BASIS_UNIVERSAL_U_CX, QK_MODIFIER_CONTROLS, QK_MODIFIER_INV,
    QK_MODIFIER_POW, QK_OP_BARRIER, QK_OP_GATE_CALL, QK_OP_IF, QK_OP_MEASURE, QK_PARAM_EXPR,
    QK_PARAM_FLOAT, QK_PROFILE_STATIC, QkAssignTarget, QkCircuit, QkCircuitStats,
    QkCircuitStatsSummary, QkClassicalVarView, QkControl, QkExprView, QkGateBodyOpView,
    QkGateDefView, QkInlineOptions, QkModifierInput, QkModifierView, QkOpView, QkParam, QkQregView,
    qk_circuit_block_count, qk_circuit_block_op_count, qk_circuit_block_op_get,
    qk_circuit_capabilities, qk_circuit_entry_block, qk_circuit_expr_count, qk_circuit_expr_get,
    qk_circuit_expr_uint_decimal_view, qk_circuit_expr_uint_to_limbs_le, qk_circuit_free,
    qk_circuit_gate_body_op_get, qk_circuit_gate_def_count, qk_circuit_gate_def_get,
    qk_circuit_gate_def_param_name, qk_circuit_gate_def_qubit_name, qk_circuit_inline_gates,
    qk_circuit_num_clbits, qk_circuit_num_qubits, qk_circuit_op_barrier_qubit_get,
    qk_circuit_op_modifier_control_get, qk_circuit_op_modifier_get, qk_circuit_op_param_get,
    qk_circuit_op_target_get, qk_circuit_physical_qubit, qk_circuit_profile, qk_circuit_qreg_count,
    qk_circuit_qreg_get, qk_circuit_stats, qk_circuit_stats_free,
    qk_circuit_stats_standard_gate_count_get, qk_circuit_stats_standard_gate_count_len,
    qk_circuit_stats_summary, qk_circuit_to_qasm2, qk_circuit_to_qasm3, qk_circuit_var_count,
    qk_circuit_var_get, qk_inline_options_init,
};
use qasmkit_c::ffi::ir_builder::{
    QkCircuitBuilder, qk_circuit_builder_add_bit, qk_circuit_builder_add_bit_reg,
    qk_circuit_builder_add_block, qk_circuit_builder_add_qreg, qk_circuit_builder_add_var,
    qk_circuit_builder_begin_composite_gate, qk_circuit_builder_bind_physical_qubit,
    qk_circuit_builder_block_add_barrier, qk_circuit_builder_block_add_gate,
    qk_circuit_builder_block_add_if_else, qk_circuit_builder_block_add_measure,
    qk_circuit_builder_build, qk_circuit_builder_declare_opaque_gate,
    qk_circuit_builder_entry_block, qk_circuit_builder_expr_binary, qk_circuit_builder_expr_bool,
    qk_circuit_builder_expr_gate_param, qk_circuit_builder_expr_uint_decimal,
    qk_circuit_builder_expr_var, qk_circuit_builder_free, qk_circuit_builder_gate_body_add_gate,
    qk_circuit_builder_new, qk_circuit_builder_qubit,
};
use qasmkit_c::ffi::{
    QK_STATUS_BUFFER_TOO_SMALL, QK_STATUS_INVALID_ARGUMENT, QK_STATUS_OK, QK_STATUS_PARSE_ERROR,
    QK_STATUS_SEMANTIC_ERROR, QK_VERSION_QASM20, QkDiagnosticLabelView, QkDiagnosticView, QkError,
    QkStrView, QkString, qk_error_free, qk_string_free,
};

unsafe fn view_to_string(v: QkStrView) -> String {
    if v.ptr.is_null() || v.len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(v.ptr.cast::<u8>(), v.len) };
    std::str::from_utf8(bytes).expect("valid utf-8").to_string()
}

unsafe fn take_qk_string(s: QkString) -> String {
    let out = if s.ptr.is_null() || s.len == 0 {
        String::new()
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(s.ptr.cast::<u8>(), s.len) };
        std::str::from_utf8(bytes).expect("valid utf-8").to_string()
    };
    unsafe { qk_string_free(s) };
    out
}

#[test]
fn frontend_analyze_static_and_callback_includes_precedence() {
    unsafe extern "C" fn dynamic_cb(
        path: QkStrView,
        _requester_id: QkStrView,
        user_data: *mut c_void,
        sink: *mut QkIncludeSink,
    ) -> QkIncludeStatus {
        let count = unsafe { &mut *(user_data.cast::<usize>()) };
        *count += 1;
        let path_str = unsafe { view_to_string(path) };
        if path_str == "dyn.inc" {
            let content = "gate dyn_x a { x a; }\n";
            assert_eq!(
                unsafe { qk_include_sink_set_content(sink, QkStrView::from_str(content)) },
                QK_STATUS_OK
            );
            // Second call must be rejected and preserve original content.
            assert_eq!(
                unsafe { qk_include_sink_set_content(sink, QkStrView::from_str("corrupted")) },
                QK_STATUS_INVALID_ARGUMENT
            );
            QK_INCLUDE_FOUND
        } else if path_str == "shared.inc" {
            // Should never be called because static table takes strict precedence!
            panic!("static include should have taken precedence over callback");
        } else {
            QK_INCLUDE_NOT_FOUND
        }
    }

    let source = r#"OPENQASM 2.0;
include "qelib1.inc";
include "shared.inc";
include "dyn.inc";
qreg q[2];
creg c[2];
static_h q[0];
dyn_x q[1];
cx q[0], q[1];
measure q[0] -> c[0];
measure q[1] -> c[1];
"#;
    let static_entries = [QkIncludeEntry {
        path: QkStrView::from_str("shared.inc"),
        content: QkStrView::from_str("gate static_h a { h a; }\n"),
    }];
    let mut cb_calls: usize = 0;

    unsafe {
        let mut opts: QkAnalyzeOptions = std::mem::zeroed();
        opts.struct_size = size_of::<QkAnalyzeOptions>();
        assert_eq!(qk_analyze_options_init(&mut opts), QK_STATUS_OK);
        opts.static_includes = static_entries.as_ptr();
        opts.static_include_count = static_entries.len();
        opts.include_callback = Some(dynamic_cb);
        opts.include_user_data = (&mut cb_calls as *mut usize).cast::<c_void>();

        let mut res: *mut QkAnalysisResult = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_analyze(QkStrView::from_str(source), &opts, &mut res, &mut err),
            QK_STATUS_OK
        );
        assert!(err.is_null());
        assert!(!res.is_null());
        assert!(qk_analysis_ok(res));
        assert_eq!(cb_calls, 1);

        let mut has_ver = false;
        let mut ver = 0;
        assert_eq!(
            qk_analysis_version(res, &mut has_ver, &mut ver),
            QK_STATUS_OK
        );
        assert!(has_ver);
        assert_eq!(ver, QK_VERSION_QASM20);

        // Shared non-destructive qk_analysis_program can be called multiple times.
        let mut prog1: *mut QkProgram = ptr::null_mut();
        let mut prog2: *mut QkProgram = ptr::null_mut();
        assert_eq!(qk_analysis_program(res, &mut prog1, &mut err), QK_STATUS_OK);
        assert_eq!(qk_analysis_program(res, &mut prog2, &mut err), QK_STATUS_OK);
        assert_eq!(qk_program_version(prog1), QK_VERSION_QASM20);
        assert_eq!(qk_program_version(prog2), QK_VERSION_QASM20);

        let mut emitted = QkString::EMPTY;
        assert_eq!(
            qk_program_emit(prog1, ptr::null(), &mut emitted, &mut err),
            QK_STATUS_OK
        );
        let emitted_str = take_qk_string(emitted);
        assert!(emitted_str.contains("OPENQASM 2.0;"));

        let mut circ: *mut QkCircuit = ptr::null_mut();
        assert_eq!(
            qk_program_to_ir(prog1, ptr::null(), &mut circ, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_circuit_num_qubits(circ), 2);
        assert_eq!(qk_circuit_num_clbits(circ), 2);
        assert_eq!(qk_circuit_profile(circ), QK_PROFILE_STATIC);

        // Inline into {u, cx, gphase}.
        let mut inl_opts: QkInlineOptions = std::mem::zeroed();
        inl_opts.struct_size = size_of::<QkInlineOptions>();
        assert_eq!(qk_inline_options_init(&mut inl_opts), QK_STATUS_OK);
        inl_opts.basis = QK_INLINE_BASIS_UNIVERSAL_U_CX;
        let mut inlined: *mut QkCircuit = ptr::null_mut();
        assert_eq!(
            qk_circuit_inline_gates(circ, &inl_opts, &mut inlined, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_circuit_gate_def_count(inlined), 0);

        qk_circuit_free(inlined);
        qk_circuit_free(circ);
        qk_program_free(prog1);
        qk_program_free(prog2);
        qk_analysis_free(res);
    }
}

#[test]
fn frontend_diagnostics_and_normalize_and_convert() {
    unsafe {
        // Parse/semantic errors still return QK_STATUS_OK from qk_analyze;
        // qk_analysis_ok == false and qk_analysis_program returns error + diagnostics.
        let bad_src = "OPENQASM 2.0;\nqreg q[1];\nunknown_gate q[0];\n";
        let mut res: *mut QkAnalysisResult = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_analyze(
                QkStrView::from_str(bad_src),
                ptr::null(),
                &mut res,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!(err.is_null());
        assert!(!qk_analysis_ok(res));
        assert!(qk_analysis_diagnostic_count(res) >= 1);

        let mut dv: QkDiagnosticView = std::mem::zeroed();
        assert_eq!(qk_analysis_diagnostic_get(res, 0, &mut dv), QK_STATUS_OK);
        assert!(!view_to_string(dv.message).is_empty());
        if dv.label_count > 0 {
            let mut lv: QkDiagnosticLabelView = std::mem::zeroed();
            assert_eq!(
                qk_analysis_diagnostic_label_get(res, 0, 0, &mut lv),
                QK_STATUS_OK
            );
            assert!(lv.has_span);
            assert_eq!(lv.span.start_utf16.line, 2);
        }

        let mut rendered = QkString::EMPTY;
        assert_eq!(
            qk_analysis_render_diagnostics(res, true, &mut rendered, &mut err),
            QK_STATUS_OK
        );
        assert!(!take_qk_string(rendered).is_empty());

        let mut prog: *mut QkProgram = ptr::null_mut();
        let st = qk_analysis_program(res, &mut prog, &mut err);
        assert!(st == QK_STATUS_SEMANTIC_ERROR || st == QK_STATUS_PARSE_ERROR);
        assert!(prog.is_null());
        assert!(!err.is_null());
        qk_error_free(err);
        qk_analysis_free(res);

        // Normalize and QASM2 <-> QASM3 conversion.
        let bell2 = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q -> c;\n";
        let mut norm = QkString::EMPTY;
        assert_eq!(
            qk_normalize(
                QkStrView::from_str(bell2),
                ptr::null(),
                ptr::null(),
                &mut norm,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!(take_qk_string(norm).contains("OPENQASM 2.0;"));

        let mut q3_out = QkString::EMPTY;
        assert_eq!(
            qk_qasm2_to_qasm3(
                QkStrView::from_str(bell2),
                ptr::null(),
                &mut q3_out,
                &mut err
            ),
            QK_STATUS_OK
        );
        let q3_str = take_qk_string(q3_out);
        assert!(q3_str.contains("OPENQASM 3.0;"));

        let mut q2_out = QkString::EMPTY;
        assert_eq!(
            qk_qasm3_to_qasm2(
                QkStrView::from_str(&q3_str),
                ptr::null(),
                &mut q2_out,
                &mut err
            ),
            QK_STATUS_OK
        );
        let q2_str = take_qk_string(q2_out);
        assert!(q2_str.contains("OPENQASM 2.0;"));
    }
}

#[test]
fn full_circuit_builder_traversal_stats_and_bigint_limbs() {
    unsafe {
        let mut err: *mut QkError = ptr::null_mut();
        let mut b: *mut QkCircuitBuilder = ptr::null_mut();
        assert_eq!(qk_circuit_builder_new(&mut b, &mut err), QK_STATUS_OK);

        let mut qreg_id = 0u32;
        assert_eq!(
            qk_circuit_builder_add_qreg(b, QkStrView::from_str("q"), 3, &mut qreg_id, &mut err),
            QK_STATUS_OK
        );
        let (mut q0, mut q1, mut q2) = (0u32, 0u32, 0u32);
        assert_eq!(
            qk_circuit_builder_qubit(b, qreg_id, 0, &mut q0, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_qubit(b, qreg_id, 1, &mut q1, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_qubit(b, qreg_id, 2, &mut q2, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_bind_physical_qubit(b, q0, 7, &mut err),
            QK_STATUS_OK
        );

        let mut c_id = 0u32;
        assert_eq!(
            qk_circuit_builder_add_bit_reg(b, QkStrView::from_str("c"), 130, &mut c_id, &mut err),
            QK_STATUS_OK
        );
        let mut flag_id = 0u32;
        assert_eq!(
            qk_circuit_builder_add_bit(b, QkStrView::from_str("flag"), &mut flag_id, &mut err),
            QK_STATUS_OK
        );
        let mut init_bool_expr = 0u32;
        assert_eq!(
            qk_circuit_builder_expr_bool(b, true, &mut init_bool_expr, &mut err),
            QK_STATUS_OK
        );
        let mut const_bit_id = 0u32;
        assert_eq!(
            qk_circuit_builder_add_var(
                b,
                QkStrView::from_str("k"),
                QK_CLASSICAL_BIT,
                1,
                true,
                true,
                init_bool_expr,
                &mut const_bit_id,
                &mut err,
            ),
            QK_STATUS_OK
        );

        // Declare opaque gate and composite gate with param expression.
        let mut opaque_id = 0u32;
        let q_names = [QkStrView::from_str("a")];
        assert_eq!(
            qk_circuit_builder_declare_opaque_gate(
                b,
                QkStrView::from_str("my_opaque"),
                ptr::null(),
                0,
                q_names.as_ptr(),
                q_names.len(),
                &mut opaque_id,
                &mut err,
            ),
            QK_STATUS_OK
        );

        let mut comp_id = 0u32;
        let p_names = [QkStrView::from_str("theta")];
        assert_eq!(
            qk_circuit_builder_begin_composite_gate(
                b,
                QkStrView::from_str("my_rot"),
                p_names.as_ptr(),
                p_names.len(),
                q_names.as_ptr(),
                q_names.len(),
                &mut comp_id,
                &mut err,
            ),
            QK_STATUS_OK
        );
        let mut gp_expr = 0u32;
        assert_eq!(
            qk_circuit_builder_expr_gate_param(b, 0, &mut gp_expr, &mut err),
            QK_STATUS_OK
        );
        let rx_param = [QkParam {
            kind: QK_PARAM_EXPR,
            float_value: 0.0,
            expr_id: gp_expr,
        }];
        let body_targets = [0u32];
        assert_eq!(
            qk_circuit_builder_gate_body_add_gate(
                b,
                comp_id,
                QK_GATE_TARGET_STANDARD,
                QK_GATE_RX,
                0,
                ptr::null(),
                0,
                rx_param.as_ptr(),
                rx_param.len(),
                body_targets.as_ptr(),
                body_targets.len(),
                &mut err,
            ),
            QK_STATUS_OK
        );

        // Build entry block: H(q0), modified inv @ pow(2) @ ctrl(q0) @ my_rot(0.5)(q1),
        // barrier [q0, q1], measure q0 -> c[0], if (c == 2^128 + 42) { X(q2) }.
        let entry = qk_circuit_builder_entry_block(b);
        assert_eq!(
            qk_circuit_builder_block_add_gate(
                b,
                entry,
                QK_GATE_TARGET_STANDARD,
                QK_GATE_H,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                &q0,
                1,
                &mut err,
            ),
            QK_STATUS_OK
        );

        let ctrl = [QkControl {
            qubit: q0,
            value: true,
        }];
        let mods = [
            QkModifierInput {
                kind: QK_MODIFIER_INV,
                pow_exponent: QkParam {
                    kind: QK_PARAM_FLOAT,
                    float_value: 0.0,
                    expr_id: 0,
                },
                controls: ptr::null(),
                control_count: 0,
            },
            QkModifierInput {
                kind: QK_MODIFIER_POW,
                pow_exponent: QkParam {
                    kind: QK_PARAM_FLOAT,
                    float_value: 2.0,
                    expr_id: 0,
                },
                controls: ptr::null(),
                control_count: 0,
            },
            QkModifierInput {
                kind: QK_MODIFIER_CONTROLS,
                pow_exponent: QkParam {
                    kind: QK_PARAM_FLOAT,
                    float_value: 0.0,
                    expr_id: 0,
                },
                controls: ctrl.as_ptr(),
                control_count: ctrl.len(),
            },
        ];
        let call_param = [QkParam {
            kind: QK_PARAM_FLOAT,
            float_value: 0.5,
            expr_id: 0,
        }];
        assert_eq!(
            qk_circuit_builder_block_add_gate(
                b,
                entry,
                QK_GATE_TARGET_USER,
                0,
                comp_id,
                mods.as_ptr(),
                mods.len(),
                call_param.as_ptr(),
                call_param.len(),
                &q1,
                1,
                &mut err,
            ),
            QK_STATUS_OK
        );

        let barrier_qs = [q0, q1];
        assert_eq!(
            qk_circuit_builder_block_add_barrier(
                b,
                entry,
                QK_BARRIER_QUBITS,
                0,
                barrier_qs.as_ptr(),
                barrier_qs.len(),
                &mut err,
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_block_add_barrier(
                b,
                entry,
                QK_BARRIER_ALL,
                0,
                ptr::null(),
                0,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_block_add_measure(
                b,
                entry,
                q0,
                true,
                QkAssignTarget {
                    kind: 1, // QK_ASSIGN_CLBIT
                    var_id: c_id,
                    bit_index: 0,
                },
                &mut err,
            ),
            QK_STATUS_OK
        );

        // 2^128 + 42 = 340282366920938463463374607431768211498
        let big_dec = "340282366920938463463374607431768211498";
        let (mut var_expr, mut big_expr, mut cond_expr, mut then_blk) = (0u32, 0u32, 0u32, 0u32);
        assert_eq!(
            qk_circuit_builder_expr_var(b, c_id, &mut var_expr, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_expr_uint_decimal(
                b,
                QkStrView::from_str(big_dec),
                &mut big_expr,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_expr_binary(
                b,
                QK_BINARY_EQ,
                var_expr,
                big_expr,
                &mut cond_expr,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_add_block(b, &mut then_blk, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_block_add_gate(
                b,
                then_blk,
                QK_GATE_TARGET_STANDARD,
                QK_GATE_X,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                &q2,
                1,
                &mut err,
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_block_add_if_else(b, entry, cond_expr, then_blk, false, 0, &mut err),
            QK_STATUS_OK
        );

        // Non-consuming build.
        let mut c: *mut QkCircuit = ptr::null_mut();
        assert_eq!(
            qk_circuit_builder_build(b, ptr::null(), &mut c, &mut err),
            QK_STATUS_OK
        );
        assert!(err.is_null());

        // Verify capabilities & physical qubit binding.
        let caps = qk_circuit_capabilities(c);
        assert_ne!(caps & QK_CAP_MEASURE, 0);
        assert_ne!(caps & QK_CAP_FORWARD_BRANCH, 0);
        assert_ne!(caps & QK_CAP_GATE_MODIFIERS, 0);
        assert_ne!(caps & QK_CAP_USER_GATES, 0);
        assert_ne!(caps & QK_CAP_HARDWARE_QUBITS, 0);

        let mut has_phys = false;
        let mut phys = 0u32;
        assert_eq!(
            qk_circuit_physical_qubit(c, 0, &mut has_phys, &mut phys),
            QK_STATUS_OK
        );
        assert!(has_phys);
        assert_eq!(phys, 7);
        assert_eq!(
            qk_circuit_physical_qubit(c, 1, &mut has_phys, &mut phys),
            QK_STATUS_OK
        );
        assert!(!has_phys);
        assert_eq!(
            qk_circuit_physical_qubit(c, 99, &mut has_phys, &mut phys),
            QK_STATUS_INVALID_ARGUMENT
        );

        // Traverse tables.
        assert_eq!(qk_circuit_qreg_count(c), 1);
        let mut qv: QkQregView = std::mem::zeroed();
        assert_eq!(qk_circuit_qreg_get(c, 0, &mut qv), QK_STATUS_OK);
        assert_eq!(view_to_string(qv.name), "q");
        assert_eq!(qv.len, 3);

        assert_eq!(qk_circuit_var_count(c), 3);
        let mut vv: QkClassicalVarView = std::mem::zeroed();
        assert_eq!(qk_circuit_var_get(c, c_id, &mut vv), QK_STATUS_OK);
        assert_eq!(vv.kind, QK_CLASSICAL_BIT_REG);
        assert_eq!(vv.width, 130);
        assert_eq!(qk_circuit_var_get(c, const_bit_id, &mut vv), QK_STATUS_OK);
        assert!(vv.is_const);
        assert!(vv.has_init);

        assert_eq!(qk_circuit_gate_def_count(c), 2);
        let mut gv: QkGateDefView = std::mem::zeroed();
        assert_eq!(qk_circuit_gate_def_get(c, opaque_id, &mut gv), QK_STATUS_OK);
        assert_eq!(gv.kind, QK_GATE_DEF_OPAQUE);
        assert_eq!(qk_circuit_gate_def_get(c, comp_id, &mut gv), QK_STATUS_OK);
        assert_eq!(gv.kind, QK_GATE_DEF_COMPOSITE);
        assert_eq!(gv.body_op_count, 1);
        let mut pname = QkStrView::EMPTY;
        let mut qname = QkStrView::EMPTY;
        assert_eq!(
            qk_circuit_gate_def_param_name(c, comp_id, 0, &mut pname),
            QK_STATUS_OK
        );
        assert_eq!(view_to_string(pname), "theta");
        assert_eq!(
            qk_circuit_gate_def_qubit_name(c, comp_id, 0, &mut qname),
            QK_STATUS_OK
        );
        assert_eq!(view_to_string(qname), "a");
        let mut body_op: QkGateBodyOpView = std::mem::zeroed();
        assert_eq!(
            qk_circuit_gate_body_op_get(c, comp_id, 0, &mut body_op),
            QK_STATUS_OK
        );

        assert_eq!(qk_circuit_block_count(c), 2);
        let mut op_count = 0usize;
        assert_eq!(
            qk_circuit_block_op_count(c, qk_circuit_entry_block(c), &mut op_count),
            QK_STATUS_OK
        );
        assert_eq!(op_count, 6);
        assert_eq!(
            qk_circuit_block_op_count(c, 99, &mut op_count),
            QK_STATUS_INVALID_ARGUMENT
        );

        let mut op1: QkOpView = std::mem::zeroed();
        assert_eq!(qk_circuit_block_op_get(c, entry, 1, &mut op1), QK_STATUS_OK);
        assert_eq!(op1.kind, QK_OP_GATE_CALL);
        assert_eq!(op1.payload.gate_call.target_kind, QK_GATE_TARGET_USER);
        assert_eq!(op1.payload.gate_call.modifier_count, 3);
        let mut mv: QkModifierView = std::mem::zeroed();
        assert_eq!(
            qk_circuit_op_modifier_get(c, entry, 1, 2, &mut mv),
            QK_STATUS_OK
        );
        assert_eq!(mv.kind, QK_MODIFIER_CONTROLS);
        assert_eq!(mv.control_count, 1);
        let mut cv: QkControl = std::mem::zeroed();
        assert_eq!(
            qk_circuit_op_modifier_control_get(c, entry, 1, 2, 0, &mut cv),
            QK_STATUS_OK
        );
        assert_eq!(cv.qubit, q0);
        assert!(cv.value);
        let mut pv: QkParam = std::mem::zeroed();
        assert_eq!(
            qk_circuit_op_param_get(c, entry, 1, 0, &mut pv),
            QK_STATUS_OK
        );
        assert_eq!(pv.kind, QK_PARAM_FLOAT);
        assert!((pv.float_value - 0.5).abs() < 1e-12);
        let mut tq = 0u32;
        assert_eq!(
            qk_circuit_op_target_get(c, entry, 1, 0, &mut tq),
            QK_STATUS_OK
        );
        assert_eq!(tq, q1);

        let mut op2: QkOpView = std::mem::zeroed();
        assert_eq!(qk_circuit_block_op_get(c, entry, 2, &mut op2), QK_STATUS_OK);
        assert_eq!(op2.kind, QK_OP_BARRIER);
        let mut bq = 0u32;
        assert_eq!(
            qk_circuit_op_barrier_qubit_get(c, entry, 2, 1, &mut bq),
            QK_STATUS_OK
        );
        assert_eq!(bq, q1);

        let mut op4: QkOpView = std::mem::zeroed();
        assert_eq!(qk_circuit_block_op_get(c, entry, 4, &mut op4), QK_STATUS_OK);
        assert_eq!(op4.kind, QK_OP_MEASURE);
        let mut op5: QkOpView = std::mem::zeroed();
        assert_eq!(qk_circuit_block_op_get(c, entry, 5, &mut op5), QK_STATUS_OK);
        assert_eq!(op5.kind, QK_OP_IF);

        // Expression table & 2^128 + 42 bigint limbs protocol.
        assert!(qk_circuit_expr_count(c) >= 4);
        let mut ev: QkExprView = std::mem::zeroed();
        assert_eq!(qk_circuit_expr_get(c, cond_expr, &mut ev), QK_STATUS_OK);
        assert_eq!(ev.kind, QK_EXPR_BINARY);
        assert_eq!(qk_circuit_expr_get(c, big_expr, &mut ev), QK_STATUS_OK);
        assert_eq!(ev.kind, QK_EXPR_UNSIGNED_INT);
        assert!(!ev.payload.uint_value.fits_u64);

        let mut dec_view = QkStrView::EMPTY;
        assert_eq!(
            qk_circuit_expr_uint_decimal_view(c, big_expr, &mut dec_view),
            QK_STATUS_OK
        );
        assert_eq!(view_to_string(dec_view), big_dec);

        // Size query (NULL buf, len 0) -> BUFFER_TOO_SMALL + total == 3.
        let mut total_limbs = 0usize;
        assert_eq!(
            qk_circuit_expr_uint_to_limbs_le(
                c,
                big_expr,
                ptr::null_mut(),
                0,
                &mut total_limbs,
                &mut err
            ),
            QK_STATUS_BUFFER_TOO_SMALL
        );
        assert!(err.is_null());
        assert_eq!(total_limbs, 3);

        // Undersized buffer must NOT be written to.
        let mut sentinel_buf = [0xDEAD_BEEFu64, 0xCAFE_BABEu64];
        assert_eq!(
            qk_circuit_expr_uint_to_limbs_le(
                c,
                big_expr,
                sentinel_buf.as_mut_ptr(),
                sentinel_buf.len(),
                &mut total_limbs,
                &mut err
            ),
            QK_STATUS_BUFFER_TOO_SMALL
        );
        assert_eq!(sentinel_buf, [0xDEAD_BEEFu64, 0xCAFE_BABEu64]);

        // Exact buffer succeeds: 2^128 + 42 -> [42, 0, 1].
        let mut limbs = [0u64; 3];
        assert_eq!(
            qk_circuit_expr_uint_to_limbs_le(
                c,
                big_expr,
                limbs.as_mut_ptr(),
                limbs.len(),
                &mut total_limbs,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(limbs, [42u64, 0u64, 1u64]);

        // Stats query.
        let mut stats: *mut QkCircuitStats = ptr::null_mut();
        assert_eq!(
            qk_circuit_stats(c, ptr::null(), &mut stats, &mut err),
            QK_STATUS_OK
        );
        let mut summary: QkCircuitStatsSummary = std::mem::zeroed();
        assert_eq!(qk_circuit_stats_summary(stats, &mut summary), QK_STATUS_OK);
        assert_eq!(summary.num_qubits, 3);
        assert_eq!(summary.num_gate_defs, 1);
        assert_eq!(summary.num_opaque_defs, 1);
        assert_eq!(summary.control_flow_ops, 1);
        assert!(!summary.has_exact_depth);
        let std_len = qk_circuit_stats_standard_gate_count_len(stats);
        assert_eq!(std_len, 2); // H and X
        let mut g0 = 0u32;
        let mut cnt0 = 0usize;
        assert_eq!(
            qk_circuit_stats_standard_gate_count_get(stats, 0, &mut g0, &mut cnt0),
            QK_STATUS_OK
        );
        assert_eq!(cnt0, 1);
        qk_circuit_stats_free(stats);

        // Non-consuming builder can still add another op and rebuild.
        let cx_targets = [q0, q1];
        assert_eq!(
            qk_circuit_builder_block_add_gate(
                b,
                entry,
                QK_GATE_TARGET_STANDARD,
                QK_GATE_CX,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                cx_targets.as_ptr(),
                cx_targets.len(),
                &mut err,
            ),
            QK_STATUS_OK
        );
        let mut c2: *mut QkCircuit = ptr::null_mut();
        assert_eq!(
            qk_circuit_builder_build(b, ptr::null(), &mut c2, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_block_op_count(c2, entry, &mut op_count),
            QK_STATUS_OK
        );
        assert_eq!(op_count, 7);

        // Verify QASM3 lift on a simple Bell builder circuit.
        let mut b3: *mut QkCircuitBuilder = ptr::null_mut();
        assert_eq!(qk_circuit_builder_new(&mut b3, &mut err), QK_STATUS_OK);
        let mut qr3 = 0u32;
        assert_eq!(
            qk_circuit_builder_add_qreg(b3, QkStrView::from_str("q"), 1, &mut qr3, &mut err),
            QK_STATUS_OK
        );
        let mut qb0 = 0u32;
        assert_eq!(
            qk_circuit_builder_qubit(b3, qr3, 0, &mut qb0, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_circuit_builder_block_add_gate(
                b3,
                0,
                QK_GATE_TARGET_STANDARD,
                QK_GATE_H,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                &qb0,
                1,
                &mut err,
            ),
            QK_STATUS_OK
        );
        let mut c3: *mut QkCircuit = ptr::null_mut();
        assert_eq!(
            qk_circuit_builder_build(b3, ptr::null(), &mut c3, &mut err),
            QK_STATUS_OK
        );
        let mut s2 = QkString::EMPTY;
        assert_eq!(
            qk_circuit_to_qasm2(c3, ptr::null(), &mut s2, &mut err),
            QK_STATUS_OK
        );
        assert!(take_qk_string(s2).contains("h q[0];"));
        let mut to3_opts: qasmkit_c::ffi::ir::QkToQasm3Options = std::mem::zeroed();
        to3_opts.struct_size = size_of::<qasmkit_c::ffi::ir::QkToQasm3Options>();
        assert_eq!(
            qasmkit_c::ffi::ir::qk_to_qasm3_options_init(&mut to3_opts),
            QK_STATUS_OK
        );
        to3_opts.has_input = true;
        to3_opts.input = qasmkit_c::ffi::ir::QK_LIFT_RESET_TO_ZERO;
        let mut s3 = QkString::EMPTY;
        assert_eq!(
            qk_circuit_to_qasm3(c3, &to3_opts, &mut s3, &mut err),
            QK_STATUS_OK
        );
        assert!(take_qk_string(s3).contains("OPENQASM 3.0;"));

        qk_circuit_free(c3);
        qk_circuit_builder_free(b3);
        qk_circuit_free(c2);
        qk_circuit_free(c);
        qk_circuit_builder_free(b);
    }
}

#[test]
fn convert_options_validate_nested_suboptions_and_include_budgets() {
    use qasmkit_c::ffi::frontend::{
        QK_INCLUDE_OTHER_ERROR, QkConvertOptions, QkInputLimits, QkLowerOptions,
        qk_convert_options_init, qk_input_limits_init, qk_qasm2_to_qasm3, qk_qasm3_to_qasm2,
    };
    use qasmkit_c::ffi::{QK_STATUS_BUDGET_EXCEEDED, QK_STATUS_INVALID_ARGUMENT};

    unsafe extern "C" fn oversized_cb(
        _path: QkStrView,
        _requester: QkStrView,
        user_data: *mut c_void,
        sink: *mut QkIncludeSink,
    ) -> QkIncludeStatus {
        let status_out = unsafe { &mut *(user_data.cast::<u32>()) };
        let big = "gate x a { U(pi, 0, pi) a; }\n";
        let st = unsafe { qk_include_sink_set_content(sink, QkStrView::from_str(big)) };
        *status_out = st;
        if st == QK_STATUS_OK {
            QK_INCLUDE_FOUND
        } else {
            QK_INCLUDE_OTHER_ERROR
        }
    }

    unsafe {
        // 1. QkConvertOptions rejects uninitialized nested sub-options.
        let mut copts: QkConvertOptions = std::mem::zeroed();
        copts.struct_size = size_of::<QkConvertOptions>();
        assert_eq!(qk_convert_options_init(&mut copts), QK_STATUS_OK);
        let bad_lower: QkLowerOptions = std::mem::zeroed();
        copts.lower = &bad_lower;

        let mut out = QkString::EMPTY;
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_qasm2_to_qasm3(
                QkStrView::from_str("OPENQASM 2.0;\nqreg q[1];\n"),
                &copts,
                &mut out,
                &mut err,
            ),
            QK_STATUS_INVALID_ARGUMENT
        );
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();

        assert_eq!(
            qk_qasm3_to_qasm2(
                QkStrView::from_str("OPENQASM 3.0;\nqubit[1] q;\n"),
                &copts,
                &mut out,
                &mut err,
            ),
            QK_STATUS_INVALID_ARGUMENT
        );
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();

        // 2. Dynamic include sink enforces remaining byte budget before allocating.
        let mut limits: QkInputLimits = std::mem::zeroed();
        limits.struct_size = size_of::<QkInputLimits>();
        assert_eq!(qk_input_limits_init(&mut limits), QK_STATUS_OK);
        limits.max_total_include_bytes = 8;

        let mut aopts: QkAnalyzeOptions = std::mem::zeroed();
        aopts.struct_size = size_of::<QkAnalyzeOptions>();
        assert_eq!(qk_analyze_options_init(&mut aopts), QK_STATUS_OK);
        let mut sink_status: u32 = QK_STATUS_OK;
        aopts.include_callback = Some(oversized_cb);
        aopts.include_user_data = (&mut sink_status as *mut u32).cast::<c_void>();
        aopts.limits = &limits;

        let mut res: *mut QkAnalysisResult = ptr::null_mut();
        assert_eq!(
            qk_analyze(
                QkStrView::from_str("OPENQASM 2.0;\ninclude \"big.inc\";\nqreg q[1];\n"),
                &aopts,
                &mut res,
                &mut err,
            ),
            QK_STATUS_OK
        );
        assert!(err.is_null());
        assert!(!qk_analysis_ok(res));
        assert_eq!(sink_status, QK_STATUS_BUDGET_EXCEEDED);
        qk_analysis_free(res);

        // 3. Static include count budget is rejected early in analyze_options_to_core.
        limits.max_includes = 0;
        limits.max_total_include_bytes = 1024;
        let entry = QkIncludeEntry {
            path: QkStrView::from_str("a.inc"),
            content: QkStrView::from_str("gate g a { h a; }\n"),
        };
        aopts.include_callback = None;
        aopts.include_user_data = ptr::null_mut();
        aopts.static_includes = &entry;
        aopts.static_include_count = 1;
        aopts.limits = &limits;
        res = ptr::null_mut();
        assert_eq!(
            qk_analyze(
                QkStrView::from_str("OPENQASM 2.0;\nqreg q[1];\n"),
                &aopts,
                &mut res,
                &mut err,
            ),
            QK_STATUS_BUDGET_EXCEEDED
        );
        assert!(res.is_null());
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();

        // 4. normalize() classifies parser budget errors as QK_STATUS_BUDGET_EXCEEDED.
        let deep_expr = format!(
            "OPENQASM 3.0;\nconst int x = {}1{};\n",
            "(".repeat(200),
            ")".repeat(200)
        );
        let mut norm_out = QkString::EMPTY;
        assert_eq!(
            qk_normalize(
                QkStrView::from_str(&deep_expr),
                ptr::null(),
                ptr::null(),
                &mut norm_out,
                &mut err,
            ),
            QK_STATUS_BUDGET_EXCEEDED
        );
        assert!(!err.is_null());
        qk_error_free(err);
    }
}
