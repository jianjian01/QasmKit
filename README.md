# QasmKit

QasmKit 是一个以 Rust 为核心的 **OpenQASM 前端基础设施**，面向多语言量子 SDK、模拟器、编译器与开发工具（Linter / Formatter / LSP）。

根 crate 是门面库，各 Rust 库均无第三方依赖或文件系统强耦合。独立的 [命令行工具](docs/cli.md) 支持 OpenQASM 2.0，Unix 构建通过 `rustix` 处理文件访问。

## 从源码安装命令行工具

在仓库根目录执行以下命令。六个子命令、示例、JSON v1 和退出码见[命令行指南](docs/cli.md)。

```sh
cargo install --locked --path crates/cli
qasmkit --help
```

## 核心特性

- **双版本独立前端**：OpenQASM 2（`qasmkit::qasm2`）与 OpenQASM 3（`qasmkit::qasm3`，规划中）独立实现，互不依赖。通用模块 `qasmkit::common` 提供源码定位、诊断渲染与 `include` 抽象。
- **手写无 `panic!` 前端与错误恢复**：任意非法输入均产出结构化诊断与部分 AST，带显式表达式深度/节点、`include` 展开、广播物化与输出字节预算保护。
- **无磁盘耦合 & 内嵌标准库**：通过 `IncludeResolver` 注入 `include` 解析，内嵌论文原版 23 门 `qelib1.inc`（`Qelib1::Spec`）与 Qiskit 传统 42 门扩展（`Qelib1::QiskitLegacy`），兼容 WASM 与沙箱环境。
- **完整 OpenQASM 2 流水线**：支持词法、语法、`include` 展开、语义分析、寄存器广播展开、代码构建（`ProgramBuilder`）与规范严格 OpenQASM 2.0 导出（`emit` / `emit_resolved`）。
- **电路 IR 与双向转换**：用 `VerifiedProgram::to_ir` 或 `qasm2::to_ir` 将已验证的 OpenQASM 2 程序转换为 IR，进行门内联、基集分解和深度统计；用 `qasm2::from_ir` 将可表示的 IR 转回 OpenQASM 2 AST。详见 [IR 中间表示](docs/ir.md) 与 [QASM 2 与 IR 双向转换](docs/qasm2/ir-conversion.md)。
- **独立 CPU 仿真库（`qasmkit-sim`）**：零第三方依赖、`#![forbid(unsafe_code)]`，支持单/双精度态向量演化、Pauli 期望值与批量求值、静态/动态测量采样、大宽度 Clifford 稳定子采样、原地参数扫描及显式资源预算。详见 [仿真指南](docs/sim.md)。
- **工具链友好**：提供 1-based `LineCol`、LSP 0-based `Utf16Position` 与 `plain` / `rich` / `terminal` 三档类 `rustc` 诊断渲染器；公开类型为值语义，便于后续桥接 PyO3 / WASM / C ABI。

## 快速示例

```rust
use qasmkit::common::RenderOptions;
use qasmkit::qasm2::{self, Argument, Expr, ExpandedOp, ProgramBuilder};

// 1) 一步完成 OpenQASM 2 解析、内置 qelib1.inc 展开与语义校验
let src = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

let out = qasm2::analyze("bell.qasm", src);
let verified = out
    .verified()
    .unwrap_or_else(|| panic!("{}", out.render_diagnostics_with(&RenderOptions::rich())));

assert_eq!(verified.total_qubits(), 2);
let measure = verified.collect_expanded(&verified.operations()[2], 1_000).unwrap();
assert_eq!(measure.ops.len(), 2);
assert!(matches!(measure.ops[0], ExpandedOp::Measure { .. }));

// 2) 用代码构造电路并导出标准 OpenQASM 2.0
let mut b = ProgramBuilder::new();
b.include("qelib1.inc")
    .qreg("q", 2)
    .call("h", vec![], vec![Argument::indexed("q", 0)])
    .call("rz", vec![Expr::div(Expr::pi_lit(), Expr::int(2))], vec![Argument::indexed("q", 0)])
    .call("cx", vec![], vec![Argument::indexed("q", 0), Argument::indexed("q", 1)]);

let qasm = qasm2::emit(&b.build()).unwrap();
assert!(qasm.starts_with("OPENQASM 2.0;\n"));
```

## Workspace 模块

| Crate | 状态 | 职责 |
| :--- | :---: | :--- |
| `qasmkit` | 就绪 | 统一门面库，对外 re-export `common`、`ir`、`qasm2`、`qasm3` |
| `qasmkit-common` | 就绪 | `Span` / `SourceMap`（含 UTF-16）/ `Diagnostic` & 渲染器 / `IncludeResolver` / `Version` |
| `qasmkit-ir` | 就绪 | 语言无关的电路表示、构造、校验、分析与变换，仅依赖 `qasmkit-common` |
| `qasmkit-sim` | 就绪 | 独立的纯 Rust CPU 仿真库（态向量、期望值、静态/动态采样、Clifford 稳定子采样与参数扫描），仅依赖 `qasmkit-common` 和 `qasmkit-ir`，不由根库重导出 |
| `qasmkit-qasm2` | 就绪 | OpenQASM 2 词法、语法、`include` 展开、内嵌 `qelib1.inc`、语义分析、Builder、严格 2.0 源码生成及 IR 双向转换，直接依赖 `qasmkit-common` 和 `qasmkit-ir` |
| `qasmkit-qasm3` | 规划中 | 独立的 OpenQASM 3.x 前端 |
| `qasmkit-cli` | 源码安装 | 独立可执行文件 `qasmkit`，支持检查、统计、采样、规范化、展开和分解 |

## 文档

- **外部开发者指南**：从 [docs/README.md](docs/README.md) 或 [快速上手](docs/getting-started.md) 开始阅读。
- **IR 与 CPU 仿真**：详见 [IR 中间表示](docs/ir.md) 与 [仿真指南](docs/sim.md)。
- **Rust API 文档（Rustdoc）**：运行 `cargo doc --workspace --no-deps --open` 查看完整 API 与可执行 doctest。

## 开发验证

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
cargo doc --workspace --no-deps
```

## 参考项目

- [github.com/openqasm/openqasm](https://github.com/openqasm/openqasm)
- [github.com/microsoft/qdk](https://github.com/microsoft/qdk) · [qdk_openqasm](https://github.com/microsoft/qdk/blob/main/source/qdk_openqasm/README.md)

## 许可证

项目采用 Apache-2.0 许可证，详见 [LICENSE](LICENSE)。
