#pragma once

#include "qasmkit.h"

#include <complex>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace qasmkit {

enum class Status : uint32_t {
    Ok = QK_STATUS_OK,
    InvalidArgument = QK_STATUS_INVALID_ARGUMENT,
    ParseError = QK_STATUS_PARSE_ERROR,
    SemanticError = QK_STATUS_SEMANTIC_ERROR,
    LowerError = QK_STATUS_LOWER_ERROR,
    VerifyError = QK_STATUS_VERIFY_ERROR,
    IrError = QK_STATUS_IR_ERROR,
    EmitError = QK_STATUS_EMIT_ERROR,
    SimError = QK_STATUS_SIM_ERROR,
    BudgetExceeded = QK_STATUS_BUDGET_EXCEEDED,
    BufferTooSmall = QK_STATUS_BUFFER_TOO_SMALL,
    Unsupported = QK_STATUS_UNSUPPORTED,
    InternalPanic = QK_STATUS_INTERNAL_PANIC,
};

enum class ErrorPhase : uint32_t {
    InvalidInput = QK_PHASE_INVALID_INPUT,
    Parse = QK_PHASE_PARSE,
    Semantic = QK_PHASE_SEMANTIC,
    Lower = QK_PHASE_LOWER,
    Verify = QK_PHASE_VERIFY,
    Stats = QK_PHASE_STATS,
    Inline = QK_PHASE_INLINE,
    Lift = QK_PHASE_LIFT,
    Emit = QK_PHASE_EMIT,
    Compile = QK_PHASE_COMPILE,
    Simulate = QK_PHASE_SIMULATE,
    Budget = QK_PHASE_BUDGET,
};

enum class Version : uint32_t {
    Auto = QK_VERSION_AUTO,
    Qasm20 = QK_VERSION_QASM20,
    Qasm30 = QK_VERSION_QASM30,
    Qasm31 = QK_VERSION_QASM31,
};

enum class Severity : uint32_t {
    Error = QK_SEVERITY_ERROR,
    Warning = QK_SEVERITY_WARNING,
    Note = QK_SEVERITY_NOTE,
};

enum class LabelStyle : uint32_t {
    Primary = QK_LABEL_PRIMARY,
    Secondary = QK_LABEL_SECONDARY,
};

enum class AnalyzeMode : uint32_t {
    Strict = QK_ANALYZE_STRICT,
    Relaxed = QK_ANALYZE_RELAXED,
};

enum class IrProfile : uint32_t {
    PureUnitary = QK_PROFILE_PURE_UNITARY,
    Static = QK_PROFILE_STATIC,
    DynamicFeedback = QK_PROFILE_DYNAMIC_FEEDBACK,
    FullHybrid = QK_PROFILE_FULL_HYBRID,
};

struct Utf16Pos {
    uint32_t line = 0;
    uint32_t character = 0;
};

struct DiagnosticSpan {
    std::string source_id;
    std::string filename;
    uint32_t start_byte = 0;
    uint32_t end_byte = 0;
    Utf16Pos start_utf16;
    Utf16Pos end_utf16;
};

struct DiagnosticLabel {
    LabelStyle style = LabelStyle::Primary;
    std::optional<std::string> message;
    std::optional<DiagnosticSpan> span;
};

struct Diagnostic {
    Severity severity = Severity::Error;
    std::optional<std::string> code;
    std::string message;
    std::vector<DiagnosticLabel> labels;
    std::vector<std::string> notes;
};

/// Result returned by a C++ dynamic include callback.
struct IncludeResponse {
    QkIncludeStatus status = QK_INCLUDE_NOT_FOUND;
    std::string content;
    std::string error_detail;

    static IncludeResponse found(std::string text) {
        return IncludeResponse{QK_INCLUDE_FOUND, std::move(text), {}};
    }
    static IncludeResponse not_found() {
        return IncludeResponse{QK_INCLUDE_NOT_FOUND, {}, {}};
    }
    static IncludeResponse error(QkIncludeStatus st, std::string detail) {
        return IncludeResponse{st, {}, std::move(detail)};
    }
};

using IncludeCallback =
    std::function<IncludeResponse(std::string_view path, std::string_view requester_id)>;

namespace detail {

inline QkStrView to_str_view(std::string_view s) noexcept {
    return QkStrView{s.empty() ? nullptr : s.data(), s.size()};
}

inline std::string_view from_str_view(QkStrView v) noexcept {
    if (v.ptr == nullptr || v.len == 0) {
        return {};
    }
    return std::string_view(v.ptr, v.len);
}

inline std::string take_string(QkString s) {
    struct Guard {
        QkString s;
        ~Guard() { qk_string_free(s); }
    } guard{s};
    if (s.ptr == nullptr || s.len == 0) {
        return {};
    }
    return std::string(s.ptr, s.len);
}

struct ErrorDeleter {
    void operator()(QkError *p) const noexcept { qk_error_free(p); }
};
struct AnalysisDeleter {
    void operator()(QkAnalysisResult *p) const noexcept { qk_analysis_free(p); }
};
struct ProgramDeleter {
    void operator()(QkProgram *p) const noexcept { qk_program_free(p); }
};
struct CircuitDeleter {
    void operator()(QkCircuit *p) const noexcept { qk_circuit_free(p); }
};
struct CircuitStatsDeleter {
    void operator()(QkCircuitStats *p) const noexcept { qk_circuit_stats_free(p); }
};
struct CircuitBuilderDeleter {
    void operator()(QkCircuitBuilder *p) const noexcept { qk_circuit_builder_free(p); }
};
struct SimulatorDeleter {
    void operator()(QkSimulator *p) const noexcept { qk_simulator_free(p); }
};
struct ExecutionPlanDeleter {
    void operator()(QkExecutionPlan *p) const noexcept { qk_execution_plan_free(p); }
};
struct ParameterizedPlanDeleter {
    void operator()(QkParameterizedPlan *p) const noexcept { qk_parameterized_plan_free(p); }
};
struct SampleResultDeleter {
    void operator()(QkSampleResult *p) const noexcept { qk_sample_result_free(p); }
};
struct StatevectorDeleter {
    void operator()(QkStatevector *p) const noexcept { qk_statevector_free(p); }
};
struct Statevector32Deleter {
    void operator()(QkStatevector32 *p) const noexcept { qk_statevector32_free(p); }
};

using ErrorPtr = std::unique_ptr<QkError, ErrorDeleter>;

template <typename Handle, typename CountFn, typename GetFn, typename LabelFn, typename NoteFn>
inline std::vector<Diagnostic> copy_diagnostics(
    const Handle *handle,
    CountFn count_fn,
    GetFn get_fn,
    LabelFn label_fn,
    NoteFn note_fn) {
    std::vector<Diagnostic> out;
    if (handle == nullptr) {
        return out;
    }
    const size_t count = count_fn(handle);
    out.reserve(count);
    for (size_t i = 0; i < count; ++i) {
        QkDiagnosticView dv{};
        if (get_fn(handle, i, &dv) != QK_STATUS_OK) {
            break;
        }
        Diagnostic d;
        d.severity = static_cast<Severity>(dv.severity);
        if (dv.has_code) {
            d.code = std::string(from_str_view(dv.code));
        }
        d.message = std::string(from_str_view(dv.message));
        d.labels.reserve(dv.label_count);
        for (size_t j = 0; j < dv.label_count; ++j) {
            QkDiagnosticLabelView lv{};
            if (label_fn(handle, i, j, &lv) != QK_STATUS_OK) {
                break;
            }
            DiagnosticLabel l;
            l.style = static_cast<LabelStyle>(lv.style);
            if (lv.has_message) {
                l.message = std::string(from_str_view(lv.message));
            }
            if (lv.has_span) {
                DiagnosticSpan sp;
                sp.source_id = std::string(from_str_view(lv.span.source_id));
                sp.filename = std::string(from_str_view(lv.span.filename));
                sp.start_byte = lv.span.start_byte;
                sp.end_byte = lv.span.end_byte;
                sp.start_utf16 = Utf16Pos{lv.span.start_utf16.line, lv.span.start_utf16.character};
                sp.end_utf16 = Utf16Pos{lv.span.end_utf16.line, lv.span.end_utf16.character};
                l.span = std::move(sp);
            }
            d.labels.push_back(std::move(l));
        }
        d.notes.reserve(dv.note_count);
        for (size_t j = 0; j < dv.note_count; ++j) {
            QkStrView nv{};
            if (note_fn(handle, i, j, &nv) != QK_STATUS_OK) {
                break;
            }
            d.notes.emplace_back(from_str_view(nv));
        }
        out.push_back(std::move(d));
    }
    return out;
}

inline QkIncludeStatus include_callback_trampoline(
    QkStrView path,
    QkStrView requester_id,
    void *user_data,
    QkIncludeSink *sink) noexcept {
    if (user_data == nullptr) {
        return QK_INCLUDE_NOT_FOUND;
    }
    const auto *cb = static_cast<const IncludeCallback *>(user_data);
    try {
        IncludeResponse resp = (*cb)(from_str_view(path), from_str_view(requester_id));
        if (resp.status == QK_INCLUDE_FOUND) {
            const QkStatus st = qk_include_sink_set_content(sink, to_str_view(resp.content));
            if (st != QK_STATUS_OK) {
                return QK_INCLUDE_OTHER_ERROR;
            }
            return QK_INCLUDE_FOUND;
        }
        if (!resp.error_detail.empty()) {
            qk_include_sink_set_error_detail(sink, to_str_view(resp.error_detail));
        }
        return resp.status;
    } catch (const std::exception &e) {
        const std::string_view msg = e.what() ? std::string_view(e.what()) : std::string_view("C++ exception");
        qk_include_sink_set_error_detail(sink, to_str_view(msg));
        return QK_INCLUDE_OTHER_ERROR;
    } catch (...) {
        qk_include_sink_set_error_detail(sink, to_str_view("unknown C++ exception in include callback"));
        return QK_INCLUDE_OTHER_ERROR;
    }
}

} // namespace detail

/// Structured exception thrown when a QasmKit C API call returns a non-OK status.
class Error : public std::runtime_error {
public:
    Error(Status status,
          ErrorPhase phase,
          std::string message,
          std::string rendered,
          bool diagnostics_truncated,
          std::vector<Diagnostic> diagnostics)
        : std::runtime_error(message),
          status_(status),
          phase_(phase),
          diagnostics_truncated_(diagnostics_truncated),
          rendered_(std::move(rendered)),
          diagnostics_(std::move(diagnostics)) {}

    Status status() const noexcept { return status_; }
    ErrorPhase phase() const noexcept { return phase_; }
    bool diagnostics_truncated() const noexcept { return diagnostics_truncated_; }
    const std::vector<Diagnostic> &diagnostics() const noexcept { return diagnostics_; }

    /// Returns a view into this Error's owned `rendered_` string.
    /// Remains valid until this Error instance is destroyed or moved from.
    std::string_view rendered() const noexcept { return rendered_; }

private:
    Status status_;
    ErrorPhase phase_;
    bool diagnostics_truncated_;
    std::string rendered_;
    std::vector<Diagnostic> diagnostics_;
};

namespace detail {

inline void check(QkStatus st, QkError *&raw_err) {
    // Take `raw_err` by lvalue reference so callers like
    // `detail::check(qk_foo(..., &err), err)` do not depend on unspecified
    // C++ function-argument evaluation order (GCC evaluates `err` before
    // `qk_foo` writes `&err` when passed by value).
    ErrorPtr err(raw_err);
    raw_err = nullptr;
    if (st == QK_STATUS_OK) {
        return;
    }
    if (err != nullptr) {
        const auto status = static_cast<Status>(qk_error_status(err.get()));
        const auto phase = static_cast<ErrorPhase>(qk_error_phase(err.get()));
        std::string message(from_str_view(qk_error_message(err.get())));
        std::string rendered(from_str_view(qk_error_rendered(err.get())));
        const bool truncated = qk_error_diagnostics_truncated(err.get());
        auto diags = copy_diagnostics(
            err.get(),
            qk_error_diagnostic_count,
            qk_error_diagnostic_get,
            qk_error_diagnostic_label_get,
            qk_error_diagnostic_note_get);
        throw Error(status, phase, std::move(message), std::move(rendered), truncated, std::move(diags));
    }
    throw Error(static_cast<Status>(st),
                ErrorPhase::InvalidInput,
                "QasmKit C API call failed with status " + std::to_string(st),
                "error: status " + std::to_string(st),
                false,
                {});
}

inline void check(QkStatus st, std::nullptr_t) {
    QkError *none = nullptr;
    check(st, none);
}

} // namespace detail

/// Returns the loaded library's C ABI major version.
inline uint32_t abi_major() noexcept { return qk_abi_major(); }

/// Returns the loaded library's C ABI minor version.
inline uint32_t abi_minor() noexcept { return qk_abi_minor(); }

/// Returns the QasmKit package version string.
inline std::string_view version_string() noexcept {
    return detail::from_str_view(qk_version_string());
}

/// Detects the leading `OPENQASM` version header, or returns `std::nullopt` if absent.
/// Throws `qasmkit::Error` if `source` is not valid UTF-8.
inline std::optional<Version> detect_version(std::string_view source) {
    bool found = false;
    QkVersion ver = QK_VERSION_AUTO;
    QkError *err = nullptr;
    detail::check(qk_detect_version(detail::to_str_view(source), &found, &ver, &err), err);
    if (!found) {
        return std::nullopt;
    }
    return static_cast<Version>(ver);
}

/// C++17 wrapper around forward-compatible `QkAnalyzeOptions`.
///
/// Immutable instances may be safely shared across threads without external locking.
class AnalyzeOptions {
public:
    /// Stack-owned materialized `QkAnalyzeOptions` and its backing include-entry array.
    struct Materialized {
        QkAnalyzeOptions raw{};
        std::vector<QkIncludeEntry> include_entries;

        Materialized() = default;
        Materialized(const Materialized &) = delete;
        Materialized &operator=(const Materialized &) = delete;
        Materialized(Materialized &&) noexcept = default;
        Materialized &operator=(Materialized &&) noexcept = default;

        const QkAnalyzeOptions *ptr() const noexcept { return &raw; }
    };

    AnalyzeOptions() {
        limits_.struct_size = sizeof(limits_);
        detail::check(qk_input_limits_init(&limits_), nullptr);
    }

    AnalyzeOptions &set_version(Version v) noexcept {
        version_ = v;
        return *this;
    }

    AnalyzeOptions &set_mode(AnalyzeMode m) noexcept {
        mode_ = m;
        return *this;
    }

    AnalyzeOptions &set_filename(std::string name) {
        filename_ = std::move(name);
        return *this;
    }

    AnalyzeOptions &set_source_id(std::string id) {
        source_id_ = std::move(id);
        return *this;
    }

    AnalyzeOptions &add_include(std::string path, std::string content) {
        includes_.emplace_back(std::move(path), std::move(content));
        return *this;
    }

    AnalyzeOptions &set_include_callback(IncludeCallback cb) {
        callback_ = std::move(cb);
        return *this;
    }

    QkInputLimits &limits() noexcept { return limits_; }
    const QkInputLimits &limits() const noexcept { return limits_; }

    /// Materializes a thread-safe, stack-owned `QkAnalyzeOptions` view borrowing
    /// from this object's immutable storage.
    Materialized materialize() const {
        Materialized out;
        out.raw.struct_size = sizeof(out.raw);
        detail::check(qk_analyze_options_init(&out.raw), nullptr);
        out.raw.version = static_cast<QkVersion>(version_);
        out.raw.mode = static_cast<QkAnalyzeMode>(mode_);
        out.raw.filename = detail::to_str_view(filename_);
        out.raw.source_id = detail::to_str_view(source_id_);
        out.include_entries.reserve(includes_.size());
        for (const auto &kv : includes_) {
            out.include_entries.push_back(
                QkIncludeEntry{detail::to_str_view(kv.first), detail::to_str_view(kv.second)});
        }
        out.raw.static_includes =
            out.include_entries.empty() ? nullptr : out.include_entries.data();
        out.raw.static_include_count = out.include_entries.size();
        if (callback_) {
            out.raw.include_callback = &detail::include_callback_trampoline;
            out.raw.include_user_data = const_cast<IncludeCallback *>(&callback_);
        } else {
            out.raw.include_callback = nullptr;
            out.raw.include_user_data = nullptr;
        }
        out.raw.limits = &limits_;
        return out;
    }

    void validate() const {
        auto materialized = materialize();
        QkError *err = nullptr;
        detail::check(qk_analyze_options_validate(materialized.ptr(), &err), err);
    }

private:
    Version version_ = Version::Auto;
    AnalyzeMode mode_ = AnalyzeMode::Strict;
    std::string filename_;
    std::string source_id_;
    std::vector<std::pair<std::string, std::string>> includes_;
    IncludeCallback callback_;
    QkInputLimits limits_{};
};

/// Lightweight non-owning view over `QkComplexF64` or `QkComplexF32` amplitudes.
///
/// Does NOT `reinterpret_cast` to `std::complex<T>*` (avoiding C++ strict aliasing
/// and object lifetime UB); provides direct `.re` / `.im` access and explicit
/// conversion to `std::complex`.
template <typename QkComplexT>
class ComplexSpan {
public:
    using scalar_type = decltype(QkComplexT::re);

    constexpr ComplexSpan() noexcept = default;
    constexpr ComplexSpan(const QkComplexT *data, size_t size) noexcept
        : data_(data), size_(size) {}

    constexpr const QkComplexT *data() const noexcept { return data_; }
    constexpr size_t size() const noexcept { return size_; }
    constexpr bool empty() const noexcept { return size_ == 0; }

    constexpr const QkComplexT &operator[](size_t i) const noexcept { return data_[i]; }

    const QkComplexT &at(size_t i) const {
        if (i >= size_) {
            throw std::out_of_range("ComplexSpan index out of range");
        }
        return data_[i];
    }

    std::complex<scalar_type> at_std(size_t i) const {
        const auto &c = at(i);
        return std::complex<scalar_type>(c.re, c.im);
    }

    constexpr const QkComplexT *begin() const noexcept { return data_; }
    constexpr const QkComplexT *end() const noexcept { return data_ + size_; }

private:
    const QkComplexT *data_ = nullptr;
    size_t size_ = 0;
};

/// RAII wrapper around `QkCircuitStats`.
class CircuitStats {
public:
    explicit CircuitStats(QkCircuitStats *raw) noexcept : ptr_(raw) {}

    const QkCircuitStats *raw() const noexcept { return ptr_.get(); }

    QkCircuitStatsSummary summary() const {
        QkCircuitStatsSummary out{};
        detail::check(qk_circuit_stats_summary(ptr_.get(), &out), nullptr);
        return out;
    }

    std::vector<std::pair<QkStandardGate, size_t>> standard_gate_counts() const {
        const size_t n = qk_circuit_stats_standard_gate_count_len(ptr_.get());
        std::vector<std::pair<QkStandardGate, size_t>> out;
        out.reserve(n);
        for (size_t i = 0; i < n; ++i) {
            QkStandardGate gate = 0;
            size_t count = 0;
            detail::check(qk_circuit_stats_standard_gate_count_get(ptr_.get(), i, &gate, &count), nullptr);
            out.emplace_back(gate, count);
        }
        return out;
    }

    std::vector<std::pair<uint32_t, size_t>> user_gate_counts() const {
        const size_t n = qk_circuit_stats_user_gate_count_len(ptr_.get());
        std::vector<std::pair<uint32_t, size_t>> out;
        out.reserve(n);
        for (size_t i = 0; i < n; ++i) {
            uint32_t gate_id = 0;
            size_t count = 0;
            detail::check(qk_circuit_stats_user_gate_count_get(ptr_.get(), i, &gate_id, &count), nullptr);
            out.emplace_back(gate_id, count);
        }
        return out;
    }

private:
    std::unique_ptr<QkCircuitStats, detail::CircuitStatsDeleter> ptr_;
};

/// RAII wrapper around immutable verified `QkCircuit`.
class Circuit {
public:
    explicit Circuit(QkCircuit *raw) noexcept : ptr_(raw) {}

    const QkCircuit *raw() const noexcept { return ptr_.get(); }

    uint32_t num_qubits() const noexcept { return qk_circuit_num_qubits(ptr_.get()); }
    uint64_t num_clbits() const noexcept { return qk_circuit_num_clbits(ptr_.get()); }
    IrProfile profile() const noexcept { return static_cast<IrProfile>(qk_circuit_profile(ptr_.get())); }
    QkIrCapabilities capabilities() const noexcept { return qk_circuit_capabilities(ptr_.get()); }

    std::optional<uint32_t> physical_qubit(uint32_t logical_qubit) const {
        bool has_phys = false;
        uint32_t phys = 0;
        detail::check(qk_circuit_physical_qubit(ptr_.get(), logical_qubit, &has_phys, &phys), nullptr);
        if (!has_phys) {
            return std::nullopt;
        }
        return phys;
    }

    CircuitStats stats(const QkStatsOptions *opts = nullptr) const {
        QkCircuitStats *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_circuit_stats(ptr_.get(), opts, &out, &err), err);
        return CircuitStats(out);
    }

    Circuit inline_gates(const QkInlineOptions *opts = nullptr) const {
        QkCircuit *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_circuit_inline_gates(ptr_.get(), opts, &out, &err), err);
        return Circuit(out);
    }

    std::string to_qasm2(const QkToQasm2Options *opts = nullptr) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_circuit_to_qasm2(ptr_.get(), opts, &out, &err), err);
        return detail::take_string(out);
    }

    std::string to_qasm3(const QkToQasm3Options *opts = nullptr) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_circuit_to_qasm3(ptr_.get(), opts, &out, &err), err);
        return detail::take_string(out);
    }

    // Zero-allocation flat-table traversal helpers
    uint32_t entry_block() const noexcept { return qk_circuit_entry_block(ptr_.get()); }
    size_t qreg_count() const noexcept { return qk_circuit_qreg_count(ptr_.get()); }
    QkQregView qreg(uint32_t qreg_id) const {
        QkQregView out{};
        detail::check(qk_circuit_qreg_get(ptr_.get(), qreg_id, &out), nullptr);
        return out;
    }

    size_t var_count() const noexcept { return qk_circuit_var_count(ptr_.get()); }
    QkClassicalVarView var(uint32_t var_id) const {
        QkClassicalVarView out{};
        detail::check(qk_circuit_var_get(ptr_.get(), var_id, &out), nullptr);
        return out;
    }

    size_t block_count() const noexcept { return qk_circuit_block_count(ptr_.get()); }
    size_t block_op_count(uint32_t block_id) const {
        size_t count = 0;
        detail::check(qk_circuit_block_op_count(ptr_.get(), block_id, &count), nullptr);
        return count;
    }
    QkOpView block_op(uint32_t block_id, size_t op_idx) const {
        QkOpView out{};
        detail::check(qk_circuit_block_op_get(ptr_.get(), block_id, op_idx, &out), nullptr);
        return out;
    }
    QkParam op_param(uint32_t block_id, size_t op_idx, size_t param_idx) const {
        QkParam out{};
        detail::check(qk_circuit_op_param_get(ptr_.get(), block_id, op_idx, param_idx, &out), nullptr);
        return out;
    }
    uint32_t op_target(uint32_t block_id, size_t op_idx, size_t target_idx) const {
        uint32_t q = 0;
        detail::check(qk_circuit_op_target_get(ptr_.get(), block_id, op_idx, target_idx, &q), nullptr);
        return q;
    }
    QkModifierView op_modifier(uint32_t block_id, size_t op_idx, size_t mod_idx) const {
        QkModifierView out{};
        detail::check(qk_circuit_op_modifier_get(ptr_.get(), block_id, op_idx, mod_idx, &out), nullptr);
        return out;
    }
    QkControl op_modifier_control(uint32_t block_id, size_t op_idx, size_t mod_idx, size_t ctrl_idx) const {
        QkControl out{};
        detail::check(
            qk_circuit_op_modifier_control_get(ptr_.get(), block_id, op_idx, mod_idx, ctrl_idx, &out),
            nullptr);
        return out;
    }

    size_t gate_def_count() const noexcept { return qk_circuit_gate_def_count(ptr_.get()); }
    QkGateDefView gate_def(uint32_t gate_id) const {
        QkGateDefView out{};
        detail::check(qk_circuit_gate_def_get(ptr_.get(), gate_id, &out), nullptr);
        return out;
    }
    QkGateBodyOpView gate_body_op(uint32_t gate_id, size_t body_op_idx) const {
        QkGateBodyOpView out{};
        detail::check(qk_circuit_gate_body_op_get(ptr_.get(), gate_id, body_op_idx, &out), nullptr);
        return out;
    }

    size_t expr_count() const noexcept { return qk_circuit_expr_count(ptr_.get()); }
    QkExprView expr(uint32_t expr_id) const {
        QkExprView out{};
        detail::check(qk_circuit_expr_get(ptr_.get(), expr_id, &out), nullptr);
        return out;
    }
    std::string_view expr_uint_decimal(uint32_t expr_id) const {
        QkStrView out{};
        detail::check(qk_circuit_expr_uint_decimal_view(ptr_.get(), expr_id, &out), nullptr);
        return detail::from_str_view(out);
    }

    // Lightweight zero-copy range-for IR views (borrowed from this Circuit)
    class ModifierView;
    class OpView;
    class BlockView;

    BlockView block_view(uint32_t block_id) const;
    BlockView entry_block_view() const;
    std::vector<uint64_t> expr_uint_to_limbs_le(uint32_t expr_id) const {
        size_t total = 0;
        QkError *err = nullptr;
        QkStatus st = qk_circuit_expr_uint_to_limbs_le(ptr_.get(), expr_id, nullptr, 0, &total, &err);
        if (st == QK_STATUS_BUFFER_TOO_SMALL) {
            std::vector<uint64_t> limbs(total);
            detail::check(
                qk_circuit_expr_uint_to_limbs_le(ptr_.get(), expr_id, limbs.data(), limbs.size(), &total, &err),
                err);
            return limbs;
        }
        detail::check(st, err);
        return {};
    }

private:
    std::unique_ptr<QkCircuit, detail::CircuitDeleter> ptr_;
};

/// Lightweight indexed range adapter for zero-allocation range-for iteration over C API tables.
namespace detail {

template <typename Elem, typename FetchFn>
class IndexedRange {
public:
    class Iterator {
    public:
        using value_type = Elem;
        using difference_type = std::ptrdiff_t;
        using iterator_category = std::input_iterator_tag;

        Iterator(const IndexedRange *range, size_t index) noexcept : range_(range), index_(index) {}

        Elem operator*() const { return range_->at(index_); }
        Iterator &operator++() noexcept {
            ++index_;
            return *this;
        }
        bool operator==(const Iterator &other) const noexcept { return index_ == other.index_; }
        bool operator!=(const Iterator &other) const noexcept { return index_ != other.index_; }

    private:
        const IndexedRange *range_;
        size_t index_;
    };

    IndexedRange(size_t count, FetchFn fetch) noexcept : count_(count), fetch_(std::move(fetch)) {}

    size_t size() const noexcept { return count_; }
    bool empty() const noexcept { return count_ == 0; }
    Elem at(size_t idx) const { return fetch_(idx); }
    Elem operator[](size_t idx) const { return fetch_(idx); }

    Iterator begin() const noexcept { return Iterator(this, 0); }
    Iterator end() const noexcept { return Iterator(this, count_); }

private:
    size_t count_;
    FetchFn fetch_;
};

} // namespace detail

/// Non-owning view of one gate modifier attached to an IR operation.
class Circuit::ModifierView {
public:
    ModifierView(const QkCircuit *circuit, uint32_t block_id, size_t op_idx, size_t mod_idx)
        : circuit_(circuit), block_id_(block_id), op_idx_(op_idx), mod_idx_(mod_idx) {
        detail::check(
            qk_circuit_op_modifier_get(circuit_, block_id_, op_idx_, mod_idx_, &raw_), nullptr);
    }

    QkModifierKind kind() const noexcept { return raw_.kind; }
    QkParam pow_exponent() const noexcept { return raw_.pow_exponent; }
    size_t control_count() const noexcept { return raw_.control_count; }
    const QkModifierView &raw() const noexcept { return raw_; }

    auto controls() const {
        const QkCircuit *c = circuit_;
        const uint32_t bid = block_id_;
        const size_t oi = op_idx_;
        const size_t mi = mod_idx_;
        return detail::IndexedRange<QkControl, std::function<QkControl(size_t)>>(
            raw_.control_count, [c, bid, oi, mi](size_t ci) {
                QkControl out{};
                detail::check(qk_circuit_op_modifier_control_get(c, bid, oi, mi, ci, &out), nullptr);
                return out;
            });
    }

private:
    const QkCircuit *circuit_;
    uint32_t block_id_;
    size_t op_idx_;
    size_t mod_idx_;
    QkModifierView raw_{};
};

/// Non-owning view of one operation inside a `Circuit::BlockView`.
class Circuit::OpView {
public:
    OpView(const QkCircuit *circuit, uint32_t block_id, size_t op_idx)
        : circuit_(circuit), block_id_(block_id), op_idx_(op_idx) {
        detail::check(qk_circuit_block_op_get(circuit_, block_id_, op_idx_, &raw_), nullptr);
    }

    QkOpKind kind() const noexcept { return raw_.kind; }
    QkSpan span() const noexcept { return raw_.span; }
    const QkOpView &raw() const noexcept { return raw_; }

    bool is_gate_call() const noexcept { return raw_.kind == QK_OP_GATE_CALL; }
    bool is_measure() const noexcept { return raw_.kind == QK_OP_MEASURE; }
    bool is_reset() const noexcept { return raw_.kind == QK_OP_RESET; }
    bool is_barrier() const noexcept { return raw_.kind == QK_OP_BARRIER; }
    bool is_if() const noexcept { return raw_.kind == QK_OP_IF; }

    auto params() const {
        const QkCircuit *c = circuit_;
        const uint32_t bid = block_id_;
        const size_t oi = op_idx_;
        const size_t count = (raw_.kind == QK_OP_GATE_CALL) ? raw_.payload.gate_call.param_count : 0;
        return detail::IndexedRange<QkParam, std::function<QkParam(size_t)>>(
            count, [c, bid, oi](size_t pi) {
                QkParam out{};
                detail::check(qk_circuit_op_param_get(c, bid, oi, pi, &out), nullptr);
                return out;
            });
    }

    auto targets() const {
        const QkCircuit *c = circuit_;
        const uint32_t bid = block_id_;
        const size_t oi = op_idx_;
        const size_t count = (raw_.kind == QK_OP_GATE_CALL) ? raw_.payload.gate_call.target_qubit_count : 0;
        return detail::IndexedRange<uint32_t, std::function<uint32_t(size_t)>>(
            count, [c, bid, oi](size_t ti) {
                uint32_t q = 0;
                detail::check(qk_circuit_op_target_get(c, bid, oi, ti, &q), nullptr);
                return q;
            });
    }

    auto modifiers() const {
        const QkCircuit *c = circuit_;
        const uint32_t bid = block_id_;
        const size_t oi = op_idx_;
        const size_t count = (raw_.kind == QK_OP_GATE_CALL) ? raw_.payload.gate_call.modifier_count : 0;
        return detail::IndexedRange<ModifierView, std::function<ModifierView(size_t)>>(
            count,
            [c, bid, oi](size_t mi) { return ModifierView(c, bid, oi, mi); });
    }

    auto barrier_qubits() const {
        const QkCircuit *c = circuit_;
        const uint32_t bid = block_id_;
        const size_t oi = op_idx_;
        const size_t count = (raw_.kind == QK_OP_BARRIER) ? raw_.payload.barrier.qubit_count : 0;
        return detail::IndexedRange<uint32_t, std::function<uint32_t(size_t)>>(
            count, [c, bid, oi](size_t bi) {
                uint32_t q = 0;
                detail::check(qk_circuit_op_barrier_qubit_get(c, bid, oi, bi, &q), nullptr);
                return q;
            });
    }

    std::optional<uint32_t> condition_expr_id() const noexcept {
        if (raw_.kind != QK_OP_IF) {
            return std::nullopt;
        }
        return raw_.payload.if_op.condition_expr_id;
    }
    std::optional<uint32_t> then_block_id() const noexcept {
        if (raw_.kind != QK_OP_IF) {
            return std::nullopt;
        }
        return raw_.payload.if_op.then_block_id;
    }
    std::optional<uint32_t> else_block_id() const noexcept {
        if (raw_.kind != QK_OP_IF || !raw_.payload.if_op.has_else_block) {
            return std::nullopt;
        }
        return raw_.payload.if_op.else_block_id;
    }

private:
    const QkCircuit *circuit_;
    uint32_t block_id_;
    size_t op_idx_;
    QkOpView raw_{};
};

/// Non-owning range-for view of operations in one IR block.
class Circuit::BlockView {
public:
    class Iterator {
    public:
        using value_type = OpView;
        using difference_type = std::ptrdiff_t;
        using iterator_category = std::input_iterator_tag;

        Iterator(const QkCircuit *circuit, uint32_t block_id, size_t idx) noexcept
            : circuit_(circuit), block_id_(block_id), idx_(idx) {}

        OpView operator*() const { return OpView(circuit_, block_id_, idx_); }
        Iterator &operator++() noexcept {
            ++idx_;
            return *this;
        }
        bool operator==(const Iterator &other) const noexcept { return idx_ == other.idx_; }
        bool operator!=(const Iterator &other) const noexcept { return idx_ != other.idx_; }

    private:
        const QkCircuit *circuit_;
        uint32_t block_id_;
        size_t idx_;
    };

    BlockView(const QkCircuit *circuit, uint32_t block_id)
        : circuit_(circuit), block_id_(block_id) {
        detail::check(qk_circuit_block_op_count(circuit_, block_id_, &count_), nullptr);
    }

    uint32_t id() const noexcept { return block_id_; }
    size_t size() const noexcept { return count_; }
    bool empty() const noexcept { return count_ == 0; }
    OpView operator[](size_t idx) const { return OpView(circuit_, block_id_, idx); }

    Iterator begin() const noexcept { return Iterator(circuit_, block_id_, 0); }
    Iterator end() const noexcept { return Iterator(circuit_, block_id_, count_); }

private:
    const QkCircuit *circuit_;
    uint32_t block_id_;
    size_t count_ = 0;
};

inline Circuit::BlockView Circuit::block_view(uint32_t block_id) const {
    return BlockView(ptr_.get(), block_id);
}

inline Circuit::BlockView Circuit::entry_block_view() const {
    return BlockView(ptr_.get(), entry_block());
}

/// RAII wrapper around `QkCircuitBuilder`.
class CircuitBuilder {
public:
    CircuitBuilder() {
        QkCircuitBuilder *raw = nullptr;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_new(&raw, &err), err);
        ptr_.reset(raw);
    }

    QkCircuitBuilder *raw() noexcept { return ptr_.get(); }
    const QkCircuitBuilder *raw() const noexcept { return ptr_.get(); }

    uint32_t add_qreg(std::string_view name, uint32_t len) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_add_qreg(ptr_.get(), detail::to_str_view(name), len, &id, &err), err);
        return id;
    }

    uint32_t qubit(uint32_t qreg_id, uint32_t index) const {
        uint32_t q = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_qubit(ptr_.get(), qreg_id, index, &q, &err), err);
        return q;
    }

    void bind_physical_qubit(uint32_t logical_qubit, uint32_t physical_qubit) {
        QkError *err = nullptr;
        detail::check(
            qk_circuit_builder_bind_physical_qubit(ptr_.get(), logical_qubit, physical_qubit, &err),
            err);
    }

    uint32_t add_bit(std::string_view name) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_add_bit(ptr_.get(), detail::to_str_view(name), &id, &err), err);
        return id;
    }

    uint32_t add_bit_reg(std::string_view name, uint32_t len) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_add_bit_reg(ptr_.get(), detail::to_str_view(name), len, &id, &err), err);
        return id;
    }

    uint32_t entry_block() const noexcept { return qk_circuit_builder_entry_block(ptr_.get()); }

    uint32_t add_block() {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_add_block(ptr_.get(), &id, &err), err);
        return id;
    }

    uint32_t expr_uint_decimal(std::string_view decimal) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(
            qk_circuit_builder_expr_uint_decimal(ptr_.get(), detail::to_str_view(decimal), &id, &err),
            err);
        return id;
    }

    uint32_t expr_var(uint32_t var_id) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_expr_var(ptr_.get(), var_id, &id, &err), err);
        return id;
    }

    uint32_t expr_binary(QkBinaryOp op, uint32_t lhs, uint32_t rhs) {
        uint32_t id = 0;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_expr_binary(ptr_.get(), op, lhs, rhs, &id, &err), err);
        return id;
    }

    void add_standard_gate(
        uint32_t block_id,
        QkStandardGate gate,
        const std::vector<QkParam> &params,
        const std::vector<uint32_t> &targets,
        const std::vector<QkModifierInput> &modifiers = {}) {
        QkError *err = nullptr;
        detail::check(
            qk_circuit_builder_block_add_gate(
                ptr_.get(),
                block_id,
                QK_GATE_TARGET_STANDARD,
                gate,
                0,
                modifiers.empty() ? nullptr : modifiers.data(),
                modifiers.size(),
                params.empty() ? nullptr : params.data(),
                params.size(),
                targets.empty() ? nullptr : targets.data(),
                targets.size(),
                &err),
            err);
    }

    void add_measure(uint32_t block_id, uint32_t qubit, std::optional<QkAssignTarget> target = std::nullopt) {
        QkError *err = nullptr;
        QkAssignTarget raw_target{QK_ASSIGN_VAR, 0, 0};
        if (target.has_value()) {
            raw_target = *target;
        }
        detail::check(
            qk_circuit_builder_block_add_measure(ptr_.get(), block_id, qubit, target.has_value(), raw_target, &err),
            err);
    }

    void add_reset(uint32_t block_id, uint32_t qubit) {
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_block_add_reset(ptr_.get(), block_id, qubit, &err), err);
    }

    void add_if_else(
        uint32_t block_id,
        uint32_t condition_expr_id,
        uint32_t then_block_id,
        std::optional<uint32_t> else_block_id = std::nullopt) {
        QkError *err = nullptr;
        detail::check(
            qk_circuit_builder_block_add_if_else(
                ptr_.get(),
                block_id,
                condition_expr_id,
                then_block_id,
                else_block_id.has_value(),
                else_block_id.value_or(0),
                &err),
            err);
    }

    Circuit build(const QkVerifyOptions *opts = nullptr) const {
        QkCircuit *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_circuit_builder_build(ptr_.get(), opts, &out, &err), err);
        return Circuit(out);
    }

private:
    std::unique_ptr<QkCircuitBuilder, detail::CircuitBuilderDeleter> ptr_;
};

/// RAII wrapper around verified `QkProgram`.
class Program {
public:
    explicit Program(QkProgram *raw) noexcept : ptr_(raw) {}

    const QkProgram *raw() const noexcept { return ptr_.get(); }

    Version version() const noexcept { return static_cast<Version>(qk_program_version(ptr_.get())); }

    Circuit to_ir(const QkLowerOptions *opts = nullptr) const {
        QkCircuit *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_program_to_ir(ptr_.get(), opts, &out, &err), err);
        return Circuit(out);
    }

    std::string emit(const QkEmitOptions *opts = nullptr) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_program_emit(ptr_.get(), opts, &out, &err), err);
        return detail::take_string(out);
    }

private:
    std::unique_ptr<QkProgram, detail::ProgramDeleter> ptr_;
};

/// RAII wrapper around immutable `QkAnalysisResult`.
class AnalysisResult {
public:
    explicit AnalysisResult(QkAnalysisResult *raw) noexcept : ptr_(raw) {}

    const QkAnalysisResult *raw() const noexcept { return ptr_.get(); }

    bool ok() const noexcept { return qk_analysis_ok(ptr_.get()); }

    std::optional<Version> version() const {
        bool has_ver = false;
        QkVersion ver = QK_VERSION_AUTO;
        detail::check(qk_analysis_version(ptr_.get(), &has_ver, &ver), nullptr);
        if (!has_ver) {
            return std::nullopt;
        }
        return static_cast<Version>(ver);
    }

    bool diagnostics_truncated() const noexcept {
        return qk_analysis_diagnostics_truncated(ptr_.get());
    }

    std::vector<Diagnostic> diagnostics() const {
        return detail::copy_diagnostics(
            ptr_.get(),
            qk_analysis_diagnostic_count,
            qk_analysis_diagnostic_get,
            qk_analysis_diagnostic_label_get,
            qk_analysis_diagnostic_note_get);
    }

    std::string render_diagnostics(bool rich = false) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_analysis_render_diagnostics(ptr_.get(), rich, &out, &err), err);
        return detail::take_string(out);
    }

    Program program() const {
        QkProgram *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_analysis_program(ptr_.get(), &out, &err), err);
        return Program(out);
    }

private:
    std::unique_ptr<QkAnalysisResult, detail::AnalysisDeleter> ptr_;
};

/// Analyzes OpenQASM 2.0 / 3.0 / 3.1 source text.
inline AnalysisResult analyze(std::string_view source, const AnalyzeOptions *opts = nullptr) {
    QkAnalysisResult *out = nullptr;
    QkError *err = nullptr;
    if (opts) {
        auto materialized = opts->materialize();
        detail::check(qk_analyze(detail::to_str_view(source), materialized.ptr(), &out, &err), err);
    } else {
        detail::check(qk_analyze(detail::to_str_view(source), nullptr, &out, &err), err);
    }
    return AnalysisResult(out);
}

/// Syntax-checks and canonically formats OpenQASM source text.
inline std::string normalize(
    std::string_view source,
    const AnalyzeOptions *analyze_opts = nullptr,
    const QkEmitOptions *emit_opts = nullptr) {
    QkString out{};
    QkError *err = nullptr;
    if (analyze_opts) {
        auto materialized = analyze_opts->materialize();
        detail::check(
            qk_normalize(detail::to_str_view(source), materialized.ptr(), emit_opts, &out, &err),
            err);
    } else {
        detail::check(
            qk_normalize(detail::to_str_view(source), nullptr, emit_opts, &out, &err), err);
    }
    return detail::take_string(out);
}

/// Converts OpenQASM 2.0 source text to OpenQASM 3.0 / 3.1.
inline std::string qasm2_to_qasm3(std::string_view source, const QkConvertOptions *opts = nullptr) {
    QkString out{};
    QkError *err = nullptr;
    detail::check(qk_qasm2_to_qasm3(detail::to_str_view(source), opts, &out, &err), err);
    return detail::take_string(out);
}

/// Converts OpenQASM 3.0 / 3.1 source text to OpenQASM 2.0.
inline std::string qasm3_to_qasm2(std::string_view source, const QkConvertOptions *opts = nullptr) {
    QkString out{};
    QkError *err = nullptr;
    detail::check(qk_qasm3_to_qasm2(detail::to_str_view(source), opts, &out, &err), err);
    return detail::take_string(out);
}

// ============================================================================
// Simulator C++17 RAII wrappers
// ============================================================================

/// Owned Pauli observable term for `Simulator::expectation*` and `Statevector::expectation`.
struct PauliTerm {
    double coeff = 1.0;
    std::vector<QkPauliOp> ops;
};

namespace detail {

inline std::vector<QkPauliTerm> to_raw_pauli_terms(const std::vector<PauliTerm> &terms) {
    std::vector<QkPauliTerm> raw;
    raw.reserve(terms.size());
    for (const auto &t : terms) {
        raw.push_back(QkPauliTerm{
            t.coeff,
            t.ops.empty() ? nullptr : t.ops.data(),
            t.ops.size(),
        });
    }
    return raw;
}

} // namespace detail

/// Forward-compatible `QkCompileOptions` wrapper initialized via `qk_compile_options_init`.
struct CompileOptions {
    QkCompileOptions raw{};

    CompileOptions() {
        raw.struct_size = sizeof(raw);
        detail::check(qk_compile_options_init(&raw), nullptr);
    }
};

/// Forward-compatible `QkResourceLimits` wrapper initialized via `qk_resource_limits_init`.
struct ResourceLimits {
    QkResourceLimits raw{};

    ResourceLimits() {
        raw.struct_size = sizeof(raw);
        detail::check(qk_resource_limits_init(&raw), nullptr);
    }
};

/// Forward-compatible `QkRunOptions` wrapper initialized via `qk_run_options_init`.
struct RunOptions {
    QkRunOptions raw{};

    RunOptions() {
        raw.struct_size = sizeof(raw);
        detail::check(qk_run_options_init(&raw), nullptr);
    }
};

/// Validates an unchecked `QkResourceEstimate` against its embedded effective limits.
inline void check_resource_estimate(const QkResourceEstimate &est) {
    QkError *err = nullptr;
    detail::check(qk_resource_estimate_check(&est, &err), err);
}

/// RAII wrapper around immutable `QkSampleResult`.
class SampleResult {
public:
    explicit SampleResult(QkSampleResult *raw) noexcept : ptr_(raw) {}

    const QkSampleResult *raw() const noexcept { return ptr_.get(); }

    QkSampleMetadata metadata() const {
        QkSampleMetadata out{};
        detail::check(qk_sample_result_metadata(ptr_.get(), &out), nullptr);
        return out;
    }

    uint64_t total_shots() const noexcept { return qk_sample_result_total_shots(ptr_.get()); }

    size_t layout_count() const noexcept { return qk_sample_result_layout_count(ptr_.get()); }

    QkClassicalRegisterView layout(size_t idx) const {
        QkClassicalRegisterView out{};
        detail::check(qk_sample_result_layout_get(ptr_.get(), idx, &out), nullptr);
        return out;
    }

    size_t counts_len() const noexcept { return qk_sample_result_counts_len(ptr_.get()); }

    struct BitStringWords {
        const uint64_t *words = nullptr;
        size_t word_len = 0;
        size_t bit_width = 0;
        uint64_t count = 0;
    };

    BitStringWords counts_get(size_t idx) const {
        BitStringWords out{};
        detail::check(
            qk_sample_result_counts_get(
                ptr_.get(), idx, &out.words, &out.word_len, &out.bit_width, &out.count),
            nullptr);
        return out;
    }

    std::string counts_format_bitstring(size_t idx) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_sample_result_counts_format_bitstring(ptr_.get(), idx, &out, &err), err);
        return detail::take_string(out);
    }

    bool has_memory() const noexcept { return qk_sample_result_has_memory(ptr_.get()); }

    size_t memory_len() const noexcept { return qk_sample_result_memory_len(ptr_.get()); }

    BitStringWords memory_get(size_t shot_idx) const {
        BitStringWords out{};
        detail::check(
            qk_sample_result_memory_get(
                ptr_.get(), shot_idx, &out.words, &out.word_len, &out.bit_width),
            nullptr);
        return out;
    }

    std::string memory_format_bitstring(size_t shot_idx) const {
        QkString out{};
        QkError *err = nullptr;
        detail::check(qk_sample_result_memory_format_bitstring(ptr_.get(), shot_idx, &out, &err), err);
        return detail::take_string(out);
    }

private:
    std::unique_ptr<QkSampleResult, detail::SampleResultDeleter> ptr_;
};

/// RAII wrapper around double-precision (`f64`) `QkStatevector`.
class Statevector {
public:
    explicit Statevector(QkStatevector *raw) noexcept : ptr_(raw) {}

    static Statevector zero(uint32_t num_qubits, const ResourceLimits *limits = nullptr) {
        QkStatevector *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector_zero(num_qubits, limits ? &limits->raw : nullptr, &out, &err), err);
        return Statevector(out);
    }

    static Statevector from_amplitudes(
        const std::vector<QkComplexF64> &amplitudes,
        const ResourceLimits *limits = nullptr) {
        QkStatevector *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector_from_amplitudes(
                amplitudes.empty() ? nullptr : amplitudes.data(),
                amplitudes.size(),
                limits ? &limits->raw : nullptr,
                &out,
                &err),
            err);
        return Statevector(out);
    }

    QkStatevector *raw() noexcept { return ptr_.get(); }
    const QkStatevector *raw() const noexcept { return ptr_.get(); }

    uint32_t num_qubits() const noexcept { return qk_statevector_num_qubits(ptr_.get()); }
    size_t size() const noexcept { return qk_statevector_len(ptr_.get()); }

    void apply(
        QkStandardGate gate,
        const std::vector<double> &params,
        const std::vector<uint32_t> &qubits) {
        QkError *err = nullptr;
        detail::check(
            qk_statevector_apply(
                ptr_.get(),
                gate,
                params.empty() ? nullptr : params.data(),
                params.size(),
                qubits.empty() ? nullptr : qubits.data(),
                qubits.size(),
                &err),
            err);
    }

    bool measure(uint32_t qubit, double threshold) {
        bool bit = false;
        QkError *err = nullptr;
        detail::check(qk_statevector_measure(ptr_.get(), qubit, threshold, &bit, &err), err);
        return bit;
    }

    void reset(uint32_t qubit, double threshold) {
        QkError *err = nullptr;
        detail::check(qk_statevector_reset(ptr_.get(), qubit, threshold, &err), err);
    }

    SampleResult sample(
        const std::vector<uint32_t> &qubits,
        const RunOptions *run_opts = nullptr) const {
        QkSampleResult *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector_sample(
                ptr_.get(),
                qubits.empty() ? nullptr : qubits.data(),
                qubits.size(),
                run_opts ? &run_opts->raw : nullptr,
                &out,
                &err),
            err);
        return SampleResult(out);
    }

    double probability(uint64_t basis_index) const {
        double p = 0.0;
        QkError *err = nullptr;
        detail::check(qk_statevector_probability(ptr_.get(), basis_index, &p, &err), err);
        return p;
    }

    std::vector<double> probabilities() const {
        std::vector<double> out(size());
        QkError *err = nullptr;
        detail::check(
            qk_statevector_copy_probabilities(ptr_.get(), out.data(), out.size(), &err), err);
        return out;
    }

    /// Zero-copy borrowed view of the underlying `QkComplexF64` amplitudes.
    /// Does not `reinterpret_cast` to `std::complex<double>*`.
    ComplexSpan<QkComplexF64> amplitudes_view() const {
        const QkComplexF64 *data = nullptr;
        size_t len = 0;
        QkError *err = nullptr;
        detail::check(qk_statevector_amplitudes_view(ptr_.get(), &data, &len, &err), err);
        return ComplexSpan<QkComplexF64>(data, len);
    }

    /// Copies amplitudes element-by-element into a caller-supplied `std::complex<double>` buffer.
    void copy_amplitudes(std::complex<double> *dst, size_t n) const {
        const auto view = amplitudes_view();
        if (view.size() > 0 && dst == nullptr) {
            throw Error(
                Status::InvalidArgument,
                ErrorPhase::InvalidInput,
                "destination buffer pointer must not be null",
                "destination buffer pointer must not be null",
                false,
                {});
        }
        if (n < view.size()) {
            throw Error(
                Status::BufferTooSmall,
                ErrorPhase::InvalidInput,
                "destination buffer too small for statevector amplitudes",
                "destination buffer too small for statevector amplitudes",
                false,
                {});
        }
        for (size_t i = 0; i < view.size(); ++i) {
            dst[i] = std::complex<double>(view[i].re, view[i].im);
        }
    }

    /// Copies amplitudes element-by-element into a `std::vector<std::complex<double>>`.
    std::vector<std::complex<double>> to_amplitudes() const {
        const auto view = amplitudes_view();
        std::vector<std::complex<double>> out;
        out.reserve(view.size());
        for (size_t i = 0; i < view.size(); ++i) {
            out.emplace_back(view[i].re, view[i].im);
        }
        return out;
    }

    double expectation(const std::vector<PauliTerm> &terms) const {
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        double val = 0.0;
        QkError *err = nullptr;
        detail::check(
            qk_statevector_expectation(
                ptr_.get(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                &val,
                &err),
            err);
        return val;
    }

private:
    std::unique_ptr<QkStatevector, detail::StatevectorDeleter> ptr_;
};

/// RAII wrapper around single-precision (`f32`) `QkStatevector32`.
class Statevector32 {
public:
    explicit Statevector32(QkStatevector32 *raw) noexcept : ptr_(raw) {}

    static Statevector32 zero(uint32_t num_qubits, const ResourceLimits *limits = nullptr) {
        QkStatevector32 *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_zero(num_qubits, limits ? &limits->raw : nullptr, &out, &err), err);
        return Statevector32(out);
    }

    static Statevector32 from_amplitudes(
        const std::vector<QkComplexF32> &amplitudes,
        const ResourceLimits *limits = nullptr) {
        QkStatevector32 *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_from_amplitudes(
                amplitudes.empty() ? nullptr : amplitudes.data(),
                amplitudes.size(),
                limits ? &limits->raw : nullptr,
                &out,
                &err),
            err);
        return Statevector32(out);
    }

    QkStatevector32 *raw() noexcept { return ptr_.get(); }
    const QkStatevector32 *raw() const noexcept { return ptr_.get(); }

    uint32_t num_qubits() const noexcept { return qk_statevector32_num_qubits(ptr_.get()); }
    size_t size() const noexcept { return qk_statevector32_len(ptr_.get()); }

    void apply(
        QkStandardGate gate,
        const std::vector<double> &params,
        const std::vector<uint32_t> &qubits) {
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_apply(
                ptr_.get(),
                gate,
                params.empty() ? nullptr : params.data(),
                params.size(),
                qubits.empty() ? nullptr : qubits.data(),
                qubits.size(),
                &err),
            err);
    }

    bool measure(uint32_t qubit, double threshold) {
        bool bit = false;
        QkError *err = nullptr;
        detail::check(qk_statevector32_measure(ptr_.get(), qubit, threshold, &bit, &err), err);
        return bit;
    }

    void reset(uint32_t qubit, double threshold) {
        QkError *err = nullptr;
        detail::check(qk_statevector32_reset(ptr_.get(), qubit, threshold, &err), err);
    }

    SampleResult sample(
        const std::vector<uint32_t> &qubits,
        const RunOptions *run_opts = nullptr) const {
        QkSampleResult *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_sample(
                ptr_.get(),
                qubits.empty() ? nullptr : qubits.data(),
                qubits.size(),
                run_opts ? &run_opts->raw : nullptr,
                &out,
                &err),
            err);
        return SampleResult(out);
    }

    double probability(uint64_t basis_index) const {
        double p = 0.0;
        QkError *err = nullptr;
        detail::check(qk_statevector32_probability(ptr_.get(), basis_index, &p, &err), err);
        return p;
    }

    std::vector<double> probabilities() const {
        std::vector<double> out(size());
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_copy_probabilities(ptr_.get(), out.data(), out.size(), &err), err);
        return out;
    }

    /// Zero-copy borrowed view of the underlying `QkComplexF32` amplitudes.
    ComplexSpan<QkComplexF32> amplitudes_view() const {
        const QkComplexF32 *data = nullptr;
        size_t len = 0;
        QkError *err = nullptr;
        detail::check(qk_statevector32_amplitudes_view(ptr_.get(), &data, &len, &err), err);
        return ComplexSpan<QkComplexF32>(data, len);
    }

    /// Copies amplitudes element-by-element into a caller-supplied `std::complex<float>` buffer.
    void copy_amplitudes(std::complex<float> *dst, size_t n) const {
        const auto view = amplitudes_view();
        if (view.size() > 0 && dst == nullptr) {
            throw Error(
                Status::InvalidArgument,
                ErrorPhase::InvalidInput,
                "destination buffer pointer must not be null",
                "destination buffer pointer must not be null",
                false,
                {});
        }
        if (n < view.size()) {
            throw Error(
                Status::BufferTooSmall,
                ErrorPhase::InvalidInput,
                "destination buffer too small for statevector32 amplitudes",
                "destination buffer too small for statevector32 amplitudes",
                false,
                {});
        }
        for (size_t i = 0; i < view.size(); ++i) {
            dst[i] = std::complex<float>(view[i].re, view[i].im);
        }
    }

    /// Copies amplitudes element-by-element into a `std::vector<std::complex<float>>`.
    std::vector<std::complex<float>> to_amplitudes() const {
        const auto view = amplitudes_view();
        std::vector<std::complex<float>> out;
        out.reserve(view.size());
        for (size_t i = 0; i < view.size(); ++i) {
            out.emplace_back(view[i].re, view[i].im);
        }
        return out;
    }

    double expectation(const std::vector<PauliTerm> &terms) const {
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        double val = 0.0;
        QkError *err = nullptr;
        detail::check(
            qk_statevector32_expectation(
                ptr_.get(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                &val,
                &err),
            err);
        return val;
    }

private:
    std::unique_ptr<QkStatevector32, detail::Statevector32Deleter> ptr_;
};

/// RAII wrapper around immutable `QkExecutionPlan`.
class ExecutionPlan {
public:
    explicit ExecutionPlan(QkExecutionPlan *raw) noexcept : ptr_(raw) {}

    const QkExecutionPlan *raw() const noexcept { return ptr_.get(); }

    size_t num_qubits() const noexcept { return qk_execution_plan_num_qubits(ptr_.get()); }
    size_t execution_width() const noexcept { return qk_execution_plan_execution_width(ptr_.get()); }
    size_t gate_count() const noexcept { return qk_execution_plan_gate_count(ptr_.get()); }
    size_t kernel_count() const noexcept { return qk_execution_plan_kernel_count(ptr_.get()); }
    size_t estimated_ir_bytes() const noexcept { return qk_execution_plan_estimated_ir_bytes(ptr_.get()); }
    size_t span_count() const noexcept { return qk_execution_plan_span_count(ptr_.get()); }

    QkSpan span(size_t idx) const {
        QkSpan out{};
        detail::check(qk_execution_plan_span_get(ptr_.get(), idx, &out), nullptr);
        return out;
    }

    size_t kernel_span_count(size_t kernel_idx) const {
        size_t count = 0;
        detail::check(qk_execution_plan_kernel_span_count(ptr_.get(), kernel_idx, &count), nullptr);
        return count;
    }

    QkSpan kernel_span(size_t kernel_idx, size_t span_idx) const {
        QkSpan out{};
        detail::check(qk_execution_plan_kernel_span_get(ptr_.get(), kernel_idx, span_idx, &out), nullptr);
        return out;
    }

private:
    std::unique_ptr<QkExecutionPlan, detail::ExecutionPlanDeleter> ptr_;
};

/// RAII wrapper around mutable `QkParameterizedPlan`.
class ParameterizedPlan {
public:
    explicit ParameterizedPlan(QkParameterizedPlan *raw) noexcept : ptr_(raw) {}

    QkParameterizedPlan *raw() noexcept { return ptr_.get(); }
    const QkParameterizedPlan *raw() const noexcept { return ptr_.get(); }

    size_t num_qubits() const noexcept { return qk_parameterized_plan_num_qubits(ptr_.get()); }
    size_t execution_width() const noexcept { return qk_parameterized_plan_execution_width(ptr_.get()); }
    size_t num_parameters() const noexcept { return qk_parameterized_plan_num_parameters(ptr_.get()); }

    QkParameterSlot parameter_slot(size_t idx) const {
        QkParameterSlot out{};
        detail::check(qk_parameterized_plan_parameter_get(ptr_.get(), idx, &out), nullptr);
        return out;
    }

    void bind(const std::vector<double> &values) {
        QkError *err = nullptr;
        detail::check(
            qk_parameterized_plan_bind(
                ptr_.get(),
                values.empty() ? nullptr : values.data(),
                values.size(),
                &err),
            err);
    }

    void bind_slots(const std::vector<QkParameterBinding> &bindings) {
        QkError *err = nullptr;
        detail::check(
            qk_parameterized_plan_bind_slots(
                ptr_.get(),
                bindings.empty() ? nullptr : bindings.data(),
                bindings.size(),
                &err),
            err);
    }

private:
    std::unique_ptr<QkParameterizedPlan, detail::ParameterizedPlanDeleter> ptr_;
};

/// RAII wrapper around `QkSimulator`.
class Simulator {
public:
    explicit Simulator(
        const CompileOptions *compile_opts = nullptr,
        const ResourceLimits *limits = nullptr) {
        QkSimulator *raw = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_new(
                compile_opts ? &compile_opts->raw : nullptr,
                limits ? &limits->raw : nullptr,
                &raw,
                &err),
            err);
        ptr_.reset(raw);
    }

    const QkSimulator *raw() const noexcept { return ptr_.get(); }

    ExecutionPlan compile(const Circuit &circuit, QkOutputKind output_kind) const {
        QkExecutionPlan *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_compile(ptr_.get(), circuit.raw(), output_kind, &out, &err), err);
        return ExecutionPlan(out);
    }

    ExecutionPlan compile_bound(
        const Circuit &circuit,
        QkOutputKind output_kind,
        const std::vector<QkParameterBinding> &bindings) const {
        QkExecutionPlan *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_compile_bound(
                ptr_.get(),
                circuit.raw(),
                output_kind,
                bindings.empty() ? nullptr : bindings.data(),
                bindings.size(),
                &out,
                &err),
            err);
        return ExecutionPlan(out);
    }

    ParameterizedPlan compile_parameterized(const Circuit &circuit, QkOutputKind output_kind) const {
        QkParameterizedPlan *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_compile_parameterized(ptr_.get(), circuit.raw(), output_kind, &out, &err),
            err);
        return ParameterizedPlan(out);
    }

    QkResourceEstimate estimate_resources(const ExecutionPlan &plan) const {
        QkResourceEstimate out{};
        QkError *err = nullptr;
        detail::check(qk_simulator_estimate_resources(ptr_.get(), plan.raw(), &out, &err), err);
        return out;
    }

    QkResourceEstimate estimate_run_resources(
        const ExecutionPlan &plan,
        const RunOptions *run_opts = nullptr) const {
        QkResourceEstimate out{};
        QkError *err = nullptr;
        detail::check(
            qk_simulator_estimate_run_resources(
                ptr_.get(), plan.raw(), run_opts ? &run_opts->raw : nullptr, &out, &err),
            err);
        return out;
    }

    QkResourceEstimate estimate_expectation_resources(
        const ExecutionPlan &plan,
        const std::vector<PauliTerm> &terms) const {
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        QkResourceEstimate out{};
        QkError *err = nullptr;
        detail::check(
            qk_simulator_estimate_expectation_resources(
                ptr_.get(),
                plan.raw(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                &out,
                &err),
            err);
        return out;
    }

    Statevector evolve(const ExecutionPlan &plan) const {
        QkStatevector *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_simulator_evolve(ptr_.get(), plan.raw(), &out, &err), err);
        return Statevector(out);
    }

    Statevector32 evolve_single(const ExecutionPlan &plan) const {
        QkStatevector32 *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_simulator_evolve_single(ptr_.get(), plan.raw(), &out, &err), err);
        return Statevector32(out);
    }

    Statevector evolve_parameterized(const ParameterizedPlan &plan) const {
        QkStatevector *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_simulator_evolve_parameterized(ptr_.get(), plan.raw(), &out, &err), err);
        return Statevector(out);
    }

    Statevector32 evolve_single_parameterized(const ParameterizedPlan &plan) const {
        QkStatevector32 *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_evolve_single_parameterized(ptr_.get(), plan.raw(), &out, &err), err);
        return Statevector32(out);
    }

    Statevector statevector(const Circuit &circuit) const {
        QkStatevector *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_simulator_statevector(ptr_.get(), circuit.raw(), &out, &err), err);
        return Statevector(out);
    }

    Statevector32 statevector32(const Circuit &circuit) const {
        QkStatevector32 *out = nullptr;
        QkError *err = nullptr;
        detail::check(qk_simulator_statevector32(ptr_.get(), circuit.raw(), &out, &err), err);
        return Statevector32(out);
    }

    SampleResult run(const ExecutionPlan &plan, const RunOptions *run_opts = nullptr) const {
        QkSampleResult *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_run(
                ptr_.get(), plan.raw(), run_opts ? &run_opts->raw : nullptr, &out, &err),
            err);
        return SampleResult(out);
    }

    SampleResult run_parameterized(
        const ParameterizedPlan &plan,
        const RunOptions *run_opts = nullptr) const {
        QkSampleResult *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_run_parameterized(
                ptr_.get(), plan.raw(), run_opts ? &run_opts->raw : nullptr, &out, &err),
            err);
        return SampleResult(out);
    }

    SampleResult sample(
        const Circuit &circuit,
        const RunOptions *run_opts = nullptr,
        QkSampleAlgorithmRequest algorithm_req = QK_SAMPLE_ALGO_AUTO) const {
        QkSampleResult *out = nullptr;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_sample(
                ptr_.get(),
                circuit.raw(),
                run_opts ? &run_opts->raw : nullptr,
                algorithm_req,
                &out,
                &err),
            err);
        return SampleResult(out);
    }

    double expectation(const ExecutionPlan &plan, const std::vector<PauliTerm> &terms) const {
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        double val = 0.0;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_expectation(
                ptr_.get(),
                plan.raw(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                &val,
                &err),
            err);
        return val;
    }

    std::vector<double> expectation_batch(
        const std::vector<const ExecutionPlan *> &plans,
        const std::vector<PauliTerm> &terms) const {
        std::vector<const QkExecutionPlan *> raw_plans;
        raw_plans.reserve(plans.size());
        for (const auto *p : plans) {
            raw_plans.push_back(p ? p->raw() : nullptr);
        }
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        std::vector<double> out(plans.size());
        QkError *err = nullptr;
        detail::check(
            qk_simulator_expectation_batch(
                ptr_.get(),
                raw_plans.empty() ? nullptr : raw_plans.data(),
                raw_plans.size(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                out.empty() ? nullptr : out.data(),
                out.size(),
                &err),
            err);
        return out;
    }

    double expectation_parameterized(
        const ParameterizedPlan &plan,
        const std::vector<PauliTerm> &terms) const {
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        double val = 0.0;
        QkError *err = nullptr;
        detail::check(
            qk_simulator_expectation_parameterized(
                ptr_.get(),
                plan.raw(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                &val,
                &err),
            err);
        return val;
    }

    std::vector<double> sweep_expectation(
        ParameterizedPlan &plan,
        const std::vector<double> &flat_params,
        const std::vector<PauliTerm> &terms) const {
        const size_t n_params = plan.num_parameters();
        const size_t num_sets = (n_params == 0) ? 0 : (flat_params.size() / n_params);
        auto raw_terms = detail::to_raw_pauli_terms(terms);
        std::vector<double> out(num_sets);
        QkError *err = nullptr;
        detail::check(
            qk_simulator_sweep_expectation(
                ptr_.get(),
                plan.raw(),
                flat_params.empty() ? nullptr : flat_params.data(),
                flat_params.size(),
                raw_terms.empty() ? nullptr : raw_terms.data(),
                raw_terms.size(),
                out.empty() ? nullptr : out.data(),
                out.size(),
                &err),
            err);
        return out;
    }

private:
    std::unique_ptr<QkSimulator, detail::SimulatorDeleter> ptr_;
};

} // namespace qasmkit
