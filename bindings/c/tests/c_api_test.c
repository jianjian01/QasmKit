#include "qasmkit.h"

#include <assert.h>
#include <stdalign.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

/* Compile-time C11 ABI layout checks */
_Static_assert(sizeof(QkComplexF64) == 2 * sizeof(double), "QkComplexF64 size mismatch");
_Static_assert(alignof(QkComplexF64) == alignof(double), "QkComplexF64 align mismatch");
_Static_assert(offsetof(QkComplexF64, re) == 0, "QkComplexF64.re offset mismatch");
_Static_assert(offsetof(QkComplexF64, im) == sizeof(double), "QkComplexF64.im offset mismatch");

_Static_assert(sizeof(QkComplexF32) == 2 * sizeof(float), "QkComplexF32 size mismatch");
_Static_assert(alignof(QkComplexF32) == alignof(float), "QkComplexF32 align mismatch");
_Static_assert(offsetof(QkComplexF32, re) == 0, "QkComplexF32.re offset mismatch");
_Static_assert(offsetof(QkComplexF32, im) == sizeof(float), "QkComplexF32.im offset mismatch");

_Static_assert(offsetof(QkAnalyzeOptions, struct_size) == 0, "QkAnalyzeOptions.struct_size must be first");
_Static_assert(offsetof(QkInputLimits, struct_size) == 0, "QkInputLimits.struct_size must be first");
_Static_assert(offsetof(QkOpView, kind) == 0, "QkOpView.kind must be first");
_Static_assert(offsetof(QkSpan, source_id) == 0, "QkSpan.source_id must be first");
_Static_assert(sizeof(QkStatus) == sizeof(uint32_t), "QkStatus must be uint32_t");
_Static_assert(sizeof(QkStandardGate) == sizeof(uint32_t), "QkStandardGate must be uint32_t");

static QkStrView cstr_view(const char *s) {
    QkStrView v = { s, strlen(s) };
    return v;
}

static void test_abi_version(void) {
    assert(qk_abi_major() == QASMKIT_ABI_MAJOR);
    assert(qk_abi_minor() == QASMKIT_ABI_MINOR);
    QkStrView ver = qk_version_string();
    assert(ver.ptr != NULL);
    assert(ver.len > 0);
}

static void test_detect_version(void) {
    bool found = false;
    QkVersion version = QK_VERSION_AUTO;
    QkError *err = NULL;

    QkStatus st = qk_detect_version(cstr_view("OPENQASM 2.0;\nqreg q[2];"), &found, &version, &err);
    assert(st == QK_STATUS_OK);
    assert(err == NULL);
    assert(found == true);
    assert(version == QK_VERSION_QASM20);

    st = qk_detect_version(cstr_view("// comment\nOPENQASM 3.0;\nqubit q;"), &found, &version, &err);
    assert(st == QK_STATUS_OK);
    assert(err == NULL);
    assert(found == true);
    assert(version == QK_VERSION_QASM30);

    st = qk_detect_version(cstr_view("/* block */ OPENQASM 3.1;"), &found, &version, &err);
    assert(st == QK_STATUS_OK);
    assert(err == NULL);
    assert(found == true);
    assert(version == QK_VERSION_QASM31);

    st = qk_detect_version(cstr_view("qreg q[1];"), &found, &version, &err);
    assert(st == QK_STATUS_OK);
    assert(err == NULL);
    assert(found == false);
    assert(version == QK_VERSION_AUTO);

    /* Invalid UTF-8 produces structured QkError */
    const unsigned char bad_utf8[2] = { 0xFF, 0xFE };
    QkStrView bad_view = { (const char *)bad_utf8, sizeof(bad_utf8) };
    st = qk_detect_version(bad_view, &found, &version, &err);
    assert(st == QK_STATUS_INVALID_ARGUMENT);
    assert(err != NULL);
    assert(qk_error_status(err) == QK_STATUS_INVALID_ARGUMENT);
    assert(qk_error_phase(err) == QK_PHASE_INVALID_INPUT);
    assert(qk_error_message(err).len > 0);
    assert(qk_error_rendered(err).len > 0);
    qk_error_free(err);
    err = NULL;

    /* NULL free is a safe no-op */
    qk_error_free(NULL);
    QkString empty_s = { NULL, 0 };
    qk_string_free(empty_s);
}

static void test_options_protocol(void) {
    QkAnalyzeOptions opts;
    memset(&opts, 0, sizeof(opts));

    /* struct_size == 0 rejected */
    assert(qk_analyze_options_init(&opts) == QK_STATUS_INVALID_ARGUMENT);

    /* struct_size too small rejected */
    opts.struct_size = sizeof(size_t);
    assert(qk_analyze_options_init(&opts) == QK_STATUS_INVALID_ARGUMENT);

    /* struct_size too large rejected */
    opts.struct_size = sizeof(opts) + 8;
    assert(qk_analyze_options_init(&opts) == QK_STATUS_INVALID_ARGUMENT);

    /* Valid init */
    opts.struct_size = sizeof(opts);
    assert(qk_analyze_options_init(&opts) == QK_STATUS_OK);
    assert(opts.version == QK_VERSION_AUTO);
    assert(opts.mode == QK_ANALYZE_STRICT);
    assert(opts.limits == NULL);

    QkInputLimits limits;
    memset(&limits, 0, sizeof(limits));
    limits.struct_size = sizeof(limits);
    assert(qk_input_limits_init(&limits) == QK_STATUS_OK);
    assert(limits.struct_size == sizeof(QkInputLimits));
    assert(limits.max_bytes == (8u << 20));
    opts.limits = &limits;

    QkError *err = NULL;
    assert(qk_analyze_options_validate(&opts, &err) == QK_STATUS_OK);
    assert(err == NULL);
    assert(qk_analyze_options_validate(NULL, &err) == QK_STATUS_OK);
    assert(err == NULL);
}

static void test_op_view_layout(void) {
    QkOpView op;
    memset(&op, 0, sizeof(op));
    op.kind = QK_OP_GATE_CALL;
    op.span.source_id = 0;
    op.span.start = 10;
    op.span.end = 20;
    op.span.is_dummy = false;
    op.payload.gate_call.target_kind = QK_GATE_TARGET_STANDARD;
    op.payload.gate_call.standard_gate = QK_GATE_H;
    op.payload.gate_call.target_qubit_count = 1;
    assert(op.kind == QK_OP_GATE_CALL);
    assert(op.payload.gate_call.standard_gate == QK_GATE_H);
}

static QkIncludeStatus c_test_include_cb(
    QkStrView path,
    QkStrView requester_id,
    void *user_data,
    QkIncludeSink *sink
) {
    (void)requester_id;
    int *calls = (int *)user_data;
    (*calls)++;
    if (path.len == 7 && memcmp(path.ptr, "dyn.inc", 7) == 0) {
        QkStrView content = cstr_view("gate dyn_z a { z a; }\n");
        assert(qk_include_sink_set_content(sink, content) == QK_STATUS_OK);
        return QK_INCLUDE_FOUND;
    }
    return QK_INCLUDE_NOT_FOUND;
}

static void test_m1_frontend_and_ir_traversal(void) {
    const char *src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "include \"dyn.inc\";\n"
        "qreg q[2];\n"
        "creg c[2];\n"
        "h q[0];\n"
        "dyn_z q[0];\n"
        "cx q[0], q[1];\n"
        "measure q[0] -> c[0];\n"
        "measure q[1] -> c[1];\n";

    int cb_calls = 0;
    QkAnalyzeOptions opts;
    memset(&opts, 0, sizeof(opts));
    opts.struct_size = sizeof(opts);
    assert(qk_analyze_options_init(&opts) == QK_STATUS_OK);
    opts.include_callback = c_test_include_cb;
    opts.include_user_data = &cb_calls;

    QkAnalysisResult *res = NULL;
    QkError *err = NULL;
    assert(qk_analyze(cstr_view(src), &opts, &res, &err) == QK_STATUS_OK);
    assert(err == NULL);
    assert(res != NULL);
    assert(qk_analysis_ok(res) == true);
    assert(cb_calls == 1);

    QkProgram *prog = NULL;
    assert(qk_analysis_program(res, &prog, &err) == QK_STATUS_OK);
    assert(qk_program_version(prog) == QK_VERSION_QASM20);

    QkCircuit *circ = NULL;
    assert(qk_program_to_ir(prog, NULL, &circ, &err) == QK_STATUS_OK);
    assert(qk_circuit_num_qubits(circ) == 2);
    assert(qk_circuit_num_clbits(circ) == 2);
    assert(qk_circuit_profile(circ) == QK_PROFILE_STATIC);

    uint32_t entry = qk_circuit_entry_block(circ);
    size_t op_count = 0;
    assert(qk_circuit_block_op_count(circ, entry, &op_count) == QK_STATUS_OK);
    assert(op_count == 5);

    QkOpView op0;
    assert(qk_circuit_block_op_get(circ, entry, 0, &op0) == QK_STATUS_OK);
    assert(op0.kind == QK_OP_GATE_CALL);
    assert(op0.payload.gate_call.target_kind == QK_GATE_TARGET_STANDARD);
    assert(op0.payload.gate_call.standard_gate == QK_GATE_H);
    assert(!op0.span.is_dummy);

    uint32_t target_q = 99;
    assert(qk_circuit_op_target_get(circ, entry, 0, 0, &target_q) == QK_STATUS_OK);
    assert(target_q == 0);

    QkCircuitStats *stats = NULL;
    assert(qk_circuit_stats(circ, NULL, &stats, &err) == QK_STATUS_OK);
    QkCircuitStatsSummary summary;
    assert(qk_circuit_stats_summary(stats, &summary) == QK_STATUS_OK);
    assert(summary.num_qubits == 2);
    assert(summary.measure_count == 2);
    assert(summary.has_exact_depth == true);
    qk_circuit_stats_free(stats);

    QkString q3_out = { NULL, 0 };
    assert(qk_qasm2_to_qasm3(cstr_view("OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n"), NULL, &q3_out, &err) == QK_STATUS_OK);
    assert(q3_out.ptr != NULL && q3_out.len > 0);
    qk_string_free(q3_out);

    qk_circuit_free(circ);
    qk_program_free(prog);
    qk_analysis_free(res);
}

static void test_m1_builder_and_bigint(void) {
    QkCircuitBuilder *b = NULL;
    QkError *err = NULL;
    assert(qk_circuit_builder_new(&b, &err) == QK_STATUS_OK);

    uint32_t qreg = 0, q0 = 0, creg = 0;
    assert(qk_circuit_builder_add_qreg(b, cstr_view("q"), 1, &qreg, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_qubit(b, qreg, 0, &q0, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_bind_physical_qubit(b, q0, 3, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_add_bit_reg(b, cstr_view("c"), 130, &creg, &err) == QK_STATUS_OK);

    uint32_t var_e = 0, big_e = 0, cond_e = 0, then_b = 0;
    const char *big_dec = "340282366920938463463374607431768211498";
    assert(qk_circuit_builder_expr_var(b, creg, &var_e, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_expr_uint_decimal(b, cstr_view(big_dec), &big_e, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_expr_binary(b, QK_BINARY_EQ, var_e, big_e, &cond_e, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_add_block(b, &then_b, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_block_add_gate(
        b, then_b, QK_GATE_TARGET_STANDARD, QK_GATE_X, 0, NULL, 0, NULL, 0, &q0, 1, &err) == QK_STATUS_OK);
    assert(qk_circuit_builder_block_add_if_else(b, 0, cond_e, then_b, false, 0, &err) == QK_STATUS_OK);

    QkCircuit *c = NULL;
    assert(qk_circuit_builder_build(b, NULL, &c, &err) == QK_STATUS_OK);

    bool has_phys = false;
    uint32_t phys = 0;
    assert(qk_circuit_physical_qubit(c, 0, &has_phys, &phys) == QK_STATUS_OK);
    assert(has_phys && phys == 3);

    size_t total_limbs = 0;
    assert(qk_circuit_expr_uint_to_limbs_le(c, big_e, NULL, 0, &total_limbs, &err) == QK_STATUS_BUFFER_TOO_SMALL);
    assert(total_limbs == 3);
    uint64_t limbs[3] = { 0, 0, 0 };
    assert(qk_circuit_expr_uint_to_limbs_le(c, big_e, limbs, 3, &total_limbs, &err) == QK_STATUS_OK);
    assert(limbs[0] == 42 && limbs[1] == 0 && limbs[2] == 1);

    qk_circuit_free(c);
    qk_circuit_builder_free(b);
}

static void test_m2_simulator(void) {
    const char *bell_unitary =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "qreg q[2];\n"
        "h q[0];\n"
        "cx q[0], q[1];\n";

    QkAnalysisResult *res = NULL;
    QkProgram *prog = NULL;
    QkCircuit *circ = NULL;
    QkError *err = NULL;
    assert(qk_analyze(cstr_view(bell_unitary), NULL, &res, &err) == QK_STATUS_OK);
    assert(qk_analysis_ok(res));
    assert(qk_analysis_program(res, &prog, &err) == QK_STATUS_OK);
    assert(qk_program_to_ir(prog, NULL, &circ, &err) == QK_STATUS_OK);

    QkCompileOptions copts;
    memset(&copts, 0, sizeof(copts));
    copts.struct_size = sizeof(copts);
    assert(qk_compile_options_init(&copts) == QK_STATUS_OK);
    assert(copts.precision == QK_PRECISION_DOUBLE);

    QkResourceLimits limits;
    memset(&limits, 0, sizeof(limits));
    limits.struct_size = sizeof(limits);
    assert(qk_resource_limits_init(&limits) == QK_STATUS_OK);
    assert(limits.max_threads == 1);

    QkSimulator *sim = NULL;
    assert(qk_simulator_new(&copts, &limits, &sim, &err) == QK_STATUS_OK);

    QkExecutionPlan *plan = NULL;
    assert(qk_simulator_compile(sim, circ, QK_OUTPUT_STATEVECTOR, &plan, &err) == QK_STATUS_OK);
    assert(qk_execution_plan_num_qubits(plan) == 2);
    assert(qk_execution_plan_gate_count(plan) == 2);

    QkResourceEstimate est;
    memset(&est, 0, sizeof(est));
    assert(qk_simulator_estimate_resources(sim, plan, &est, &err) == QK_STATUS_OK);
    assert(est.state_bytes == 64);
    assert(qk_resource_estimate_check(&est, &err) == QK_STATUS_OK);

    // Budget exceeded via standalone qk_resource_estimate_check
    QkResourceLimits tight = limits;
    tight.max_bytes = 16;
    QkSimulator *tight_sim = NULL;
    assert(qk_simulator_new(NULL, &tight, &tight_sim, &err) == QK_STATUS_OK);
    QkResourceEstimate tight_est;
    memset(&tight_est, 0, sizeof(tight_est));
    assert(qk_simulator_estimate_resources(tight_sim, plan, &tight_est, &err) == QK_STATUS_OK);
    assert(qk_resource_estimate_check(&tight_est, &err) == QK_STATUS_BUDGET_EXCEEDED);
    assert(err != NULL);
    qk_error_free(err);
    err = NULL;
    qk_simulator_free(tight_sim);

    // Evolve + zero-copy amplitudes_view + buffer-too-small check
    QkStatevector *sv = NULL;
    assert(qk_simulator_evolve(sim, plan, &sv, &err) == QK_STATUS_OK);
    const QkComplexF64 *amps = NULL;
    size_t amp_len = 0;
    assert(qk_statevector_amplitudes_view(sv, &amps, &amp_len, &err) == QK_STATUS_OK);
    assert(amp_len == 4);
    assert(amps[0].re > 0.70 && amps[0].re < 0.71);
    assert(amps[3].re > 0.70 && amps[3].re < 0.71);

    QkComplexF64 tiny_buf[2] = { { 7.0, 0.0 }, { 7.0, 0.0 } };
    assert(qk_statevector_copy_amplitudes(sv, tiny_buf, 2, &err) == QK_STATUS_BUFFER_TOO_SMALL);
    qk_error_free(err);
    err = NULL;
    assert(tiny_buf[0].re == 7.0);

    // Pauli expectation <Z0 Z1> == 1.0
    QkPauliOp zz_ops[2] = { { 0, QK_PAULI_Z }, { 1, QK_PAULI_Z } };
    QkPauliTerm zz_term = { 1.0, zz_ops, 2 };
    double ev = 0.0;
    assert(qk_simulator_expectation(sim, plan, &zz_term, 1, &ev, &err) == QK_STATUS_OK);
    assert(ev > 0.999999 && ev < 1.000001);

    // Sampling with fixed seed + memory
    const char *bell_meas =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "qreg q[2];\n"
        "creg c[2];\n"
        "h q[0];\n"
        "cx q[0], q[1];\n"
        "measure q[0] -> c[0];\n"
        "measure q[1] -> c[1];\n";
    QkAnalysisResult *mres = NULL;
    QkProgram *mprog = NULL;
    QkCircuit *mcirc = NULL;
    assert(qk_analyze(cstr_view(bell_meas), NULL, &mres, &err) == QK_STATUS_OK);
    assert(qk_analysis_program(mres, &mprog, &err) == QK_STATUS_OK);
    assert(qk_program_to_ir(mprog, NULL, &mcirc, &err) == QK_STATUS_OK);

    QkRunOptions ropts;
    memset(&ropts, 0, sizeof(ropts));
    ropts.struct_size = sizeof(ropts);
    assert(qk_run_options_init(&ropts) == QK_STATUS_OK);
    ropts.shots = 32;
    ropts.seed = 123;
    ropts.memory = true;

    QkSampleResult *sr = NULL;
    assert(qk_simulator_sample(sim, mcirc, &ropts, QK_SAMPLE_ALGO_AUTO, &sr, &err) == QK_STATUS_OK);
    assert(qk_sample_result_total_shots(sr) == 32);
    assert(qk_sample_result_has_memory(sr));
    assert(qk_sample_result_memory_len(sr) == 32);
    assert(qk_sample_result_layout_count(sr) == 1);
    QkClassicalRegisterView reg;
    assert(qk_sample_result_layout_get(sr, 0, &reg) == QK_STATUS_OK);
    assert(reg.width == 2);

    // Parameterized plan + slot inspection + non-const sweep_expectation + compile_bound
    const char *rx_src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "qreg q[1];\n"
        "rx(0.0) q[0];\n";
    QkAnalysisResult *pres = NULL;
    QkProgram *pprog = NULL;
    QkCircuit *pcirc = NULL;
    assert(qk_analyze(cstr_view(rx_src), NULL, &pres, &err) == QK_STATUS_OK);
    assert(qk_analysis_program(pres, &pprog, &err) == QK_STATUS_OK);
    assert(qk_program_to_ir(pprog, NULL, &pcirc, &err) == QK_STATUS_OK);

    QkParameterizedPlan *pplan = NULL;
    assert(qk_simulator_compile_parameterized(sim, pcirc, QK_OUTPUT_STATEVECTOR, &pplan, &err) == QK_STATUS_OK);
    assert(qk_parameterized_plan_num_parameters(pplan) == 1);
    QkParameterSlot slot;
    assert(qk_parameterized_plan_parameter_get(pplan, 0, &slot) == QK_STATUS_OK);

    QkPauliOp z0_op = { 0, QK_PAULI_Z };
    QkPauliTerm z0_term = { 1.0, &z0_op, 1 };
    double sweep_params[2] = { 0.0, 3.14159265358979323846 };
    double sweep_out[2] = { 0.0, 0.0 };
    assert(qk_simulator_sweep_expectation(
        sim, pplan, sweep_params, 2, &z0_term, 1, sweep_out, 2, &err) == QK_STATUS_OK);
    assert(sweep_out[0] > 0.999999 && sweep_out[1] < -0.999999);

    QkParameterBinding b_pi = { slot, 3.14159265358979323846 };
    QkExecutionPlan *bound_plan = NULL;
    assert(qk_simulator_compile_bound(
        sim, pcirc, QK_OUTPUT_STATEVECTOR, &b_pi, 1, &bound_plan, &err) == QK_STATUS_OK);
    double bound_ev = 0.0;
    assert(qk_simulator_expectation(sim, bound_plan, &z0_term, 1, &bound_ev, &err) == QK_STATUS_OK);
    assert(bound_ev < -0.999999);

    // Direct Statevector from_amplitudes + apply + measure + reset
    QkComplexF64 init_amps[2] = { { 0.0, 0.0 }, { 1.0, 0.0 } };
    QkStatevector *sv_direct = NULL;
    assert(qk_statevector_from_amplitudes(init_amps, 2, NULL, &sv_direct, &err) == QK_STATUS_OK);
    bool mbit = false;
    assert(qk_statevector_measure(sv_direct, 0, 0.5, &mbit, &err) == QK_STATUS_OK);
    assert(mbit == true);
    assert(qk_statevector_reset(sv_direct, 0, 0.5, &err) == QK_STATUS_OK);
    double p0 = 0.0;
    assert(qk_statevector_probability(sv_direct, 0, &p0, &err) == QK_STATUS_OK);
    assert(p0 > 0.999999);

    qk_statevector_free(sv_direct);
    qk_execution_plan_free(bound_plan);
    qk_parameterized_plan_free(pplan);
    qk_circuit_free(pcirc);
    qk_program_free(pprog);
    qk_analysis_free(pres);
    qk_sample_result_free(sr);
    qk_circuit_free(mcirc);
    qk_program_free(mprog);
    qk_analysis_free(mres);
    qk_statevector_free(sv);
    qk_execution_plan_free(plan);
    qk_simulator_free(sim);
    qk_circuit_free(circ);
    qk_program_free(prog);
    qk_analysis_free(res);
}

int main(void) {
    test_abi_version();
    test_detect_version();
    test_options_protocol();
    test_op_view_layout();
    test_m1_frontend_and_ir_traversal();
    test_m1_builder_and_bigint();
    test_m2_simulator();
    printf("c_api_test (C11) passed.\n");
    return 0;
}
