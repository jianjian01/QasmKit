# QasmKit

[![Release](https://github.com/jianjian01/QasmKit/actions/workflows/release.yml/badge.svg)](https://github.com/jianjian01/QasmKit/actions/workflows/release.yml)

简体中文 | [English](./README.en.md)

QasmKit 是纯 Rust 实现的 OpenQASM 2.0、3.0 和 3.1 前端与电路工具链。它提供可恢复的解析、语义分析和诊断、语言无关的电路 IR、门内联与基集分解、CPU 仿真，以及 Rust、Python、WebAssembly、C / C++ 和命令行入口。

如果只需要某个阶段，可以从对应的 crate 或 API 开始；需要端到端流程时，可以直接使用 `qasmkit` crate 或 `qasmkit` CLI。

## 快速开始

安装 CLI（需要 Rust 1.91 或更新版本，安装后的命令名为 `qasmkit`）：

```sh
cargo install qasmkit-cli
```

把下面的程序保存为 `bell.qasm`：

```qasm
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
```

然后运行：

```sh
qasmkit check --strict bell.qasm
qasmkit sample bell.qasm --shots 1024 --seed 42
qasmkit convert --to qasm3 bell.qasm
```

`check` 会依次完成解析、`include` 展开和语义检查；`sample` 将可执行电路转入 IR 后采样，结果只会出现 `00` 和 `11`；`convert` 通过 IR 导出 OpenQASM 3。用 `qasmkit --help` 查看全部子命令，完整说明见[命令行指南](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md)。

## Rust 使用

```sh
cargo add qasmkit
# 采样、态向量或期望值计算需要单独添加：
cargo add qasmkit-sim
```

`qasmkit-sim` 需要单独添加为依赖。下面的示例把一份 OpenQASM 2 源码转换为 OpenQASM 3，再转为已验证的 IR：

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

    let qasm3 = qasmkit::qasm2_to_qasm3(source)?;
    let circuit = qasmkit::to_ir(&qasm3)?;
    assert_eq!(circuit.num_qubits(), 2);

    Ok(())
}
```

`qasmkit` 统一导出 `common`、`ir`、`qasm2` 和 `qasm3`；`qasmkit-qasm2`、`qasmkit-qasm3`、`qasmkit-ir` 和 `qasmkit-sim` 也可以单独作为依赖。更多内容见 [Rust 快速上手](https://github.com/jianjian01/QasmKit/blob/main/docs/getting-started.md) 和 [IR 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md)。

## Python 使用

Python 绑定要求 CPython 3.11 或更新版本：

```sh
python -m pip install qasmkit
```

```python
import qasmkit as q

circuit = q.loads_circuit("""
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
""")
print(circuit.sample(shots=1024, seed=42))
```

Python 侧同样提供解析、符号查询、源码改写和前端扩展能力；`Circuit` 支持统计、采样、态向量、期望值、门内联以及 QASM 导出。详见 [Python 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)。

## 能做什么

- **读取与分析**：`lex`、`parse`、`analyze` 提供词法分析、带错误恢复的语法树、语义检查，以及带源码位置的诊断，适合编辑器、Linter 和 IDE 集成。两套方言前端独立实现；`IncludeResolver` 由宿主注入，内置 `qelib1.inc` 和 `stdgates.inc`，前端本身不直接访问文件系统。
- **构建与生成**：两套方言各有 `ProgramBuilder` 与 `emit` / `emit_resolved`，用于程序化构造和规范化输出源码。
- **IR 转换与变换**：`to_ir`、`from_ir` 负责语言前端与 IR 之间的转换；根 crate 还提供 `qasmkit::to_ir`、`qasm2_to_qasm3`、`qasm3_to_qasm2` 和 `normalize` 一步式入口。IR 支持校验、门内联、基集分解、能力查询和电路统计。
- **CPU 仿真**：`qasmkit-sim` 提供态向量演化、Pauli 期望值、静态与动态采样、Clifford 稳定子采样和参数扫描。
- **命令行与多语言绑定**：CLI 覆盖检查、统计、采样、态向量、期望值、规范化、展开、分解和方言转换；Python、WebAssembly（JS/TS 与 WASI Preview 2）和 C11 / C++17 绑定提供从源码分析、IR 构造到仿真的一致接口。

## 前端分析与诊断

`lex`、`parse`、`analyze` 分别给出 token、带错误恢复的部分语法树和完整语义结果。分析失败时仍可取得已展开的源码与部分语义表，诊断会携带跨 `include` 的源码位置，适合编辑器、Linter 和代码生成工具。

下面的示例通过 `MemoryIncludeResolver` 注入一个内存包含文件，再对 QASM 3 程序做语义分析；失败时使用 rich 渲染器打印诊断：

```rust
use qasmkit::common::{MemoryIncludeResolver, RenderOptions, render_diagnostics_with};
use qasmkit::qasm3::{self, AnalyzeOptions, StdlibPolicy};

fn main() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("lib/bell.inc", "gate bell a, b { h a; cx a, b; }\n");

    let source = r#"
OPENQASM 3.0;
include "stdgates.inc";
include "lib/bell.inc";
qubit[2] q;
reset q;
bell q[0], q[1];
"#;

    let mut options = AnalyzeOptions::default();
    options.stdlib = StdlibPolicy::BuiltinFirst;
    let output = qasm3::analyze_with_options("main.qasm", source, &resolver, &options);

    if let Some(program) = output.verified() {
        println!("符号数: {}", program.resolved().symbols.len());
    } else {
        eprintln!(
            "{}",
            render_diagnostics_with(
                &output.diagnostics,
                &output.expansion().sources,
                &RenderOptions::rich(),
            )
        );
    }
}
```

`IncludeResolver` 可以替换为读取磁盘、虚拟文件系统或宿主缓存的实现；QASM 2 和 QASM 3 使用同一套接口。Python 中的对应入口是 `q.lex`、`q.parse` 和 `q.analyze`，CLI 对应 `qasmkit check`。

## 支持范围与边界

- **OpenQASM 2.0**：支持 `qelib1.inc`、`include` 展开、宽松/严格预设、规范化输出和 IR 双向转换；导回 QASM 2 时需满足门表示与全局相位约束。
- **OpenQASM 3.0 / 3.1**：前端覆盖类型、控制流、子程序、时序和校准；**转换到可执行 IR 的仅是电路子集**，包括受限的测量反馈 `if`。循环、时序、校准等构造不会进入 IR。
- **QASM 3 初始化**：分析通过不等于可以下沉。默认转换要求能证明量子位和经典存储已初始化，例如在门操作前显式执行 `reset`。
- **IR 不保证能导出 QASM**：`VerifiedIr` 通过 IR 校验，不代表它一定能表示为 OpenQASM。IR 有意比单一源语言更宽，例如允许通用布尔条件、依赖门形参的实数表达式等；这类构造在 `from_ir` 时返回明确诊断，通常为 `Q3C001`，不会静默输出不等价的源码。
- **源码生成与语义检查分离**：`ProgramBuilder` 和 `emit` 负责构造 AST 和生成语法；生成后的程序是否满足方言语义，应再通过对应的 `analyze` 检查。

各语言的具体兼容性、转换规则和失败列表见：

- **OpenQASM 2.0**：[规范兼容性](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/compatibility.md) · [IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- **OpenQASM 3.0 / 3.1**：[规范兼容性](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/compatibility.md) · [IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)

## 文档

| 要做什么 | 从这里开始 |
| --- | --- |
| 在终端或 CI 中检查、转换、统计或采样 | [命令行指南](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md) |
| 在 Rust 中分析、构建或运行电路 | [Rust 快速上手](https://github.com/jianjian01/QasmKit/blob/main/docs/getting-started.md) |
| 在 Python 中处理源码、编辑或采样 | [Python 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md) |
| 在浏览器、Node.js 或 WASI 中分析、转换或仿真电路 | [WebAssembly 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md) |
| 在 C11 或 C++17 项目中分析、遍历 IR 或运行仿真器 | [C / C++ 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/c-cpp.md) |
| 理解 IR、做门内联或基集分解 | [IR 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md) |
| 运行态向量、采样、期望值或参数扫描 | [CPU 仿真指南](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md) |
| 查看全部指南和参考资料 | [文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md) |

需要核对 Rust 类型、方法签名和诊断信息时，可在仓库中运行 `cargo doc --workspace --no-deps --open`。

## 项目结构

| Crate | 职责 |
| --- | --- |
| `qasmkit` | Rust 统一入口，导出 `common`、`ir`、`qasm2` 和 `qasm3` |
| `qasmkit-common` | 源码位置、诊断、UTF-16 行列映射和 `include` 抽象 |
| `qasmkit-qasm2` / `qasmkit-qasm3` | 各自方言的解析、分析、源码生成和 IR 转换 |
| `qasmkit-ir` | 语言无关的电路构造、校验、内联、基集分解和统计 |
| `qasmkit-sim` | 独立 Rust 依赖，提供态向量、Pauli 期望值、静态与动态采样、Clifford 稳定子采样及参数扫描 |
| `qasmkit-cli` | 构建 `qasmkit` 可执行文件 |
| `qasmkit-python` | PyO3 绑定，构建 Python 的 `qasmkit` 包 |
| `qasmkit-wasm` | WebAssembly 绑定，面向 JS/TS（浏览器 / Node.js / Edge）与 WASI Preview 2 |
| `qasmkit-c` | C11 稳定 ABI（动态/静态库）与 Header-only C++17 封装，附带 CMake / `pkg-config` 集成 |

Rust 核心库只依赖标准库和工作区内的 crate。Unix 上的 CLI 通过 `rustix` 访问文件；Python、WASM 和 C / C++ 绑定各自通过 PyO3、`wasm-bindgen` / `wit-bindgen` 和 C11 FFI 接入核心库。

## 开发验证

```sh
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets
cargo fmt --all -- --check
cargo doc --locked --workspace --no-deps
python3 scripts/verify-doc-examples.py
```

Python wheel、WebAssembly 产物和 C / C++ 绑定的构建与验证分别见 [Python 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)、[WebAssembly 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md) 和 [C / C++ 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/c-cpp.md)。参与项目开发时，请先阅读 [AGENTS.md](https://github.com/jianjian01/QasmKit/blob/main/AGENTS.md)。

## 参考项目

- [OpenQASM](https://github.com/openqasm/openqasm)
- [Microsoft QDK](https://github.com/microsoft/qdk) · [qdk_openqasm](https://github.com/microsoft/qdk/blob/main/source/qdk_openqasm/README.md)

## 许可证

项目采用 Apache-2.0 许可证，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。
