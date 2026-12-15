# C / C++ 教程（C11 稳定 ABI 与 Header-only C++17）

QasmKit 提供独立的 C / C++ 绑定 crate（`qasmkit-c`，位于 [`bindings/c`](../bindings/c)），采用**两层架构**：

1. **C11 稳定 ABI**（[`bindings/c/include/qasmkit.h`](../bindings/c/include/qasmkit.h)）：零 C++ 运行时依赖，不透明句柄、显式状态码与结构化错误、前向兼容的 `struct_size` Options 协议，以及扁平表零分配 IR 遍历与零拷贝振幅视图。适合 C 项目、FFI 胶水层和二进制稳定的 SDK 集成。
2. **Header-only C++17 封装**（[`bindings/c/include/qasmkit.hpp`](../bindings/c/include/qasmkit.hpp)）：仅依赖 C++17 标准库与 `qasmkit.h`，提供 RAII 资源管理、`qasmkit::Error` 异常体系、IR range-for 视图、异常安全的 `include` 回调封装与类型安全的 `ComplexSpan`。

两层接口完整覆盖 OpenQASM 2.0 / 3.0 / 3.1 前端分析与方言转换、语言无关 IR 构造/遍历/统计/内联，以及纯 Rust CPU 仿真器（`f64`/`f32` 态向量、Pauli 期望值、静态/动态采样、Clifford 稳定子采样、参数化计划与扫描、资源预算检查）。

| 你要做什么 | C11 入口 | C++17 入口 |
| --- | --- | --- |
| 探测源码方言版本 | `qk_detect_version` | `qasmkit::detect_version` |
| 语义分析、展开 `include` 与获取诊断 | `qk_analyze` + `qk_analysis_*` | `qasmkit::analyze` + `AnalysisResult` |
| 源码规范化与 QASM 2 / 3 互转 | `qk_normalize` / `qk_qasm2_to_qasm3` / `qk_qasm3_to_qasm2` | `qasmkit::normalize` / `qasm2_to_qasm3` / `qasm3_to_qasm2` |
| 遍历 IR、统计、门内联与基集分解 | `qk_circuit_*` / `qk_circuit_stats` / `qk_circuit_inline_gates` | `Circuit::entry_block_view()` / `stats()` / `inline_gates()` |
| 不经源码直接构造 IR 电路 | `qk_circuit_builder_*` | `qasmkit::CircuitBuilder` |
| 态向量、期望值、采样与 Clifford 仿真 | `qk_simulator_*` | `qasmkit::Simulator` |
| 参数化电路批量扫描与交互式态向量 | `qk_simulator_compile_parameterized` / `qk_statevector_*` | `Simulator::compile_parameterized` / `Statevector` |

## 构建、安装与集成

### 1. 构建 Rust 动态库与静态库

需要 Rust 1.91 或更新版本。在仓库根目录运行：

```sh
cargo build --locked -p qasmkit-c --release
```

产物位于 `target/release/`（省略 `--release` 时位于 `target/debug/`）：

- **macOS**：`libqasmkit_c.dylib`、`libqasmkit_c.a`
- **Linux**：`libqasmkit_c.so`、`libqasmkit_c.a`
- **Windows**：`qasmkit_c.dll`、`qasmkit_c.dll.lib`、`qasmkit_c.lib`

### 2. 通过 CMake 集成（推荐）

[`bindings/c/CMakeLists.txt`](../bindings/c/CMakeLists.txt) 定义了两个导入目标：`QasmKit::qasmkit`（动态库）与 `QasmKit::qasmkit_static`（静态库），并自动生成 `QasmKitConfig.cmake`、`QasmKitConfigVersion.cmake` 与 `qasmkit.pc`：

```sh
cmake -S bindings/c -B build/qasmkit-c -DQASMKIT_USE_RELEASE=ON
cmake --build build/qasmkit-c
ctest --test-dir build/qasmkit-c --output-on-failure

# 可选：安装到指定前缀供外部项目 find_package / pkg-config 使用
cmake --install build/qasmkit-c --prefix /path/to/prefix
```

在你的项目 `CMakeLists.txt` 中链接（配置时传入 `-DCMAKE_PREFIX_PATH=/path/to/prefix`）：

```cmake
find_package(QasmKit REQUIRED)

# 动态链接
target_link_libraries(my_app PRIVATE QasmKit::qasmkit)

# 或静态链接（自动传递 QASMKIT_STATIC 宏和平台系统库）
# target_link_libraries(my_app PRIVATE QasmKit::qasmkit_static)
```

### 3. 通过 `pkg-config` 或命令行直接编译

安装后可通过 `pkg-config` 获取编译和链接参数：

```sh
PKG_CONFIG_PATH=/path/to/prefix/lib/pkgconfig pkg-config --cflags --libs qasmkit
```

也可以在仓库内直接调用 C11 / C++17 编译器链接 `target/release` 中的产物：

```sh
# macOS / Linux 动态链接（C++17）
c++ -std=c++17 main.cpp -Ibindings/c/include -Ltarget/release -lqasmkit_c -Wl,-rpath,target/release -o demo

# macOS / Linux 静态链接（C11，注意必须定义 QASMKIT_STATIC 并链接系统库）
cc -std=c11 -DQASMKIT_STATIC main.c -Ibindings/c/include target/release/libqasmkit_c.a -lm -lpthread -ldl -o demo
```

> Windows 静态链接同样需要定义 `QASMKIT_STATIC`，并链接 `ws2_32 userenv ntdll bcrypt advapi32`。

### 4. 运行时 ABI 版本校验

动态链接时可在启动阶段核对头文件与动态库的 ABI 版本是否兼容：

```c
#include "qasmkit.h"
#include <assert.h>

assert(qk_abi_major() == QASMKIT_ABI_MAJOR);
assert(qk_abi_minor() >= QASMKIT_ABI_MINOR);
```

C++17 中对应 `qasmkit::abi_major()`、`qasmkit::abi_minor()` 和 `qasmkit::version_string()`。

---

## 1. 分析 OpenQASM、虚拟 `include` 与诊断处理

前端本身不直接访问文件系统，内置 `qelib1.inc` 和 `stdgates.inc`。多文件项目可以通过以下两种方式提供自定义 `include`：

- **静态映射**：通过 `AnalyzeOptions::add_include`（C++17）或 `QkAnalyzeOptions.includes` 数组（C11）预先注入内存文件。
- **动态回调**：设置 `include_callback` 按需从磁盘、缓存或虚拟文件系统加载。在 C++17 中，回调抛出的任何异常都会被内部 trampoline 捕获并转为语义诊断，绝不会跨越 FFI 边界向 Rust 栈展开。

语法或语义错误不会让 `analyze` 失败（C11 返回 `QK_STATUS_OK`，C++17 不抛异常），而是写入 `AnalysisResult` 的诊断列表，方便编辑器或 CLI 一次性展示所有错误。

### C++17 示例：虚拟 `include`、动态回调与诊断渲染

```cpp
#include "qasmkit.hpp"

#include <cassert>
#include <iostream>
#include <string>

int main() {
    const std::string src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "include \"lib/bell.inc\";\n"
        "qreg q[2];\n"
        "creg c[2];\n"
        "bell q[0], q[1];\n"
        "measure q[0] -> c[0];\n"
        "measure q[1] -> c[1];\n";

    auto ver = qasmkit::detect_version(src);
    assert(ver.has_value() && *ver == qasmkit::Version::Qasm20);

    qasmkit::AnalyzeOptions opts;
    opts.set_filename("main.qasm")
        .set_source_id("project/main.qasm")
        .set_mode(qasmkit::AnalyzeMode::Strict)
        .add_include("lib/bell.inc", "gate bell a, b { h a; cx a, b; }\n");

    auto res = qasmkit::analyze(src, &opts);
    assert(res.ok());
    auto prog = res.program();
    std::cout << "Analyzed QASM 2.0, normalized:\n" << prog.emit() << '\n';

    // 非法输入：analyze 正常返回，检查 res.ok() 并遍历结构化诊断
    qasmkit::AnalyzeOptions bad_opts;
    bad_opts.set_filename("broken.qasm");
    auto bad = qasmkit::analyze("OPENQASM 3.1;\nqubit[1] q;\nbadgate q[0];\n", &bad_opts);
    assert(!bad.ok());
    for (const auto &diag : bad.diagnostics()) {
        std::cerr << "[" << diag.code.value_or("no-code") << "] " << diag.message << '\n';
        for (const auto &label : diag.labels) {
            if (label.span.has_value()) {
                std::cerr << "  at " << label.span->filename
                          << ":" << label.span->start_utf16.line + 1
                          << ":" << label.span->start_utf16.character + 1 << '\n';
            }
        }
    }
    std::cerr << bad.render_diagnostics(/*rich=*/false) << '\n';
    return 0;
}
```

### 纯 C11 示例：动态 `include` 回调与 `QkError` 释放

C11 层所有可失败函数返回 `QkStatus`，并通过可选的 `QkError **out_err` 输出结构化错误（成功时 `*out_err` 保证为 `NULL`；失败时若传入非 `NULL` 的 `out_err`，调用方需用 `qk_error_free(err)` 释放）：

```c
#include "qasmkit.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static QkStrView cstr(const char *s) {
    QkStrView v = { s, strlen(s) };
    return v;
}

static QkIncludeStatus my_include_cb(
    QkStrView path,
    QkStrView requester_id,
    void *user_data,
    QkIncludeSink *sink
) {
    (void)requester_id;
    (void)user_data;
    if (path.len == 7 && memcmp(path.ptr, "dyn.inc", 7) == 0) {
        if (qk_include_sink_set_content(sink, cstr("gate dyn_z a { z a; }\n")) != QK_STATUS_OK) {
            return QK_INCLUDE_OTHER_ERROR;
        }
        return QK_INCLUDE_FOUND;
    }
    return QK_INCLUDE_NOT_FOUND;
}

int main(void) {
    const char *src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "include \"dyn.inc\";\n"
        "qreg q[1];\n"
        "h q[0];\n"
        "dyn_z q[0];\n";

    QkAnalyzeOptions opts;
    memset(&opts, 0, sizeof(opts));
    opts.struct_size = sizeof(opts);
    assert(qk_analyze_options_init(&opts) == QK_STATUS_OK);
    opts.filename = cstr("main.qasm");
    opts.include_callback = my_include_cb;

    QkAnalysisResult *res = NULL;
    QkError *err = NULL;
    assert(qk_analyze(cstr(src), &opts, &res, &err) == QK_STATUS_OK);
    assert(err == NULL);

    if (!qk_analysis_ok(res)) {
        QkString rendered = { NULL, 0 };
        if (qk_analysis_render_diagnostics(res, false, &rendered, &err) == QK_STATUS_OK) {
            fprintf(stderr, "%.*s\n", (int)rendered.len, rendered.ptr);
            qk_string_free(rendered);
        }
        qk_error_free(err);
        qk_analysis_free(res);
        return 1;
    }

    QkProgram *prog = NULL;
    assert(qk_analysis_program(res, &prog, &err) == QK_STATUS_OK);
    assert(qk_program_version(prog) == QK_VERSION_QASM20);

    qk_program_free(prog);
    qk_analysis_free(res);
    return 0;
}
```

---

## 2. IR 遍历、统计、门内联与方言转换

通过 `program.to_ir()`（C11 为 `qk_program_to_ir`）可将已验证程序下沉到语言无关的 `Circuit`：

- **扁平表零分配遍历**：C11 通过 `qk_circuit_block_op_get`、`qk_circuit_op_target_get`、`qk_circuit_op_param_get` 按索引读取值类型视图，无需在 FFI 边界分配临时数组；C++17 在其上封装了零拷贝的 `entry_block_view()` / `block_view(id)` range-for 视图。
- **统计与门内联**：`stats()` 返回门计数、测量数、电路深度等摘要；`inline_gates()` 可将自定义复合门和门修饰符内联或分解到通用 `(U, CX)` 基集。
- **跨方言转换**：顶层函数 `normalize`、`qasm2_to_qasm3`、`qasm3_to_qasm2` 支持一步完成规范化与版本转换；也可以从 `Circuit` 调用 `to_qasm2()` / `to_qasm3()`。

```cpp
#include "qasmkit.hpp"

#include <cassert>
#include <iostream>

int main() {
    const std::string src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "gate bell a, b { h a; cx a, b; }\n"
        "qreg q[2];\n"
        "creg c[2];\n"
        "bell q[0], q[1];\n"
        "measure q[0] -> c[0];\n"
        "if (c == 1) x q[1];\n";

    auto circ = qasmkit::analyze(src).program().to_ir();
    assert(circ.num_qubits() == 2);
    assert(circ.profile() == qasmkit::IrProfile::DynamicFeedback);

    // 零拷贝 range-for 遍历 IR 操作与条件分支子块
    for (const auto op : circ.entry_block_view()) {
        if (op.is_gate_call()) {
            std::cout << "gate targets:";
            for (uint32_t q : op.targets()) {
                std::cout << " q[" << q << "]";
            }
            std::cout << '\n';
        } else if (op.is_if()) {
            auto then_blk = circ.block_view(op.then_block_id().value());
            std::cout << "if-branch ops: " << then_blk.size() << '\n';
        }
    }

    // 统计信息
    auto stats = circ.stats();
    auto summary = stats.summary();
    assert(summary.num_qubits == 2);
    assert(summary.measure_count == 1);

    // 将自定义门内联并分解到 (U, CX) 通用基集
    QkInlineOptions iopts = {};
    iopts.struct_size = sizeof(iopts);
    assert(qk_inline_options_init(&iopts) == QK_STATUS_OK);
    iopts.basis = QK_INLINE_BASIS_UNIVERSAL_U_CX;
    auto decomposed = circ.inline_gates(&iopts);

    // 导出为 OpenQASM 3.1（自动插入 reset q; 以满足 QASM 3 显式初始化契约）
    QkToQasm3Options q3opts = {};
    q3opts.struct_size = sizeof(q3opts);
    assert(qk_to_qasm3_options_init(&q3opts) == QK_STATUS_OK);
    q3opts.version = QK_VERSION_QASM31;
    q3opts.has_input = true;
    q3opts.input = QK_LIFT_RESET_TO_ZERO;
    std::string qasm3 = decomposed.to_qasm3(&q3opts);
    assert(qasm3.find("OPENQASM 3.1;") != std::string::npos);

    // 顶层一步式转换与规范化
    std::string converted = qasmkit::qasm2_to_qasm3(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n");
    assert(converted.find("OPENQASM 3.0;") != std::string::npos);
    std::string back_to_2 = qasmkit::qasm3_to_qasm2(converted);
    assert(back_to_2.find("OPENQASM 2.0;") != std::string::npos);
    return 0;
}
```

---

## 3. 用 `CircuitBuilder` 程序化构造电路

当电路来自上游编译器或 SDK 内部数据结构时，可直接用 `CircuitBuilder` 构造并校验 IR，无需拼装 OpenQASM 字符串。Builder 支持物理量子位绑定、自定义复合门/不透明门、条件分支以及任意宽度无符号大整数（`BigInt`）比较表达式：

```cpp
#include "qasmkit.hpp"

#include <cassert>
#include <iostream>

int main() {
    qasmkit::CircuitBuilder b;
    uint32_t qreg = b.add_qreg("q", 2);
    uint32_t q0 = b.qubit(qreg, 0);
    uint32_t q1 = b.qubit(qreg, 1);

    // 可选：将逻辑量子位绑定到后端物理编号
    b.bind_physical_qubit(q0, 5);

    // 130 位经典寄存器与大整数字面量比较
    uint32_t creg = b.add_bit_reg("c", 130);
    uint32_t var_e = b.expr_var(creg);
    uint32_t big_e = b.expr_uint_decimal("340282366920938463463374607431768211498");
    uint32_t cond_e = b.expr_binary(QK_BINARY_EQ, var_e, big_e);

    uint32_t then_b = b.add_block();
    b.add_standard_gate(then_b, QK_GATE_X, {}, { q1 });

    b.add_standard_gate(b.entry_block(), QK_GATE_H, {}, { q0 });
    b.add_if_else(b.entry_block(), cond_e, then_b);

    auto circ = b.build();
    assert(circ.physical_qubit(0) == 5u);
    assert(!circ.physical_qubit(1).has_value());

    // 以小端 64 位 limb 读取大整数（42 + 0 * 2^64 + 1 * 2^128）
    auto limbs = circ.expr_uint_to_limbs_le(big_e);
    assert(limbs.size() == 3 && limbs[0] == 42u && limbs[1] == 0u && limbs[2] == 1u);
    assert(circ.expr_uint_decimal(big_e) == "340282366920938463463374607431768211498");
    std::cout << "Built circuit with " << circ.num_qubits() << " qubits\n";
    return 0;
}
```

---

## 4. CPU 仿真：态向量、Pauli 期望值、采样与 Clifford 稳定子

`Simulator`（C11 为 `QkSimulator`）封装编译选项（`CompileOptions`，可选双精度 `QK_PRECISION_DOUBLE` 或单精度 `QK_PRECISION_SINGLE`）和资源预算（`ResourceLimits`）：

- **态向量演化与 Pauli 期望值**：先 `compile(circ, QK_OUTPUT_STATEVECTOR)` 得到不可变的 `ExecutionPlan`（要求电路不含测量/条件分支），再调用 `evolve()` 或 `expectation()`；也可用便捷入口 `statevector()` / `statevector32()`。
- **采样与 Clifford 稳定子**：`sample()` 支持静态电路、带经典反馈的动态电路，以及纯 Clifford 电路的稳定子后端（`QK_SAMPLE_ALGO_AUTO` 自动选择，`QK_SAMPLE_ALGO_STABILIZER` 强制稳定子，可在毫秒级采样上百比特 GHZ 态）。

### C++17 示例：Bell 态向量、期望值、采样与 100 比特 Clifford GHZ

```cpp
#include "qasmkit.hpp"

#include <cassert>
#include <cmath>
#include <iostream>
#include <string>
#include <vector>

int main() {
    qasmkit::Simulator sim;

    // 1. 纯酉 Bell 态：态向量演化与 <Z_0 Z_1> 期望值
    auto bell_unitary = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n"
        "qreg q[2];\nh q[0];\ncx q[0], q[1];\n")
        .program()
        .to_ir();

    auto plan = sim.compile(bell_unitary, QK_OUTPUT_STATEVECTOR);
    auto est = sim.estimate_resources(plan);
    qasmkit::check_resource_estimate(est); // 若超出 ResourceLimits 抛出 Status::BudgetExceeded

    auto sv = sim.evolve(plan);
    auto view = sv.amplitudes_view(); // 零拷贝 ComplexSpan<QkComplexF64>
    assert(view.size() == 4);
    assert(std::abs(view[0].re - 0.7071067811865476) < 1e-12);
    assert(std::abs(view[3].re - 0.7071067811865476) < 1e-12);

    std::vector<qasmkit::PauliTerm> zz{
        qasmkit::PauliTerm{ 1.0, { { 0, QK_PAULI_Z }, { 1, QK_PAULI_Z } } },
    };
    assert(std::abs(sim.expectation(plan, zz) - 1.0) < 1e-12);

    // 2. 单精度 f32 态向量
    qasmkit::CompileOptions c32;
    c32.raw.precision = QK_PRECISION_SINGLE;
    qasmkit::Simulator sim32(&c32);
    auto sv32 = sim32.statevector32(bell_unitary);
    assert(std::abs(sv32.amplitudes_view()[0].re - 0.70710678f) < 1e-5f);

    // 3. 确定性采样（固定 seed + 记录每 shot 比特串）
    auto bell_meas = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n"
        "qreg q[2];\ncreg c[2];\nh q[0];\ncx q[0], q[1];\n"
        "measure q[0] -> c[0];\nmeasure q[1] -> c[1];\n")
        .program()
        .to_ir();

    qasmkit::RunOptions ropts;
    ropts.raw.shots = 1024;
    ropts.raw.seed = 42;
    ropts.raw.memory = true;
    auto samples = sim.sample(bell_meas, &ropts);
    assert(samples.total_shots() == 1024);
    assert(samples.has_memory() && samples.memory_len() == 1024);
    for (size_t i = 0; i < samples.counts_len(); ++i) {
        auto entry = samples.counts_get(i);
        std::cout << samples.counts_format_bitstring(i) << ": " << entry.count << '\n';
    }

    // 4. 100 比特 Clifford GHZ 稳定子采样
    std::string ghz_src =
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n"
        "qreg q[100];\ncreg c[100];\nh q[0];\n";
    for (int i = 0; i < 99; ++i) {
        ghz_src += "cx q[" + std::to_string(i) + "], q[" + std::to_string(i + 1) + "];\n";
    }
    ghz_src += "measure q -> c;\n";
    auto ghz_circ = qasmkit::analyze(ghz_src).program().to_ir();

    qasmkit::RunOptions ghz_opts;
    ghz_opts.raw.shots = 64;
    ghz_opts.raw.seed = 7;
    auto ghz_res = sim.sample(ghz_circ, &ghz_opts, QK_SAMPLE_ALGO_STABILIZER);
    for (size_t i = 0; i < ghz_res.counts_len(); ++i) {
        std::string bits = ghz_res.counts_format_bitstring(i);
        assert(bits == std::string(100, '0') || bits == std::string(100, '1'));
    }
    return 0;
}
```

### 纯 C11 示例：态向量演化与零拷贝读取

```c
#include "qasmkit.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static QkStrView cstr(const char *s) {
    QkStrView v = { s, strlen(s) };
    return v;
}

int main(void) {
    const char *src =
        "OPENQASM 2.0;\n"
        "include \"qelib1.inc\";\n"
        "qreg q[2];\n"
        "h q[0];\n"
        "cx q[0], q[1];\n";

    QkAnalysisResult *res = NULL;
    QkProgram *prog = NULL;
    QkCircuit *circ = NULL;
    QkSimulator *sim = NULL;
    QkExecutionPlan *plan = NULL;
    QkStatevector *sv = NULL;
    QkError *err = NULL;

    assert(qk_analyze(cstr(src), NULL, &res, &err) == QK_STATUS_OK);
    assert(qk_analysis_ok(res));
    assert(qk_analysis_program(res, &prog, &err) == QK_STATUS_OK);
    assert(qk_program_to_ir(prog, NULL, &circ, &err) == QK_STATUS_OK);

    assert(qk_simulator_new(NULL, NULL, &sim, &err) == QK_STATUS_OK);
    assert(qk_simulator_compile(sim, circ, QK_OUTPUT_STATEVECTOR, &plan, &err) == QK_STATUS_OK);
    assert(qk_simulator_evolve(sim, plan, &sv, &err) == QK_STATUS_OK);

    const QkComplexF64 *amps = NULL;
    size_t len = 0;
    assert(qk_statevector_amplitudes_view(sv, &amps, &len, &err) == QK_STATUS_OK);
    printf("|00> = %.6f + %.6fi, |11> = %.6f + %.6fi\n",
           amps[0].re, amps[0].im, amps[3].re, amps[3].im);

    qk_statevector_free(sv);
    qk_execution_plan_free(plan);
    qk_simulator_free(sim);
    qk_circuit_free(circ);
    qk_program_free(prog);
    qk_analysis_free(res);
    return 0;
}
```

---

## 5. 参数化电路扫描与交互式态向量

对于 VQE / QAOA 等需要反复修改旋转角求期望值的场景：

- `compile_parameterized` 编译一次后，可通过 `parameter_slot(i)` 查询每个参数槽位的位置（门参数 `QK_PARAM_SLOT_GATE` 或表达式字面量 `QK_PARAM_SLOT_EXPRESSION`），再调用 `sweep_expectation` 批量求值，避免重复编译。
- 也可以用 `compile_bound` 传入显式 `(slot, value)` 数组一次性编译成常规 `ExecutionPlan`。
- `Statevector`（`f64`）和 `Statevector32`（`f32`）支持从 `|0...0>` 或自定义振幅初始化，并逐步调用 `apply`、`measure`、`reset`、`probability` 和 `copy_amplitudes`。

```cpp
#include "qasmkit.hpp"

#include <cassert>
#include <cmath>
#include <complex>
#include <vector>

int main() {
    auto rx_circ = qasmkit::analyze(
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\n"
        "qreg q[1];\nrx(0.0) q[0];\n")
        .program()
        .to_ir();

    qasmkit::Simulator sim;
    auto pplan = sim.compile_parameterized(rx_circ, QK_OUTPUT_STATEVECTOR);
    assert(pplan.num_parameters() == 1);
    auto slot = pplan.parameter_slot(0);

    std::vector<qasmkit::PauliTerm> z0{
        qasmkit::PauliTerm{ 1.0, { { 0, QK_PAULI_Z } } },
    };
    constexpr double kPi = 3.14159265358979323846;

    // 批量扫描多个参数点（pplan 为可变引用，需独占访问）
    auto sweep = sim.sweep_expectation(pplan, { 0.0, kPi / 2.0, kPi }, z0);
    assert(std::abs(sweep[0] - 1.0) < 1e-12);
    assert(std::abs(sweep[1] - 0.0) < 1e-12);
    assert(std::abs(sweep[2] - (-1.0)) < 1e-12);

    // 显式槽位绑定并编译为不可变 ExecutionPlan
    auto bound = sim.compile_bound(
        rx_circ, QK_OUTPUT_STATEVECTOR, { QkParameterBinding{ slot, kPi } });
    assert(std::abs(sim.expectation(bound, z0) - (-1.0)) < 1e-12);

    // 交互式态向量：自定义初态、测量、重置与拷贝振幅
    auto sv = qasmkit::Statevector::from_amplitudes({ { 0.0, 0.0 }, { 1.0, 0.0 } });
    std::vector<std::complex<double>> buf(sv.size());
    sv.copy_amplitudes(buf.data(), buf.size());
    assert(std::abs(buf[1].real() - 1.0) < 1e-12);
    assert(sv.measure(0, 0.5) == true);
    sv.reset(0, 0.5);
    assert(std::abs(sv.probability(0) - 1.0) < 1e-12);
    return 0;
}
```

---

## 核心契约、默认预算与线程安全

### 1. Options 前向兼容协议

所有 `Qk*Options` 与 `QkInputLimits` / `QkResourceLimits` 结构体均由调用方分配内存，并先设置 `struct_size = sizeof(opts)` 再调用对应的 `qk_*_init(&opts)` 初始化。复合选项（如 `QkAnalyzeOptions.limits`、`QkConvertOptions` 的四个子选项）均通过可选 `const` 指针引用（`NULL` 表示使用默认值），保证子结构体未来可在末尾追加字段而不破坏外层 ABI 布局：

```c
QkCompileOptions copts = {0};
copts.struct_size = sizeof(copts);
assert(qk_compile_options_init(&copts) == QK_STATUS_OK);
copts.precision = QK_PRECISION_SINGLE;
```

C++17 中的 `qasmkit::AnalyzeOptions`、`CompileOptions`、`ResourceLimits`、`RunOptions` 已在构造函数中自动完成 `struct_size` 与 `*_init` 初始化。

### 2. 默认资源预算与独立预估校验

为防止非法或超大输入耗尽宿主内存，`qasmkit-c` 默认启用以下护栏（均可通过对应结构体调整）：

| 类别 | 字段 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `QkInputLimits` | `max_bytes` | `8 MiB` | 单文件源码上限 |
| `QkInputLimits` | `max_total_include_bytes` | `16 MiB` | 所有 `include` 文件总字节上限 |
| `QkInputLimits` | `max_includes` | `256` | 最大包含文件数 |
| `QkInputLimits` | `max_diagnostics` | `1024` | 返回诊断条数上限（超出时 `diagnostics_truncated = true`） |
| `QkResourceLimits` | `max_threads` | `1` | 最大并发执行线程数（至少为 `1`） |
| `QkResourceLimits` | `max_bytes` | `512 MiB` | 态向量与工作区同时存活的内存上限 |
| `QkResourceLimits` | `max_shots` | `1,000,000` | 单次采样最大 shot 数 |
| `QkResourceLimits` | `max_output_bytes` | `512 MiB` | 单次输出结果大小上限 |
| `QkResourceLimits` | `max_execution_work` | `1 << 34` | 单次仿真或参数扫描累计执行工作量上限 |

`qk_simulator_estimate_*` 返回**未检查的** `QkResourceEstimate`（超限时函数本身仍返回 `QK_STATUS_OK`），便于调用方先读取预计内存和工作量；随后调用 `qk_resource_estimate_check(&est, &err)`（C++17 为 `qasmkit::check_resource_estimate(est)`）执行上限校验（超限返回 `QK_STATUS_BUDGET_EXCEEDED`）。

### 3. 内存所有权与生命周期

- **所有句柄**：凡是通过 `qk_*` 输出指针创建的不透明句柄，都必须由对应的 `qk_*_free` 释放；对 `NULL` 调用 `*_free` 是安全的空操作。
- **所有权字符串 `QkString`**：由 `qk_string_free` 释放（释放后不可再用）。
- **借用视图 `QkStrView` 与 `amplitudes_view`**：直接指向父句柄内部内存，**不可**手动释放，且不得在父句柄被销毁或修改（如 `Statevector` 执行 `apply`/`measure`/`reset`）后继续解引用。
- **缓冲不足语义**：`qk_statevector_copy_amplitudes`、`qk_statevector_copy_probabilities`、`qk_circuit_expr_uint_to_limbs_le`、`qk_simulator_sweep_expectation` 等写入调用方缓冲的函数，当容量不足时返回 `QK_STATUS_BUFFER_TOO_SMALL` 且**不修改**目标缓冲。

### 4. 线程安全规则

- **并发只读安全**：`QkAnalysisResult`、`QkProgram`、`QkCircuit`、`QkCircuitStats`、`QkSimulator`、`QkExecutionPlan`、`QkSampleResult`、`QkError` 以及 C++17 `const qasmkit::AnalyzeOptions` 在创建后不可变，支持多线程并发只读访问。
- **独占可变访问**：`QkCircuitBuilder`、`QkParameterizedPlan`（`bind` / `bind_slots` / `sweep_expectation`）、`QkStatevector` / `QkStatevector32`（`apply` / `measure` / `reset`）以及所有 `*_free` 函数需要外部同步独占访问。

### 5. 零拷贝复数视图、位序与数值一致性

- **复数视图**：`qk_statevector_amplitudes_view` / `qk_statevector32_amplitudes_view` 直接借用底层 `#[repr(C)]` 振幅数组（`const QkComplexF64 *` / `const QkComplexF32 *`）。C++17 中通过 `ComplexSpan<T>` 的 `.re` / `.im` 读取，或调用 `to_amplitudes()` / `copy_amplitudes()` 显式转换为 `std::complex`，避免未定义的类型双关。
- **位序**：与 Rust 核心、Python 和 WASM 绑定一致，逻辑量子位 `0` 为最低位；多比特门的首操作数为局部最高位。
- **跨平台浮点容差**：相同 `seed` 下采样计数稳定；振幅与期望值在跨平台比对时建议使用容差（`f64` 约 `1e-12`，`f32` 约 `1e-5`）。

---

## 维护者验证

修改 `bindings/c` 或公开 FFI 签名后，运行以下全套检查：

```sh
# 1. 重新生成并校验 C 头文件无漂移
cargo run --locked -p qasmkit-c --features gen-header --bin qasmkit-gen-header -- --write
cargo run --locked -p qasmkit-c --features gen-header --bin qasmkit-gen-header -- --check

# 2. Rust 核心、ABI 布局、WASM 测试向量一致性和 panic 隔离测试
cargo test --locked -p qasmkit-c --features test-hooks

# 3. 构建动态库与静态库并通过 CMake / CTest 验证纯 C11 与 C++17
cargo build --locked -p qasmkit-c
cmake -S bindings/c -B /tmp/qasmkit-c-build
cmake --build /tmp/qasmkit-c-build
ctest --test-dir /tmp/qasmkit-c-build --output-on-failure
```
