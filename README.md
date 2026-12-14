# QasmKit

QasmKit 提供 OpenQASM 2.0、3.0 和 3.1 前端，以及共享的电路中间表示（IR）。你可以把它接入量子 SDK 或编译器，也可以用它为编辑器提供语法、符号和诊断信息。仓库同时提供命令行工具、Python 绑定和独立的 CPU 仿真库。

## 开始使用

| 如果你想…… | 从这里开始 |
| --- | --- |
| 在终端或 CI 里检查、转换或采样 | [命令行指南](docs/cli.md) |
| 在 Rust 项目里解析、构建或运行电路 | [Rust 快速上手](docs/getting-started.md) |
| 在 Python 中处理源码、检查符号或采样 | [Python 教程](docs/python.md) |

使用 Rust 1.91 或更新版本，在仓库根目录运行下面的命令即可安装 CLI。

```sh
cargo install --locked --path crates/cli
qasmkit --help
```

## 选择处理阶段

| 阶段 | OpenQASM 2.0 | OpenQASM 3.0 / 3.1 |
| --- | --- | --- |
| 解析与语义分析 | 可单独解析，也可展开 `include` 后校验。默认接受部分常见扩展，可切换到严格预设 | 可单独解析，也可展开 `include` 后检查类型、控制流、子程序和时序。校准体作为不透明文本保留 |
| 源码生成 | `emit` 根据 AST 生成规范化语法，`emit_resolved` 可展开自定义包含文件。严格语义检查需另行运行 | `emit` 从 AST 生成源码，`emit_resolved` 可使用分析结果展开包含文件 |
| IR 导入与导出 | 支持电路转换。导回 QASM 2 时需检查门的表示方式和全局相位 | 支持可执行电路子集，包括受限的测量反馈 `if`。循环、时序和校准等构造超出转换范围 |
| CPU 仿真 | 将成功转换且满足后端要求的 IR 交给 `qasmkit-sim` | 同一执行入口。默认转换还要求能证明量子位和经典位已按需初始化 |

两套前端独立实现，通过 `IncludeResolver` 读取自定义包含文件。内置的 `qelib1.inc` 和 `stdgates.inc` 随库提供。工具可以使用错误恢复结果继续展示源码结构，或者等分析通过后再做转换。

查语言细节时，请从对应版本的兼容性说明进入。具体可导入、可导出的构造见各自的 IR 转换指南。

- **OpenQASM 2.0**　[规范兼容性](docs/qasm2/compatibility.md) · [IR 双向转换](docs/qasm2/ir-conversion.md)
- **OpenQASM 3.0 / 3.1**　[规范兼容性](docs/qasm3/compatibility.md) · [IR 双向转换](docs/qasm3/ir-conversion.md)

## Workspace

| Crate | 职责 |
| --- | --- |
| `qasmkit` | Rust 门面库，导出 `common`、`ir`、`qasm2` 和 `qasm3` |
| `qasmkit-common` | 源码位置、诊断、UTF-16 行列映射和 `include` 抽象 |
| `qasmkit-qasm2` / `qasmkit-qasm3` | 各自方言的解析、分析、源码生成和 IR 转换 |
| `qasmkit-ir` | 语言无关的电路构造、校验、内联、基集分解和统计 |
| `qasmkit-sim` | 独立 Rust 依赖，提供态向量、Pauli 期望值、静态与动态采样、Clifford 稳定子采样及参数扫描 |
| `qasmkit-cli` | 构建 `qasmkit` 可执行文件 |
| `qasmkit-python` | PyO3 绑定，构建 Python 的 `qasmkit` 包 |

Rust 核心库只依赖标准库和工作区内的 crate。Unix 上的 CLI 通过 `rustix` 访问文件。Python 绑定通过 PyO3 接入核心库。

完整指南见[文档索引](docs/README.md)。在本地运行 `cargo doc --workspace --no-deps --open` 可查 Rust API。

## 开发验证

```sh
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets
cargo fmt --all -- --check
cargo doc --locked --workspace --no-deps
python3 scripts/verify-doc-examples.py
```

Python wheel 的构建与安装验证见 [Python 教程](docs/python.md)。参与项目开发时，先阅读 [AGENTS.md](AGENTS.md)。

## 参考项目

- [OpenQASM](https://github.com/openqasm/openqasm)
- [Microsoft QDK](https://github.com/microsoft/qdk) · [qdk_openqasm](https://github.com/microsoft/qdk/blob/main/source/qdk_openqasm/README.md)

## 许可证

项目采用 Apache-2.0 许可证，详见 [LICENSE](LICENSE)。
