use std::mem::{align_of, offset_of, size_of};
use std::ptr;

use qasmkit_c::ffi::frontend::{
    QkAnalysisResult, QkAnalyzeOptions, QkConvertOptions, QkEmitOptions, QkIncludeEntry,
    QkLowerOptions, QkProgram, qk_analysis_diagnostic_count, qk_analysis_diagnostic_get,
    qk_analysis_free, qk_analysis_ok, qk_analysis_program, qk_analysis_version, qk_analyze,
    qk_analyze_options_init, qk_convert_options_init, qk_emit_options_init, qk_lower_options_init,
    qk_normalize, qk_program_free, qk_program_to_ir, qk_qasm2_to_qasm3, qk_qasm3_to_qasm2,
};
use qasmkit_c::ffi::ir::{
    QK_CAP_MEASURE, QK_CAP_RESET, QK_PROFILE_DYNAMIC_FEEDBACK, QK_PROFILE_STATIC, QkCircuit,
    QkCircuitStats, QkCircuitStatsSummary, QkExprView, QkInlineOptions, QkOpView, QkStatsOptions,
    QkToQasm2Options, QkToQasm3Options, QkVerifyOptions, qk_circuit_capabilities, qk_circuit_free,
    qk_circuit_gate_def_count, qk_circuit_inline_gates, qk_circuit_num_clbits,
    qk_circuit_num_qubits, qk_circuit_profile, qk_circuit_stats, qk_circuit_stats_free,
    qk_circuit_stats_summary, qk_inline_options_init, qk_stats_options_init,
    qk_to_qasm2_options_init, qk_to_qasm3_options_init, qk_verify_options_init,
};
use qasmkit_c::ffi::sim::{
    QK_OUTPUT_STATEVECTOR, QK_PAULI_Z, QK_SAMPLE_ALGO_AUTO, QK_SAMPLE_ALGO_STATEVECTOR,
    QkCompileOptions, QkComplexF32, QkComplexF64, QkParameterSlot, QkParameterizedPlan, QkPauliOp,
    QkPauliTerm, QkResourceEstimate, QkResourceLimits, QkRunOptions, QkSampleMetadata,
    QkSampleResult, QkSimulator, qk_compile_options_init, qk_parameterized_plan_free,
    qk_resource_limits_init, qk_run_options_init, qk_sample_result_counts_format_bitstring,
    qk_sample_result_counts_len, qk_sample_result_free, qk_simulator_compile_parameterized,
    qk_simulator_free, qk_simulator_new, qk_simulator_sample, qk_simulator_sweep_expectation,
};
use qasmkit_c::ffi::{
    QK_STATUS_INVALID_ARGUMENT, QK_STATUS_OK, QK_VERSION_QASM20, QK_VERSION_QASM31,
    QkDiagnosticView, QkError, QkStrView, QkString, qk_string_free,
};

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

unsafe fn view_to_string(v: QkStrView) -> String {
    if v.ptr.is_null() || v.len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(v.ptr.cast::<u8>(), v.len) };
    std::str::from_utf8(bytes).expect("valid utf-8").to_string()
}

/// Parity test against `bindings/wasm/test-vectors/m1.json`.
#[test]
fn wasm_test_vectors_m1_parity() {
    let m1_json = include_str!("../../wasm/test-vectors/m1.json");
    assert!(m1_json.contains("qasm2_bell_state"));
    assert!(m1_json.contains("qasm3_bell_state_pure_unitary"));
    assert!(m1_json.contains("qasm2_semantic_error_utf16"));
    assert!(m1_json.contains("qasm2_virtual_include"));

    unsafe {
        let mut sim: *mut QkSimulator = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(ptr::null(), ptr::null(), &mut sim, &mut err),
            QK_STATUS_OK
        );

        // Case 1: qasm2_bell_state
        {
            let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];\n";
            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err),
                QK_STATUS_OK
            );
            assert!(qk_analysis_ok(res));
            let mut has_v = false;
            let mut ver = 0;
            assert_eq!(qk_analysis_version(res, &mut has_v, &mut ver), QK_STATUS_OK);
            assert!(has_v && ver == QK_VERSION_QASM20);

            let mut prog: *mut QkProgram = ptr::null_mut();
            let mut circ: *mut QkCircuit = ptr::null_mut();
            assert_eq!(qk_analysis_program(res, &mut prog, &mut err), QK_STATUS_OK);
            assert_eq!(
                qk_program_to_ir(prog, ptr::null(), &mut circ, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_circuit_num_qubits(circ), 2);
            assert_eq!(qk_circuit_num_clbits(circ), 2);
            assert_eq!(qk_circuit_profile(circ), QK_PROFILE_STATIC);
            assert_ne!(qk_circuit_capabilities(circ) & QK_CAP_MEASURE, 0);

            let mut stats: *mut QkCircuitStats = ptr::null_mut();
            assert_eq!(
                qk_circuit_stats(circ, ptr::null(), &mut stats, &mut err),
                QK_STATUS_OK
            );
            let mut summary: QkCircuitStatsSummary = std::mem::zeroed();
            assert_eq!(qk_circuit_stats_summary(stats, &mut summary), QK_STATUS_OK);
            assert!(summary.has_exact_depth && summary.exact_depth == 3);

            let mut ropts: QkRunOptions = std::mem::zeroed();
            ropts.struct_size = size_of::<QkRunOptions>();
            assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
            ropts.shots = 256;
            ropts.seed = 42;
            let mut sr: *mut QkSampleResult = ptr::null_mut();
            assert_eq!(
                qk_simulator_sample(sim, circ, &ropts, QK_SAMPLE_ALGO_AUTO, &mut sr, &mut err),
                QK_STATUS_OK
            );
            for i in 0..qk_sample_result_counts_len(sr) {
                let mut bs = QkString {
                    ptr: ptr::null_mut(),
                    len: 0,
                };
                assert_eq!(
                    qk_sample_result_counts_format_bitstring(sr, i, &mut bs, &mut err),
                    QK_STATUS_OK
                );
                let s = take_qk_string(bs);
                assert!(s == "00" || s == "11", "unexpected bitstring: {s}");
            }

            qk_sample_result_free(sr);
            qk_circuit_stats_free(stats);
            qk_circuit_free(circ);
            qk_program_free(prog);
            qk_analysis_free(res);
        }

        // Case 2: qasm3_bell_state_pure_unitary
        {
            let src = "OPENQASM 3.1;\ninclude \"stdgates.inc\";\nqubit[2] q;\nreset q;\nh q[0];\ncx q[0], q[1];\n";
            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err),
                QK_STATUS_OK
            );
            assert!(qk_analysis_ok(res));
            let mut has_v = false;
            let mut ver = 0;
            assert_eq!(qk_analysis_version(res, &mut has_v, &mut ver), QK_STATUS_OK);
            assert!(has_v && ver == QK_VERSION_QASM31);

            let mut prog: *mut QkProgram = ptr::null_mut();
            let mut circ: *mut QkCircuit = ptr::null_mut();
            assert_eq!(qk_analysis_program(res, &mut prog, &mut err), QK_STATUS_OK);
            assert_eq!(
                qk_program_to_ir(prog, ptr::null(), &mut circ, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_circuit_num_qubits(circ), 2);
            assert_eq!(qk_circuit_num_clbits(circ), 0);
            assert_eq!(qk_circuit_profile(circ), QK_PROFILE_DYNAMIC_FEEDBACK);
            assert_ne!(qk_circuit_capabilities(circ) & QK_CAP_RESET, 0);

            let mut stats: *mut QkCircuitStats = ptr::null_mut();
            assert_eq!(
                qk_circuit_stats(circ, ptr::null(), &mut stats, &mut err),
                QK_STATUS_OK
            );
            let mut summary: QkCircuitStatsSummary = std::mem::zeroed();
            assert_eq!(qk_circuit_stats_summary(stats, &mut summary), QK_STATUS_OK);
            assert!(summary.has_exact_depth && summary.exact_depth == 3);

            qk_circuit_stats_free(stats);
            qk_circuit_free(circ);
            qk_program_free(prog);
            qk_analysis_free(res);
        }

        // Case 3: qasm2_semantic_error_utf16
        {
            let src =
                "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n// 😀 comment\nqreg q[1];\nh q[5];\n";
            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err),
                QK_STATUS_OK
            );
            assert!(!qk_analysis_ok(res));
            assert!(qk_analysis_diagnostic_count(res) >= 1);
            let mut dv: QkDiagnosticView = std::mem::zeroed();
            assert_eq!(qk_analysis_diagnostic_get(res, 0, &mut dv), QK_STATUS_OK);
            assert_eq!(view_to_string(dv.code), "Q2S007");
            qk_analysis_free(res);
        }

        // Case 4: qasm2_virtual_include
        {
            let src = "OPENQASM 2.0;\ninclude \"defs.inc\";\nqreg q[1];\ncreg c[1];\nmyx q[0];\nmeasure q[0] -> c[0];\n";
            let entry = QkIncludeEntry {
                path: QkStrView::from_str("defs.inc"),
                content: QkStrView::from_str("gate myx a { U(pi, 0, pi) a; }\n"),
            };
            let mut opts: QkAnalyzeOptions = std::mem::zeroed();
            opts.struct_size = size_of::<QkAnalyzeOptions>();
            assert_eq!(qk_analyze_options_init(&mut opts), QK_STATUS_OK);
            opts.static_includes = &entry;
            opts.static_include_count = 1;

            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), &opts, &mut res, &mut err),
                QK_STATUS_OK
            );
            assert!(qk_analysis_ok(res));
            let mut prog: *mut QkProgram = ptr::null_mut();
            let mut circ: *mut QkCircuit = ptr::null_mut();
            assert_eq!(qk_analysis_program(res, &mut prog, &mut err), QK_STATUS_OK);
            assert_eq!(
                qk_program_to_ir(prog, ptr::null(), &mut circ, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_circuit_num_qubits(circ), 1);
            assert_eq!(qk_circuit_num_clbits(circ), 1);
            assert_eq!(qk_circuit_profile(circ), QK_PROFILE_STATIC);

            let mut ropts: QkRunOptions = std::mem::zeroed();
            ropts.struct_size = size_of::<QkRunOptions>();
            assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
            ropts.shots = 64;
            ropts.seed = 7;
            let mut sr: *mut QkSampleResult = ptr::null_mut();
            assert_eq!(
                qk_simulator_sample(
                    sim,
                    circ,
                    &ropts,
                    QK_SAMPLE_ALGO_STATEVECTOR,
                    &mut sr,
                    &mut err
                ),
                QK_STATUS_OK
            );
            assert_eq!(qk_sample_result_counts_len(sr), 1);
            let mut bs = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_sample_result_counts_format_bitstring(sr, 0, &mut bs, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(take_qk_string(bs), "1");

            qk_sample_result_free(sr);
            qk_circuit_free(circ);
            qk_program_free(prog);
            qk_analysis_free(res);
        }

        qk_simulator_free(sim);
    }
}

/// Parity test against `bindings/wasm/test-vectors/m2.json`.
#[test]
fn wasm_test_vectors_m2_parity() {
    let m2_json = include_str!("../../wasm/test-vectors/m2.json");
    assert!(m2_json.contains("normalize_qasm2"));
    assert!(m2_json.contains("parameterized_sweep"));

    unsafe {
        let mut err: *mut QkError = ptr::null_mut();

        // normalize_qasm2
        {
            let src =
                "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh   q[0];\ncx q[0],q[1];\n";
            let mut out = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_normalize(
                    QkStrView::from_str(src),
                    ptr::null(),
                    ptr::null(),
                    &mut out,
                    &mut err
                ),
                QK_STATUS_OK
            );
            let text = take_qk_string(out);
            for needle in [
                "OPENQASM 2.0;",
                "include \"qelib1.inc\";",
                "h q[0];",
                "cx q[0], q[1];",
            ] {
                assert!(text.contains(needle), "missing {needle} in {text}");
            }
        }

        // qasm2_to_qasm3
        {
            let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];\n";
            let mut out = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_qasm2_to_qasm3(QkStrView::from_str(src), ptr::null(), &mut out, &mut err),
                QK_STATUS_OK
            );
            let text = take_qk_string(out);
            for needle in ["OPENQASM 3.0;", "qubit[2] q;", "h q[0];", "cx q[0], q[1];"] {
                assert!(text.contains(needle), "missing {needle} in {text}");
            }
        }

        // qasm3_to_qasm2
        {
            let src = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[2] q;\nbit[2] c;\nreset q;\nh q[0];\ncx q[0], q[1];\nc = measure q;\n";
            let mut out = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_qasm3_to_qasm2(QkStrView::from_str(src), ptr::null(), &mut out, &mut err),
                QK_STATUS_OK
            );
            let text = take_qk_string(out);
            for needle in ["OPENQASM 2.0;", "qreg q[2];", "creg c[2];"] {
                assert!(text.contains(needle), "missing {needle} in {text}");
            }
        }

        // inline_user_gate
        {
            let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\ngate bell a, b { h a; cx a, b; }\nqreg q[2];\nbell q[0], q[1];\n";
            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            let mut prog: *mut QkProgram = ptr::null_mut();
            let mut circ: *mut QkCircuit = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_analysis_program(res, &mut prog, &mut err), QK_STATUS_OK);
            assert_eq!(
                qk_program_to_ir(prog, ptr::null(), &mut circ, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_circuit_gate_def_count(circ), 1);

            let mut inlined: *mut QkCircuit = ptr::null_mut();
            assert_eq!(
                qk_circuit_inline_gates(circ, ptr::null(), &mut inlined, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_circuit_gate_def_count(inlined), 0);

            qk_circuit_free(inlined);
            qk_circuit_free(circ);
            qk_program_free(prog);
            qk_analysis_free(res);
        }

        // parameterized_sweep
        {
            let src = "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[1] q;\nry(0.0) q[0];\n";
            let mut res: *mut QkAnalysisResult = ptr::null_mut();
            let mut prog: *mut QkProgram = ptr::null_mut();
            let mut circ: *mut QkCircuit = ptr::null_mut();
            assert_eq!(
                qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(qk_analysis_program(res, &mut prog, &mut err), QK_STATUS_OK);
            let mut lopts: QkLowerOptions = std::mem::zeroed();
            lopts.struct_size = size_of::<QkLowerOptions>();
            assert_eq!(qk_lower_options_init(&mut lopts), QK_STATUS_OK);
            lopts.has_allow_uninitialized = true;
            lopts.allow_uninitialized = true;
            assert_eq!(
                qk_program_to_ir(prog, &lopts, &mut circ, &mut err),
                QK_STATUS_OK
            );

            let mut sim: *mut QkSimulator = ptr::null_mut();
            assert_eq!(
                qk_simulator_new(ptr::null(), ptr::null(), &mut sim, &mut err),
                QK_STATUS_OK
            );
            let mut pplan: *mut QkParameterizedPlan = ptr::null_mut();
            assert_eq!(
                qk_simulator_compile_parameterized(
                    sim,
                    circ,
                    QK_OUTPUT_STATEVECTOR,
                    &mut pplan,
                    &mut err
                ),
                QK_STATUS_OK
            );
            let angles = [0.0, std::f64::consts::FRAC_PI_2, std::f64::consts::PI];
            let z0 = QkPauliOp {
                qubit: 0,
                pauli: QK_PAULI_Z,
            };
            let term = QkPauliTerm {
                coeff: 1.0,
                ops: &z0,
                op_count: 1,
            };
            let mut out = [0.0f64; 3];
            assert_eq!(
                qk_simulator_sweep_expectation(
                    sim,
                    pplan,
                    angles.as_ptr(),
                    angles.len(),
                    &term,
                    1,
                    out.as_mut_ptr(),
                    out.len(),
                    &mut err
                ),
                QK_STATUS_OK
            );
            let expected = [1.0, 0.0, -1.0];
            for i in 0..3 {
                assert!((out[i] - expected[i]).abs() < 1e-12);
            }

            qk_parameterized_plan_free(pplan);
            qk_simulator_free(sim);
            qk_circuit_free(circ);
            qk_program_free(prog);
            qk_analysis_free(res);
        }
    }
}

/// Verifies forward-compatible `struct_size` prefix / oversized / undersized rules on all Options structs.
#[test]
fn mixed_version_options_protocol_all_structs() {
    macro_rules! check_opts_init {
        ($ty:ty, $init:ident) => {
            unsafe {
                // 1. Undersized (< MIN_SIZE) rejected
                let mut zeroed: $ty = std::mem::zeroed();
                zeroed.struct_size = 0;
                assert_eq!($init(&mut zeroed), QK_STATUS_INVALID_ARGUMENT);

                let mut too_small: $ty = std::mem::zeroed();
                too_small.struct_size = size_of::<$ty>() - 1;
                assert_eq!($init(&mut too_small), QK_STATUS_INVALID_ARGUMENT);

                // 2. Oversized (> sizeof(T)) rejected
                let mut oversized: $ty = std::mem::zeroed();
                oversized.struct_size = size_of::<$ty>() + 8;
                assert_eq!($init(&mut oversized), QK_STATUS_INVALID_ARGUMENT);

                // 3. Exact ABI v1.0 baseline struct_size succeeds
                let mut full: $ty = std::mem::zeroed();
                full.struct_size = size_of::<$ty>();
                assert_eq!($init(&mut full), QK_STATUS_OK);
                assert_eq!(full.struct_size, size_of::<$ty>());
            }
        };
    }

    check_opts_init!(QkAnalyzeOptions, qk_analyze_options_init);
    check_opts_init!(QkEmitOptions, qk_emit_options_init);
    check_opts_init!(QkConvertOptions, qk_convert_options_init);
    check_opts_init!(QkLowerOptions, qk_lower_options_init);
    check_opts_init!(QkVerifyOptions, qk_verify_options_init);
    check_opts_init!(QkInlineOptions, qk_inline_options_init);
    check_opts_init!(QkStatsOptions, qk_stats_options_init);
    check_opts_init!(QkToQasm2Options, qk_to_qasm2_options_init);
    check_opts_init!(QkToQasm3Options, qk_to_qasm3_options_init);
    check_opts_init!(QkCompileOptions, qk_compile_options_init);
    check_opts_init!(QkResourceLimits, qk_resource_limits_init);
    check_opts_init!(QkRunOptions, qk_run_options_init);
}

/// Verifies ABI layout invariants for frozen v1 structs and `#[repr(C)]` complex types.
#[test]
fn abi_v1_frozen_struct_layout_invariants() {
    assert_eq!(size_of::<QkComplexF64>(), size_of::<qasmkit_sim::Complex>());
    assert_eq!(
        align_of::<QkComplexF64>(),
        align_of::<qasmkit_sim::Complex>()
    );
    assert_eq!(offset_of!(QkComplexF64, re), 0);
    assert_eq!(offset_of!(QkComplexF64, im), size_of::<f64>());

    assert_eq!(
        size_of::<QkComplexF32>(),
        size_of::<qasmkit_sim::Complex32>()
    );
    assert_eq!(
        align_of::<QkComplexF32>(),
        align_of::<qasmkit_sim::Complex32>()
    );
    assert_eq!(offset_of!(QkComplexF32, re), 0);
    assert_eq!(offset_of!(QkComplexF32, im), size_of::<f32>());

    // All Options structs must have `struct_size` at offset 0.
    assert_eq!(offset_of!(QkAnalyzeOptions, struct_size), 0);
    assert_eq!(offset_of!(QkCompileOptions, struct_size), 0);
    assert_eq!(offset_of!(QkResourceLimits, struct_size), 0);
    assert_eq!(offset_of!(QkRunOptions, struct_size), 0);

    // Frozen view structs have stable non-zero size & expected leading field offsets.
    assert_eq!(offset_of!(QkOpView, kind), 0);
    assert_eq!(offset_of!(QkExprView, kind), 0);
    assert_eq!(offset_of!(QkResourceEstimate, precision), 0);
    assert_eq!(offset_of!(QkSampleMetadata, precision), 0);
    assert_eq!(offset_of!(QkParameterSlot, kind), 0);
}
