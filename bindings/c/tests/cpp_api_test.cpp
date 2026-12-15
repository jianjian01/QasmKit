#include "qasmkit.hpp"

#include <cassert>
#include <cmath>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

static void test_abi_and_detect_version() {
    assert(qasmkit::abi_major() == QASMKIT_ABI_MAJOR);
    assert(qasmkit::abi_minor() == QASMKIT_ABI_MINOR);
    assert(!qasmkit::version_string().empty());

    auto v2 = qasmkit::detect_version("OPENQASM 2.0;\nqreg q[1];");
    assert(v2.has_value() && *v2 == qasmkit::Version::Qasm20);

    auto v3 = qasmkit::detect_version("OPENQASM 3.0;\nqubit q;");
    assert(v3.has_value() && *v3 == qasmkit::Version::Qasm30);

    auto none = qasmkit::detect_version("qreg q[1];");
    assert(!none.has_value());

    bool caught = false;
    try {
        std::string invalid_utf8("\xFF\xFE", 2);
        (void)qasmkit::detect_version(invalid_utf8);
    } catch (const qasmkit::Error &e) {
        caught = true;
        assert(e.status() == qasmkit::Status::InvalidArgument);
        assert(e.phase() == qasmkit::ErrorPhase::InvalidInput);
        assert(!e.rendered().empty());
        assert(e.diagnostics().empty());
    }
    assert(caught);
}

static void test_analyze_options() {
    qasmkit::AnalyzeOptions opts;
    opts.set_version(qasmkit::Version::Qasm30)
        .set_mode(qasmkit::AnalyzeMode::Strict)
        .set_filename("bell.qasm")
        .set_source_id("bell.qasm");
    opts.validate();
}

static void test_complex_span() {
    const QkComplexF64 buf[2] = { { 1.0, 0.0 }, { 0.0, -1.0 } };
    qasmkit::ComplexSpan<QkComplexF64> span(buf, 2);
    assert(span.size() == 2);
    assert(!span.empty());
    assert(span[0].re == 1.0 && span[0].im == 0.0);
    auto z = span.at_std(1);
    assert(z.real() == 0.0 && z.imag() == -1.0);

    bool threw_oob = false;
    try {
        (void)span.at(2);
    } catch (const std::out_of_range &) {
        threw_oob = true;
    }
    assert(threw_oob);
}

static void test_m1_frontend_callback_exception_and_ir() {
    // 1. Dynamic include callback throwing a C++ exception must be caught by trampoline
    //    and turned into a diagnostic (never unwinding across Rust!).
    {
        qasmkit::AnalyzeOptions opts;
        opts.set_include_callback([](std::string_view, std::string_view) -> qasmkit::IncludeResponse {
            throw std::runtime_error("simulated host I/O error");
        });
        auto res = qasmkit::analyze("OPENQASM 2.0;\ninclude \"boom.inc\";\nqreg q[1];\n", &opts);
        assert(!res.ok());
        assert(!res.diagnostics().empty());
        auto rendered = res.render_diagnostics(false);
        assert(rendered.find("simulated host I/O error") != std::string::npos);

        bool threw_program_err = false;
        try {
            (void)res.program();
        } catch (const qasmkit::Error &e) {
            threw_program_err = true;
            assert(!e.diagnostics().empty());
        }
        assert(threw_program_err);
    }

    // 2. Full analyze -> Program -> Circuit -> traversal + stats + to_qasm3
    {
        qasmkit::AnalyzeOptions opts;
        opts.add_include("custom.inc", "gate my_h a { h a; }\n");
        const std::string src =
            "OPENQASM 2.0;\n"
            "include \"qelib1.inc\";\n"
            "include \"custom.inc\";\n"
            "qreg q[2];\n"
            "creg c[2];\n"
            "my_h q[0];\n"
            "cx q[0], q[1];\n"
            "measure q[0] -> c[0];\n"
            "measure q[1] -> c[1];\n";
        auto res = qasmkit::analyze(src, &opts);
        assert(res.ok());
        assert(res.version() == qasmkit::Version::Qasm20);
        auto prog = res.program();
        auto circ = prog.to_ir();
        assert(circ.num_qubits() == 2);
        assert(circ.num_clbits() == 2);
        assert(circ.profile() == qasmkit::IrProfile::Static);
        assert(circ.block_op_count(circ.entry_block()) == 4);

        auto stats = circ.stats();
        auto summary = stats.summary();
        assert(summary.num_qubits == 2);
        assert(summary.measure_count == 2);
        assert(summary.has_exact_depth);

        auto q3 = qasmkit::qasm2_to_qasm3(
            "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n");
        assert(q3.find("OPENQASM 3.0;") != std::string::npos);
    }

    // 3. CircuitBuilder + physical qubit + 130-bit BigInt limbs
    {
        qasmkit::CircuitBuilder b;
        uint32_t qreg = b.add_qreg("q", 2);
        uint32_t q0 = b.qubit(qreg, 0);
        uint32_t q1 = b.qubit(qreg, 1);
        b.bind_physical_qubit(q0, 5);
        uint32_t creg = b.add_bit_reg("c", 130);

        uint32_t var_e = b.expr_var(creg);
        uint32_t big_e = b.expr_uint_decimal("340282366920938463463374607431768211498");
        uint32_t cond_e = b.expr_binary(QK_BINARY_EQ, var_e, big_e);
        uint32_t then_b = b.add_block();
        b.add_standard_gate(then_b, QK_GATE_X, {}, { q1 });
        b.add_standard_gate(b.entry_block(), QK_GATE_H, {}, { q0 });
        b.add_if_else(b.entry_block(), cond_e, then_b);

        auto c = b.build();
        assert(c.physical_qubit(0) == 5u);
        assert(!c.physical_qubit(1).has_value());
        assert(c.expr_uint_decimal(big_e) == "340282366920938463463374607431768211498");
        auto limbs = c.expr_uint_to_limbs_le(big_e);
        assert(limbs.size() == 3);
        assert(limbs[0] == 42u && limbs[1] == 0u && limbs[2] == 1u);
    }
}

static void test_m2_simulator() {
    auto bell_circ = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh q[0];\ncx q[0], q[1];\n")
        .program()
        .to_ir();

    qasmkit::Simulator sim;
    auto plan = sim.compile(bell_circ, QK_OUTPUT_STATEVECTOR);
    assert(plan.num_qubits() == 2);
    assert(plan.gate_count() == 2);

    auto est = sim.estimate_resources(plan);
    qasmkit::check_resource_estimate(est);

    // Budget exceeded throws qasmkit::Error
    {
        qasmkit::ResourceLimits tight;
        tight.raw.max_bytes = 16;
        qasmkit::Simulator tight_sim(nullptr, &tight);
        auto tight_est = tight_sim.estimate_resources(plan);
        bool caught = false;
        try {
            qasmkit::check_resource_estimate(tight_est);
        } catch (const qasmkit::Error &e) {
            caught = (e.status() == qasmkit::Status::BudgetExceeded);
        }
        assert(caught);
    }

    // Evolve f64 + zero-copy ComplexSpan + to_amplitudes
    auto sv = sim.evolve(plan);
    auto view = sv.amplitudes_view();
    assert(view.size() == 4);
    assert(std::abs(view[0].re - 0.7071067811865476) < 1e-12);
    assert(std::abs(view[3].re - 0.7071067811865476) < 1e-12);
    auto vec = sv.to_amplitudes();
    assert(vec.size() == 4);
    assert(std::abs(vec[3].real() - 0.7071067811865476) < 1e-12);

    // Evolve f32
    {
        qasmkit::CompileOptions c32;
        c32.raw.precision = QK_PRECISION_SINGLE;
        qasmkit::Simulator sim32(&c32);
        auto sv32 = sim32.statevector32(bell_circ);
        auto v32 = sv32.amplitudes_view();
        assert(v32.size() == 4);
        assert(std::abs(v32[0].re - 0.70710678f) < 1e-5f);
    }

    // Pauli expectation
    std::vector<qasmkit::PauliTerm> zz{
        qasmkit::PauliTerm{ 1.0, { { 0, QK_PAULI_Z }, { 1, QK_PAULI_Z } } },
    };
    assert(std::abs(sim.expectation(plan, zz) - 1.0) < 1e-12);

    // Sampling
    auto bell_meas = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\n"
        "h q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\nmeasure q[1] -> c[1];\n")
        .program()
        .to_ir();
    qasmkit::RunOptions ropts;
    ropts.raw.shots = 32;
    ropts.raw.seed = 99;
    ropts.raw.memory = true;
    auto sr = sim.sample(bell_meas, &ropts);
    assert(sr.total_shots() == 32);
    assert(sr.has_memory());
    assert(sr.memory_len() == 32);
    assert(sr.counts_len() == 2);

    // ParameterizedPlan + sweep_expectation + compile_bound
    auto rx_circ = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nrx(0.0) q[0];\n")
        .program()
        .to_ir();
    auto pplan = sim.compile_parameterized(rx_circ, QK_OUTPUT_STATEVECTOR);
    assert(pplan.num_parameters() == 1);
    auto slot = pplan.parameter_slot(0);
    std::vector<qasmkit::PauliTerm> z0{
        qasmkit::PauliTerm{ 1.0, { { 0, QK_PAULI_Z } } },
    };
    auto sweep = sim.sweep_expectation(pplan, { 0.0, 3.14159265358979323846 }, z0);
    assert(sweep.size() == 2);
    assert(std::abs(sweep[0] - 1.0) < 1e-12);
    assert(std::abs(sweep[1] - (-1.0)) < 1e-12);

    auto bound = sim.compile_bound(
        rx_circ, QK_OUTPUT_STATEVECTOR, { QkParameterBinding{ slot, 3.14159265358979323846 } });
    assert(std::abs(sim.expectation(bound, z0) - (-1.0)) < 1e-12);

    // Direct Statevector + copy_amplitudes
    auto sv_dir = qasmkit::Statevector::from_amplitudes({ { 0.0, 0.0 }, { 1.0, 0.0 } });
    std::vector<std::complex<double>> copied(2);
    sv_dir.copy_amplitudes(copied.data(), copied.size());
    assert(std::abs(copied[1].real() - 1.0) < 1e-12);
    assert(sv_dir.measure(0, 0.5) == true);
    sv_dir.reset(0, 0.5);
    assert(std::abs(sv_dir.probability(0) - 1.0) < 1e-12);
}

static void test_m3_ir_range_for_and_multithreaded_readonly() {
    auto res = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\ncreg c[2];\n"
        "rx(0.5) q[0];\ncx q[0], q[1];\nmeasure q[0] -> c[0];\n"
        "if (c == 1) x q[1];\n");
    assert(res.ok());
    auto prog = res.program();
    auto circ = prog.to_ir();

    size_t gate_calls = 0;
    size_t measures = 0;
    size_t ifs = 0;
    for (const auto op : circ.entry_block_view()) {
        assert(op.span().end >= op.span().start);
        if (op.is_gate_call()) {
            ++gate_calls;
            assert(!op.condition_expr_id().has_value());
            assert(!op.then_block_id().has_value());
            assert(!op.else_block_id().has_value());
            size_t tcount = 0;
            for (uint32_t q : op.targets()) {
                assert(q < 2);
                ++tcount;
            }
            assert(tcount >= 1);
            for (const auto p : op.params()) {
                assert(p.kind == QK_PARAM_FLOAT);
            }
        } else if (op.is_measure()) {
            ++measures;
        } else if (op.is_if()) {
            ++ifs;
            assert(op.condition_expr_id().has_value());
            assert(op.then_block_id().has_value());
            auto then_blk = circ.block_view(op.then_block_id().value());
            assert(then_blk.size() == 1);
            for (const auto inner : then_blk) {
                assert(inner.is_gate_call());
            }
        }
    }
    assert(gate_calls == 2);
    assert(measures == 1);
    assert(ifs == 1);

    // Concurrent read-only access across 4 threads on const AnalyzeOptions,
    // AnalysisResult, Circuit, and ExecutionPlan.
    qasmkit::AnalyzeOptions shared_opts;
    shared_opts.set_filename("bell.qasm")
        .add_include("my_h.inc", "gate my_h a { h a; }\n");
    const std::string shared_src =
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\ninclude \"my_h.inc\";\n"
        "qreg q[2];\nmy_h q[0];\ncx q[0], q[1];\n";

    auto bell = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[2];\nh q[0];\ncx q[0], q[1];\n");
    auto bell_circ = bell.program().to_ir();
    qasmkit::Simulator sim;
    auto plan = sim.compile(bell_circ, QK_OUTPUT_STATEVECTOR);
    std::vector<qasmkit::PauliTerm> zz{
        qasmkit::PauliTerm{ 1.0, { { 0, QK_PAULI_Z }, { 1, QK_PAULI_Z } } },
    };

    // Verify copy_amplitudes error status distinction (null dst vs too-small buffer).
    {
        auto sv = sim.evolve(plan);
        bool caught_null = false;
        try {
            sv.copy_amplitudes(nullptr, sv.size());
        } catch (const qasmkit::Error &e) {
            caught_null = (e.status() == qasmkit::Status::InvalidArgument);
        }
        assert(caught_null);

        std::complex<double> tiny[1];
        bool caught_small = false;
        try {
            sv.copy_amplitudes(tiny, 1);
        } catch (const qasmkit::Error &e) {
            caught_small = (e.status() == qasmkit::Status::BufferTooSmall);
        }
        assert(caught_small);
    }

    std::vector<std::thread> threads;
    for (int t = 0; t < 4; ++t) {
        threads.emplace_back([&]() {
            auto r = qasmkit::analyze(shared_src, &shared_opts);
            assert(r.ok());
            assert(bell.ok());
            assert(bell_circ.num_qubits() == 2);
            assert(bell_circ.entry_block_view().size() == 2);
            assert(plan.num_qubits() == 2);
            double ev = sim.expectation(plan, zz);
            assert(std::abs(ev - 1.0) < 1e-12);
        });
    }
    for (auto &th : threads) {
        th.join();
    }
}

int main() {
    test_abi_and_detect_version();
    test_analyze_options();
    test_complex_span();
    test_m1_frontend_callback_exception_and_ir();
    test_m2_simulator();
    test_m3_ir_range_for_and_multithreaded_readonly();
    std::cout << "cpp_api_test (C++17) passed.\n";
    return 0;
}
