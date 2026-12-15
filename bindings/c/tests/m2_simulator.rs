use std::f64::consts::{FRAC_PI_2, PI};
use std::mem::size_of;
use std::ptr;

use qasmkit_c::ffi::frontend::{
    QkAnalysisResult, QkProgram, qk_analysis_free, qk_analysis_ok, qk_analysis_program, qk_analyze,
    qk_program_free, qk_program_to_ir,
};
use qasmkit_c::ffi::ir::{QK_GATE_CX, QK_GATE_H, QK_GATE_RX, QkCircuit, qk_circuit_free};
use qasmkit_c::ffi::sim::{
    QK_OUTPUT_SAMPLES, QK_OUTPUT_STABILIZER_SAMPLES, QK_OUTPUT_STATEVECTOR,
    QK_PARAM_SLOT_EXPRESSION, QK_PARAM_SLOT_GATE, QK_PAULI_X, QK_PAULI_Z, QK_PRECISION_DOUBLE,
    QK_PRECISION_SINGLE, QK_SAMPLE_ALGO_AUTO, QK_SAMPLE_ALGO_STABILIZER,
    QK_SAMPLE_ALGO_STATEVECTOR, QK_SAMPLING_STABILIZER, QK_SAMPLING_STABILIZER_JOINT,
    QkClassicalRegisterView, QkCompileOptions, QkComplexF32, QkComplexF64, QkExecutionPlan,
    QkParameterBinding, QkParameterSlot, QkParameterizedPlan, QkPauliOp, QkPauliTerm,
    QkResourceEstimate, QkResourceLimits, QkRunOptions, QkSampleMetadata, QkSampleResult,
    QkSimulator, QkStatevector, QkStatevector32, qk_compile_options_init,
    qk_execution_plan_estimated_ir_bytes, qk_execution_plan_execution_width,
    qk_execution_plan_free, qk_execution_plan_gate_count, qk_execution_plan_kernel_count,
    qk_execution_plan_kernel_span_count, qk_execution_plan_kernel_span_get,
    qk_execution_plan_num_qubits, qk_execution_plan_span_count, qk_execution_plan_span_get,
    qk_parameterized_plan_bind, qk_parameterized_plan_bind_slots,
    qk_parameterized_plan_execution_width, qk_parameterized_plan_free,
    qk_parameterized_plan_num_parameters, qk_parameterized_plan_num_qubits,
    qk_parameterized_plan_parameter_get, qk_resource_estimate_check, qk_resource_limits_init,
    qk_run_options_init, qk_sample_result_counts_format_bitstring, qk_sample_result_counts_get,
    qk_sample_result_counts_len, qk_sample_result_free, qk_sample_result_has_memory,
    qk_sample_result_layout_count, qk_sample_result_layout_get,
    qk_sample_result_memory_format_bitstring, qk_sample_result_memory_len,
    qk_sample_result_metadata, qk_sample_result_total_shots, qk_simulator_compile,
    qk_simulator_compile_bound, qk_simulator_compile_parameterized,
    qk_simulator_estimate_expectation_resources, qk_simulator_estimate_resources,
    qk_simulator_estimate_run_resources, qk_simulator_evolve, qk_simulator_evolve_parameterized,
    qk_simulator_evolve_single, qk_simulator_evolve_single_parameterized, qk_simulator_expectation,
    qk_simulator_expectation_batch, qk_simulator_expectation_parameterized, qk_simulator_free,
    qk_simulator_new, qk_simulator_run, qk_simulator_run_parameterized, qk_simulator_sample,
    qk_simulator_statevector, qk_simulator_statevector32, qk_simulator_sweep_expectation,
    qk_statevector_amplitudes_view, qk_statevector_apply, qk_statevector_copy_amplitudes,
    qk_statevector_copy_probabilities, qk_statevector_expectation, qk_statevector_free,
    qk_statevector_from_amplitudes, qk_statevector_len, qk_statevector_measure,
    qk_statevector_num_qubits, qk_statevector_probability, qk_statevector_reset,
    qk_statevector_sample, qk_statevector_zero, qk_statevector32_amplitudes_view,
    qk_statevector32_apply, qk_statevector32_copy_amplitudes, qk_statevector32_copy_probabilities,
    qk_statevector32_expectation, qk_statevector32_free, qk_statevector32_from_amplitudes,
    qk_statevector32_len, qk_statevector32_measure, qk_statevector32_num_qubits,
    qk_statevector32_probability, qk_statevector32_reset, qk_statevector32_sample,
    qk_statevector32_zero,
};
use qasmkit_c::ffi::{
    QK_STATUS_BUDGET_EXCEEDED, QK_STATUS_BUFFER_TOO_SMALL, QK_STATUS_OK, QK_STATUS_SIM_ERROR,
    QkError, QkSpan, QkStrView, QkString, qk_error_free, qk_string_free,
};

unsafe fn parse_circuit(src: &str) -> *mut QkCircuit {
    let mut res: *mut QkAnalysisResult = ptr::null_mut();
    let mut err: *mut QkError = ptr::null_mut();
    assert_eq!(
        unsafe { qk_analyze(QkStrView::from_str(src), ptr::null(), &mut res, &mut err) },
        QK_STATUS_OK
    );
    assert!(err.is_null());
    assert!(unsafe { qk_analysis_ok(res) });

    let mut prog: *mut QkProgram = ptr::null_mut();
    assert_eq!(
        unsafe { qk_analysis_program(res, &mut prog, &mut err) },
        QK_STATUS_OK
    );
    assert!(err.is_null());

    let mut circ: *mut QkCircuit = ptr::null_mut();
    assert_eq!(
        unsafe { qk_program_to_ir(prog, ptr::null(), &mut circ, &mut err) },
        QK_STATUS_OK
    );
    assert!(err.is_null());

    unsafe {
        qk_program_free(prog);
        qk_analysis_free(res);
    }
    circ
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

unsafe fn view_to_string(v: QkStrView) -> String {
    if v.ptr.is_null() || v.len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(v.ptr.cast::<u8>(), v.len) };
    std::str::from_utf8(bytes).expect("valid utf-8").to_string()
}

#[test]
fn simulator_bell_evolve_f64_f32_and_zero_copy_views() {
    let bell_qasm = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
h q[0];
cx q[0], q[1];
"#;

    unsafe {
        let circ = parse_circuit(bell_qasm);
        let mut sim: *mut QkSimulator = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(ptr::null(), ptr::null(), &mut sim, &mut err),
            QK_STATUS_OK
        );

        let mut plan: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile(sim, circ, QK_OUTPUT_STATEVECTOR, &mut plan, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_execution_plan_num_qubits(plan), 2);
        assert_eq!(qk_execution_plan_execution_width(plan), 2);
        assert_eq!(qk_execution_plan_gate_count(plan), 2);
        assert!(qk_execution_plan_kernel_count(plan) >= 1);
        assert_eq!(qk_execution_plan_estimated_ir_bytes(plan), 0);
        let span_count = qk_execution_plan_span_count(plan);
        assert!(span_count >= 2);
        let mut span = QkSpan {
            source_id: 0,
            start: 0,
            end: 0,
            is_dummy: false,
        };
        assert_eq!(qk_execution_plan_span_get(plan, 0, &mut span), QK_STATUS_OK);
        assert!(span.end > span.start);

        let mut kspan_count = 0usize;
        assert_eq!(
            qk_execution_plan_kernel_span_count(plan, 0, &mut kspan_count),
            QK_STATUS_OK
        );
        assert!(kspan_count >= 1);
        assert_eq!(
            qk_execution_plan_kernel_span_get(plan, 0, 0, &mut span),
            QK_STATUS_OK
        );

        // Evolve f64
        let mut sv: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_simulator_evolve(sim, plan, &mut sv, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_statevector_num_qubits(sv), 2);
        assert_eq!(qk_statevector_len(sv), 4);

        let mut view_ptr: *const QkComplexF64 = ptr::null();
        let mut view_len = 0usize;
        assert_eq!(
            qk_statevector_amplitudes_view(sv, &mut view_ptr, &mut view_len, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(view_len, 4);
        let amps = std::slice::from_raw_parts(view_ptr, view_len);
        let inv_sqrt2 = std::f64::consts::FRAC_1_SQRT_2;
        assert!((amps[0].re - inv_sqrt2).abs() < 1e-12);
        assert!(amps[0].im.abs() < 1e-12);
        assert!(amps[1].re.abs() < 1e-12 && amps[2].re.abs() < 1e-12);
        assert!((amps[3].re - inv_sqrt2).abs() < 1e-12);

        // Buffer-too-small check on copy_amplitudes (must not partial-write)
        let mut small_buf = [QkComplexF64 { re: 99.0, im: 99.0 }; 2];
        assert_eq!(
            qk_statevector_copy_amplitudes(sv, small_buf.as_mut_ptr(), 2, &mut err),
            QK_STATUS_BUFFER_TOO_SMALL
        );
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();
        assert_eq!(small_buf[0].re, 99.0);

        let mut full_buf = [QkComplexF64 { re: 0.0, im: 0.0 }; 4];
        assert_eq!(
            qk_statevector_copy_amplitudes(sv, full_buf.as_mut_ptr(), 4, &mut err),
            QK_STATUS_OK
        );
        assert!((full_buf[3].re - inv_sqrt2).abs() < 1e-12);

        // Convenience statevector() matches evolve()
        let mut sv_direct: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_simulator_statevector(sim, circ, &mut sv_direct, &mut err),
            QK_STATUS_OK
        );
        let mut p3 = 0.0;
        assert_eq!(
            qk_statevector_probability(sv_direct, 3, &mut p3, &mut err),
            QK_STATUS_OK
        );
        assert!((p3 - 0.5).abs() < 1e-12);

        // Single-precision simulator + evolve_single + statevector32
        let mut copts = QkCompileOptions {
            struct_size: size_of::<QkCompileOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_compile_options_init(&mut copts), QK_STATUS_OK);
        copts.precision = QK_PRECISION_SINGLE;
        let mut sim32: *mut QkSimulator = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(&copts, ptr::null(), &mut sim32, &mut err),
            QK_STATUS_OK
        );
        let mut plan32: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile(sim32, circ, QK_OUTPUT_STATEVECTOR, &mut plan32, &mut err),
            QK_STATUS_OK
        );
        let mut sv32: *mut QkStatevector32 = ptr::null_mut();
        assert_eq!(
            qk_simulator_evolve_single(sim32, plan32, &mut sv32, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_statevector32_num_qubits(sv32), 2);
        assert_eq!(qk_statevector32_len(sv32), 4);
        let mut v32_ptr: *const QkComplexF32 = ptr::null();
        let mut v32_len = 0usize;
        assert_eq!(
            qk_statevector32_amplitudes_view(sv32, &mut v32_ptr, &mut v32_len, &mut err),
            QK_STATUS_OK
        );
        let amps32 = std::slice::from_raw_parts(v32_ptr, v32_len);
        assert!((amps32[0].re - inv_sqrt2 as f32).abs() < 1e-5);
        assert!((amps32[3].re - inv_sqrt2 as f32).abs() < 1e-5);

        let mut sv32_direct: *mut QkStatevector32 = ptr::null_mut();
        assert_eq!(
            qk_simulator_statevector32(sim32, circ, &mut sv32_direct, &mut err),
            QK_STATUS_OK
        );
        let mut probs32 = [0.0f64; 4];
        assert_eq!(
            qk_statevector32_copy_probabilities(sv32_direct, probs32.as_mut_ptr(), 4, &mut err),
            QK_STATUS_OK
        );
        assert!((probs32[0] - 0.5).abs() < 1e-5);
        assert!((probs32[3] - 0.5).abs() < 1e-5);

        qk_statevector32_free(sv32_direct);
        qk_statevector32_free(sv32);
        qk_execution_plan_free(plan32);
        qk_simulator_free(sim32);
        qk_statevector_free(sv_direct);
        qk_statevector_free(sv);
        qk_execution_plan_free(plan);
        qk_simulator_free(sim);
        qk_circuit_free(circ);
    }
}

#[test]
fn simulator_sampling_determinism_layout_memory_and_wide_clifford() {
    let bell_meas = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q[0] -> c[0];
measure q[1] -> c[1];
"#;

    unsafe {
        let circ = parse_circuit(bell_meas);
        let mut sim: *mut QkSimulator = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(ptr::null(), ptr::null(), &mut sim, &mut err),
            QK_STATUS_OK
        );

        let mut ropts = QkRunOptions {
            struct_size: size_of::<QkRunOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
        ropts.shots = 64;
        ropts.seed = 42;
        ropts.memory = true;

        let mut r1: *mut QkSampleResult = ptr::null_mut();
        let mut r2: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_simulator_sample(
                sim,
                circ,
                &ropts,
                QK_SAMPLE_ALGO_STATEVECTOR,
                &mut r1,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_simulator_sample(
                sim,
                circ,
                &ropts,
                QK_SAMPLE_ALGO_STATEVECTOR,
                &mut r2,
                &mut err
            ),
            QK_STATUS_OK
        );

        let mut meta: QkSampleMetadata = std::mem::zeroed();
        assert_eq!(qk_sample_result_metadata(r1, &mut meta), QK_STATUS_OK);
        assert_eq!(meta.precision, QK_PRECISION_DOUBLE);
        assert_eq!(meta.shots, 64);
        assert_eq!(meta.seed, 42);
        assert_eq!(meta.num_qubits, 2);
        assert!(!view_to_string(meta.rng).is_empty());

        assert_eq!(qk_sample_result_total_shots(r1), 64);
        assert_eq!(qk_sample_result_layout_count(r1), 1);
        let mut reg: QkClassicalRegisterView = std::mem::zeroed();
        assert_eq!(qk_sample_result_layout_get(r1, 0, &mut reg), QK_STATUS_OK);
        assert_eq!(view_to_string(reg.name), "c");
        assert_eq!(reg.offset, 0);
        assert_eq!(reg.width, 2);

        let counts_len = qk_sample_result_counts_len(r1);
        assert!(counts_len == 2);
        let mut total = 0u64;
        for i in 0..counts_len {
            let mut words: *const u64 = ptr::null();
            let mut word_len = 0usize;
            let mut bit_width = 0usize;
            let mut count = 0u64;
            assert_eq!(
                qk_sample_result_counts_get(
                    r1,
                    i,
                    &mut words,
                    &mut word_len,
                    &mut bit_width,
                    &mut count
                ),
                QK_STATUS_OK
            );
            assert_eq!(word_len, 1);
            assert_eq!(bit_width, 2);
            let w0 = *words;
            assert!(w0 == 0b00 || w0 == 0b11);
            total += count;

            let mut bs = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_sample_result_counts_format_bitstring(r1, i, &mut bs, &mut err),
                QK_STATUS_OK
            );
            let formatted = take_qk_string(bs);
            assert!(formatted == "00" || formatted == "11");
        }
        assert_eq!(total, 64);

        // Fixed-seed determinism on per-shot memory
        assert!(qk_sample_result_has_memory(r1));
        assert_eq!(qk_sample_result_memory_len(r1), 64);
        for s in 0..64 {
            let mut s1 = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            let mut s2 = QkString {
                ptr: ptr::null_mut(),
                len: 0,
            };
            assert_eq!(
                qk_sample_result_memory_format_bitstring(r1, s, &mut s1, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(
                qk_sample_result_memory_format_bitstring(r2, s, &mut s2, &mut err),
                QK_STATUS_OK
            );
            assert_eq!(take_qk_string(s1), take_qk_string(s2));
        }

        // Wide (> 64 bit) 70-qubit GHZ Clifford stabilizer sampling
        let mut qasm70 = String::from(
            "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[70];\ncreg c[70];\nh q[0];\n",
        );
        for i in 0..69 {
            qasm70.push_str(&format!("cx q[{i}], q[{}];\n", i + 1));
        }
        for i in 0..70 {
            qasm70.push_str(&format!("measure q[{i}] -> c[{i}];\n"));
        }
        let circ70 = parse_circuit(&qasm70);
        let mut r70: *mut QkSampleResult = ptr::null_mut();
        ropts.shots = 16;
        ropts.memory = false;
        assert_eq!(
            qk_simulator_sample(
                sim,
                circ70,
                &ropts,
                QK_SAMPLE_ALGO_STABILIZER,
                &mut r70,
                &mut err
            ),
            QK_STATUS_OK
        );
        let mut meta70: QkSampleMetadata = std::mem::zeroed();
        assert_eq!(qk_sample_result_metadata(r70, &mut meta70), QK_STATUS_OK);
        assert!(
            meta70.algorithm == QK_SAMPLING_STABILIZER
                || meta70.algorithm == QK_SAMPLING_STABILIZER_JOINT
        );
        assert_eq!(meta70.num_qubits, 70);
        let mut w70: *const u64 = ptr::null();
        let mut w70_len = 0usize;
        let mut b70_width = 0usize;
        let mut c70 = 0u64;
        assert_eq!(
            qk_sample_result_counts_get(r70, 0, &mut w70, &mut w70_len, &mut b70_width, &mut c70),
            QK_STATUS_OK
        );
        assert_eq!(w70_len, 2); // ceil(70 / 64) == 2 words
        assert_eq!(b70_width, 70);
        let words_slice = std::slice::from_raw_parts(w70, w70_len);
        // GHZ outcomes are all-0 or all-1 across 70 bits
        let is_all_zero = words_slice[0] == 0 && words_slice[1] == 0;
        let is_all_one = words_slice[0] == u64::MAX && words_slice[1] == ((1u64 << 6) - 1);
        assert!(is_all_zero || is_all_one);

        // Also test compile(..., QK_OUTPUT_STABILIZER_SAMPLES) + run()
        let mut stab_plan: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile(
                sim,
                circ70,
                QK_OUTPUT_STABILIZER_SAMPLES,
                &mut stab_plan,
                &mut err
            ),
            QK_STATUS_OK
        );
        let mut r70_run: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_simulator_run(sim, stab_plan, &ropts, &mut r70_run, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_sample_result_total_shots(r70_run), 16);

        // Also test auto sampling on bell_meas
        let mut r_auto: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_simulator_sample(
                sim,
                circ,
                &ropts,
                QK_SAMPLE_ALGO_AUTO,
                &mut r_auto,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(qk_sample_result_total_shots(r_auto), 16);

        qk_sample_result_free(r_auto);
        qk_sample_result_free(r70_run);
        qk_execution_plan_free(stab_plan);
        qk_sample_result_free(r70);
        qk_circuit_free(circ70);
        qk_sample_result_free(r2);
        qk_sample_result_free(r1);
        qk_simulator_free(sim);
        qk_circuit_free(circ);
    }
}

#[test]
fn simulator_expectation_resource_estimates_and_budget_check() {
    let bell_qasm = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
h q[0];
cx q[0], q[1];
"#;

    unsafe {
        let circ = parse_circuit(bell_qasm);
        let mut sim: *mut QkSimulator = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(ptr::null(), ptr::null(), &mut sim, &mut err),
            QK_STATUS_OK
        );

        let mut plan: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile(sim, circ, QK_OUTPUT_STATEVECTOR, &mut plan, &mut err),
            QK_STATUS_OK
        );

        // <Phi+| Z0 Z1 |Phi+> == 1.0, <Phi+| X0 X1 |Phi+> == 1.0, <Phi+| Z0 |Phi+> == 0.0
        let zz_ops = [
            QkPauliOp {
                qubit: 0,
                pauli: QK_PAULI_Z,
            },
            QkPauliOp {
                qubit: 1,
                pauli: QK_PAULI_Z,
            },
        ];
        let xx_ops = [
            QkPauliOp {
                qubit: 0,
                pauli: QK_PAULI_X,
            },
            QkPauliOp {
                qubit: 1,
                pauli: QK_PAULI_X,
            },
        ];
        let terms = [
            QkPauliTerm {
                coeff: 0.5,
                ops: zz_ops.as_ptr(),
                op_count: zz_ops.len(),
            },
            QkPauliTerm {
                coeff: 0.5,
                ops: xx_ops.as_ptr(),
                op_count: xx_ops.len(),
            },
        ];

        let mut exp_val = 0.0;
        assert_eq!(
            qk_simulator_expectation(
                sim,
                plan,
                terms.as_ptr(),
                terms.len(),
                &mut exp_val,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!((exp_val - 1.0).abs() < 1e-12);

        // expectation_batch + buffer-too-small check
        let plans = [
            plan as *const QkExecutionPlan,
            plan as *const QkExecutionPlan,
        ];
        let mut small = [42.0f64; 1];
        assert_eq!(
            qk_simulator_expectation_batch(
                sim,
                plans.as_ptr(),
                plans.len(),
                terms.as_ptr(),
                terms.len(),
                small.as_mut_ptr(),
                small.len(),
                &mut err
            ),
            QK_STATUS_BUFFER_TOO_SMALL
        );
        qk_error_free(err);
        err = ptr::null_mut();
        assert_eq!(small[0], 42.0);

        let mut batch_out = [0.0f64; 2];
        assert_eq!(
            qk_simulator_expectation_batch(
                sim,
                plans.as_ptr(),
                plans.len(),
                terms.as_ptr(),
                terms.len(),
                batch_out.as_mut_ptr(),
                batch_out.len(),
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!((batch_out[0] - 1.0).abs() < 1e-12);
        assert!((batch_out[1] - 1.0).abs() < 1e-12);

        // Resource estimates: statevector, run, expectation + standalone check
        let mut est: QkResourceEstimate = std::mem::zeroed();
        assert_eq!(
            qk_simulator_estimate_resources(sim, plan, &mut est, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(est.state_bytes, 4 * 16);
        assert_eq!(qk_resource_estimate_check(&est, &mut err), QK_STATUS_OK);

        let mut exp_est: QkResourceEstimate = std::mem::zeroed();
        assert_eq!(
            qk_simulator_estimate_expectation_resources(
                sim,
                plan,
                terms.as_ptr(),
                terms.len(),
                &mut exp_est,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(qk_resource_estimate_check(&exp_est, &mut err), QK_STATUS_OK);

        // Tight limits: estimate succeeds unchecked, check() returns BUDGET_EXCEEDED!
        let mut tight = QkResourceLimits {
            struct_size: size_of::<QkResourceLimits>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_resource_limits_init(&mut tight), QK_STATUS_OK);
        tight.max_bytes = 16; // less than 64 bytes needed for 2-qubit f64 statevector
        let mut tight_sim: *mut QkSimulator = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(ptr::null(), &tight, &mut tight_sim, &mut err),
            QK_STATUS_OK
        );
        let mut tight_est: QkResourceEstimate = std::mem::zeroed();
        assert_eq!(
            qk_simulator_estimate_resources(tight_sim, plan, &mut tight_est, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(tight_est.limit_max_bytes, 16);
        assert_eq!(
            qk_resource_estimate_check(&tight_est, &mut err),
            QK_STATUS_BUDGET_EXCEEDED
        );
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();

        // estimate_run_resources on a sampling plan
        let mut sample_plan: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile(sim, circ, QK_OUTPUT_SAMPLES, &mut sample_plan, &mut err),
            QK_STATUS_OK
        );
        let mut ropts = QkRunOptions {
            struct_size: size_of::<QkRunOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
        ropts.shots = 100;
        let mut run_est: QkResourceEstimate = std::mem::zeroed();
        assert_eq!(
            qk_simulator_estimate_run_resources(sim, sample_plan, &ropts, &mut run_est, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(run_est.shots, 100);
        assert!(run_est.has_algorithm);
        assert_eq!(qk_resource_estimate_check(&run_est, &mut err), QK_STATUS_OK);

        qk_execution_plan_free(sample_plan);
        qk_simulator_free(tight_sim);
        qk_execution_plan_free(plan);
        qk_simulator_free(sim);
        qk_circuit_free(circ);
    }
}

#[test]
fn simulator_parameterized_slots_bind_sweep_and_compile_bound() {
    // rx(0.0) has a direct Gate slot; rx(0.0 + 0.0) has Expression slots.
    let qasm = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[1];
creg c[1];
rx(0.0) q[0];
measure q[0] -> c[0];
"#;
    let unitary_qasm = r#"OPENQASM 2.0;
include "qelib1.inc";
qreg q[1];
rx(0.0) q[0];
"#;

    unsafe {
        let circ_meas = parse_circuit(qasm);
        let circ = parse_circuit(unitary_qasm);
        let mut sim: *mut QkSimulator = ptr::null_mut();
        let mut err: *mut QkError = ptr::null_mut();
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
        assert_eq!(qk_parameterized_plan_num_qubits(pplan), 1);
        assert_eq!(qk_parameterized_plan_execution_width(pplan), 1);
        assert_eq!(qk_parameterized_plan_num_parameters(pplan), 1);

        let mut slot: QkParameterSlot = std::mem::zeroed();
        assert_eq!(
            qk_parameterized_plan_parameter_get(pplan, 0, &mut slot),
            QK_STATUS_OK
        );
        assert!(slot.kind == QK_PARAM_SLOT_GATE || slot.kind == QK_PARAM_SLOT_EXPRESSION);

        // Bind theta = PI -> |1>, <Z> == -1.0
        let z_op = [QkPauliOp {
            qubit: 0,
            pauli: QK_PAULI_Z,
        }];
        let z_term = [QkPauliTerm {
            coeff: 1.0,
            ops: z_op.as_ptr(),
            op_count: 1,
        }];
        let theta_pi = [PI];
        assert_eq!(
            qk_parameterized_plan_bind(pplan, theta_pi.as_ptr(), 1, &mut err),
            QK_STATUS_OK
        );
        let mut val = 0.0;
        assert_eq!(
            qk_simulator_expectation_parameterized(
                sim,
                pplan,
                z_term.as_ptr(),
                1,
                &mut val,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!((val - (-1.0)).abs() < 1e-12);

        // Evolve parameterized
        let mut sv: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_simulator_evolve_parameterized(sim, pplan, &mut sv, &mut err),
            QK_STATUS_OK
        );
        let mut p1 = 0.0;
        assert_eq!(
            qk_statevector_probability(sv, 1, &mut p1, &mut err),
            QK_STATUS_OK
        );
        assert!((p1 - 1.0).abs() < 1e-12);
        qk_statevector_free(sv);

        // bind_slots back to 0.0 -> |0>, <Z> == +1.0
        let binding0 = [QkParameterBinding { slot, value: 0.0 }];
        assert_eq!(
            qk_parameterized_plan_bind_slots(pplan, binding0.as_ptr(), 1, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_simulator_expectation_parameterized(
                sim,
                pplan,
                z_term.as_ptr(),
                1,
                &mut val,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!((val - 1.0).abs() < 1e-12);

        // sweep_expectation across [0, pi/2, pi] -> [1.0, 0.0, -1.0]
        let sweep_params = [0.0, FRAC_PI_2, PI];
        let mut sweep_out = [0.0f64; 3];
        assert_eq!(
            qk_simulator_sweep_expectation(
                sim,
                pplan,
                sweep_params.as_ptr(),
                sweep_params.len(),
                z_term.as_ptr(),
                1,
                sweep_out.as_mut_ptr(),
                sweep_out.len(),
                &mut err
            ),
            QK_STATUS_OK
        );
        assert!((sweep_out[0] - 1.0).abs() < 1e-12);
        assert!(sweep_out[1].abs() < 1e-12);
        assert!((sweep_out[2] - (-1.0)).abs() < 1e-12);

        // compile_bound with explicit slot -> PI
        let binding_pi = [QkParameterBinding { slot, value: PI }];
        let mut bound_plan: *mut QkExecutionPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile_bound(
                sim,
                circ,
                QK_OUTPUT_STATEVECTOR,
                binding_pi.as_ptr(),
                1,
                &mut bound_plan,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_simulator_expectation(sim, bound_plan, z_term.as_ptr(), 1, &mut val, &mut err),
            QK_STATUS_OK
        );
        assert!((val - (-1.0)).abs() < 1e-12);

        // run_parameterized on measured circuit
        let mut pplan_meas: *mut QkParameterizedPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile_parameterized(
                sim,
                circ_meas,
                QK_OUTPUT_SAMPLES,
                &mut pplan_meas,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_parameterized_plan_bind(pplan_meas, theta_pi.as_ptr(), 1, &mut err),
            QK_STATUS_OK
        );
        let mut ropts = QkRunOptions {
            struct_size: size_of::<QkRunOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
        ropts.shots = 16;
        let mut sr: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_simulator_run_parameterized(sim, pplan_meas, &ropts, &mut sr, &mut err),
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

        // Single-precision evolve_single_parameterized
        let mut copts = QkCompileOptions {
            struct_size: size_of::<QkCompileOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_compile_options_init(&mut copts), QK_STATUS_OK);
        copts.precision = QK_PRECISION_SINGLE;
        let mut sim32: *mut QkSimulator = ptr::null_mut();
        assert_eq!(
            qk_simulator_new(&copts, ptr::null(), &mut sim32, &mut err),
            QK_STATUS_OK
        );
        let mut pplan32: *mut QkParameterizedPlan = ptr::null_mut();
        assert_eq!(
            qk_simulator_compile_parameterized(
                sim32,
                circ,
                QK_OUTPUT_STATEVECTOR,
                &mut pplan32,
                &mut err
            ),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_parameterized_plan_bind(pplan32, theta_pi.as_ptr(), 1, &mut err),
            QK_STATUS_OK
        );
        let mut sv32: *mut QkStatevector32 = ptr::null_mut();
        assert_eq!(
            qk_simulator_evolve_single_parameterized(sim32, pplan32, &mut sv32, &mut err),
            QK_STATUS_OK
        );
        let mut p1_32 = 0.0;
        assert_eq!(
            qk_statevector32_probability(sv32, 1, &mut p1_32, &mut err),
            QK_STATUS_OK
        );
        assert!((p1_32 - 1.0).abs() < 1e-5);

        qk_statevector32_free(sv32);
        qk_parameterized_plan_free(pplan32);
        qk_simulator_free(sim32);
        qk_sample_result_free(sr);
        qk_parameterized_plan_free(pplan_meas);
        qk_execution_plan_free(bound_plan);
        qk_parameterized_plan_free(pplan);
        qk_simulator_free(sim);
        qk_circuit_free(circ);
        qk_circuit_free(circ_meas);
    }
}

#[test]
fn statevector_direct_operations_f64_and_f32() {
    unsafe {
        let mut err: *mut QkError = ptr::null_mut();

        // f64: zero -> H(0) -> CX(0, 1) -> measure(0) -> reset(0)
        let mut sv: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_statevector_zero(2, ptr::null(), &mut sv, &mut err),
            QK_STATUS_OK
        );
        let q0 = [0u32];
        let q01 = [0u32, 1u32];
        assert_eq!(
            qk_statevector_apply(sv, QK_GATE_H, ptr::null(), 0, q0.as_ptr(), 1, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(
            qk_statevector_apply(sv, QK_GATE_CX, ptr::null(), 0, q01.as_ptr(), 2, &mut err),
            QK_STATUS_OK
        );

        let mut probs = [0.0f64; 4];
        assert_eq!(
            qk_statevector_copy_probabilities(sv, probs.as_mut_ptr(), 4, &mut err),
            QK_STATUS_OK
        );
        assert!((probs[0] - 0.5).abs() < 1e-12);
        assert!((probs[3] - 0.5).abs() < 1e-12);

        // Expectation <Z0 Z1> == 1.0
        let zz_ops = [
            QkPauliOp {
                qubit: 0,
                pauli: QK_PAULI_Z,
            },
            QkPauliOp {
                qubit: 1,
                pauli: QK_PAULI_Z,
            },
        ];
        let terms = [QkPauliTerm {
            coeff: 1.0,
            ops: zz_ops.as_ptr(),
            op_count: 2,
        }];
        let mut ev = 0.0;
        assert_eq!(
            qk_statevector_expectation(sv, terms.as_ptr(), 1, &mut ev, &mut err),
            QK_STATUS_OK
        );
        assert!((ev - 1.0).abs() < 1e-12);

        // Sample directly from statevector
        let mut ropts = QkRunOptions {
            struct_size: size_of::<QkRunOptions>(),
            ..std::mem::zeroed()
        };
        assert_eq!(qk_run_options_init(&mut ropts), QK_STATUS_OK);
        ropts.shots = 32;
        ropts.seed = 7;
        let mut sr: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_statevector_sample(sv, q01.as_ptr(), 2, &ropts, &mut sr, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_sample_result_total_shots(sr), 32);
        qk_sample_result_free(sr);

        // Measure qubit 0 with threshold 0.9 -> collapses to |11> (outcome = true)
        let mut bit = false;
        assert_eq!(
            qk_statevector_measure(sv, 0, 0.9, &mut bit, &mut err),
            QK_STATUS_OK
        );
        assert!(bit);
        let mut p3 = 0.0;
        assert_eq!(
            qk_statevector_probability(sv, 3, &mut p3, &mut err),
            QK_STATUS_OK
        );
        assert!((p3 - 1.0).abs() < 1e-12);

        // Reset qubit 0 -> |10> (index 2 in little-endian: q0=0, q1=1)
        assert_eq!(qk_statevector_reset(sv, 0, 0.5, &mut err), QK_STATUS_OK);
        let mut p2 = 0.0;
        assert_eq!(
            qk_statevector_probability(sv, 2, &mut p2, &mut err),
            QK_STATUS_OK
        );
        assert!((p2 - 1.0).abs() < 1e-12);
        qk_statevector_free(sv);

        // from_amplitudes valid & invalid (non-unit norm)
        let valid_amps = [
            QkComplexF64 { re: 0.0, im: 0.0 },
            QkComplexF64 { re: 0.0, im: 1.0 },
        ];
        let mut sv_from: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_statevector_from_amplitudes(
                valid_amps.as_ptr(),
                valid_amps.len(),
                ptr::null(),
                &mut sv_from,
                &mut err
            ),
            QK_STATUS_OK
        );
        let mut p1 = 0.0;
        assert_eq!(
            qk_statevector_probability(sv_from, 1, &mut p1, &mut err),
            QK_STATUS_OK
        );
        assert!((p1 - 1.0).abs() < 1e-12);
        qk_statevector_free(sv_from);

        let bad_amps = [
            QkComplexF64 { re: 2.0, im: 0.0 },
            QkComplexF64 { re: 0.0, im: 0.0 },
        ];
        let mut sv_bad: *mut QkStatevector = ptr::null_mut();
        assert_eq!(
            qk_statevector_from_amplitudes(
                bad_amps.as_ptr(),
                bad_amps.len(),
                ptr::null(),
                &mut sv_bad,
                &mut err
            ),
            QK_STATUS_SIM_ERROR
        );
        assert!(sv_bad.is_null());
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();

        // f32 symmetric direct operations
        let mut sv32: *mut QkStatevector32 = ptr::null_mut();
        assert_eq!(
            qk_statevector32_zero(1, ptr::null(), &mut sv32, &mut err),
            QK_STATUS_OK
        );
        let pi_param = [PI];
        assert_eq!(
            qk_statevector32_apply(
                sv32,
                QK_GATE_RX,
                pi_param.as_ptr(),
                1,
                q0.as_ptr(),
                1,
                &mut err
            ),
            QK_STATUS_OK
        );
        let mut bit32 = false;
        assert_eq!(
            qk_statevector32_measure(sv32, 0, 0.5, &mut bit32, &mut err),
            QK_STATUS_OK
        );
        assert!(bit32);
        assert_eq!(qk_statevector32_reset(sv32, 0, 0.5, &mut err), QK_STATUS_OK);
        let z0_op = [QkPauliOp {
            qubit: 0,
            pauli: QK_PAULI_Z,
        }];
        let z0_term = [QkPauliTerm {
            coeff: 1.0,
            ops: z0_op.as_ptr(),
            op_count: 1,
        }];
        let mut ev32 = 0.0;
        assert_eq!(
            qk_statevector32_expectation(sv32, z0_term.as_ptr(), 1, &mut ev32, &mut err),
            QK_STATUS_OK
        );
        assert!((ev32 - 1.0).abs() < 1e-5);

        let mut sr32: *mut QkSampleResult = ptr::null_mut();
        assert_eq!(
            qk_statevector32_sample(sv32, q0.as_ptr(), 1, &ropts, &mut sr32, &mut err),
            QK_STATUS_OK
        );
        assert_eq!(qk_sample_result_total_shots(sr32), 32);
        qk_sample_result_free(sr32);
        qk_statevector32_free(sv32);

        let amps32 = [
            QkComplexF32 { re: 0.0, im: 0.0 },
            QkComplexF32 { re: 1.0, im: 0.0 },
        ];
        let mut sv32_from: *mut QkStatevector32 = ptr::null_mut();
        assert_eq!(
            qk_statevector32_from_amplitudes(
                amps32.as_ptr(),
                amps32.len(),
                ptr::null(),
                &mut sv32_from,
                &mut err
            ),
            QK_STATUS_OK
        );
        let mut copied32 = [QkComplexF32 { re: 0.0, im: 0.0 }; 2];
        assert_eq!(
            qk_statevector32_copy_amplitudes(sv32_from, copied32.as_mut_ptr(), 2, &mut err),
            QK_STATUS_OK
        );
        assert!((copied32[1].re - 1.0).abs() < 1e-6);
        qk_statevector32_free(sv32_from);
    }
}
