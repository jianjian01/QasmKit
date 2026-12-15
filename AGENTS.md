# AGENTS.md

QasmKit 为量子 SDK、编译器和开发工具提供 OpenQASM 2 与 OpenQASM 3 前端。Rust 核心由库组成，同一 workspace 还包含独立 CLI，以及 Python、WebAssembly 和 C / C++ 绑定。

## 动态多智能体协作

- 主会话和 `.codex/agents/` 下的六个角色统一使用 GPT-6.3 Astra。主会话直接完成简单任务，有独立子任务或需要独立复核时，请按需调用子智能体。子智能体不再分派。
- 按任务选择 `agent_type`。定位问题用 `explorer`，跨模块设计用 `architect`，实现用 `worker`，回归验证用 `tester`，独立审查用 `reviewer`，文档与示例用 `docs`。根据新发现增减角色，无需每次启动全部六个。
- 独立任务使用 `fork_turns="none"` 并行执行，在分派时写明目标、必要上下文、可写文件和验收条件。依赖前序结果的任务等交接后再启动。同一文件同时只允许一个写入者。所有角色遵守下方的确认要求。
- 主会话汇总证据，将失败或审查问题交回负责人修复，复验后再交付。并发受限时分批执行，无法调度时由主会话接手并说明。

## 验证命令

开发时先跑相关 crate 的测试，交付前运行全量检查。

- 用 `cargo test --locked -p <crate>` 测试单包。CLI、Python、WASM 和 C / C++ 绑定分别对应 `qasmkit-cli`、`qasmkit-python`、`qasmkit-wasm` 和 `qasmkit-c`。
- 用 `cargo test --locked --workspace`、`cargo clippy --locked --workspace --all-targets` 和 `cargo fmt --all -- --check` 做全量检查。
- 修改 Rust API 文档后运行 `cargo doc --locked --workspace --no-deps`。修改 README 或 `docs/` 的 Rust、CLI 示例后，在有 Bash 的环境中运行 `python3 scripts/verify-doc-examples.py`。
- 修改 Python 绑定、示例或打包内容时，按 [Python 教程的维护者验证](docs/python.md#维护者验证)构建并测试已安装的 wheel。
- 修改 WebAssembly 绑定或示例时，按 [WebAssembly 指南的维护者验证](docs/wasm.md#维护者验证)检查双目标构建、Node.js 测试、文档示例与 WASI Preview 2 组件。
- 修改 C / C++ 绑定、公开 FFI 签名或示例时，按 [C / C++ 教程的维护者验证](docs/c-cpp.md#维护者验证)校验头文件无漂移、运行 `--features test-hooks` 测试并通过 CMake / CTest 验证 C11 与 C++17。

## Workspace 边界

根目录 `src/lib.rs` 是对外门面库（facade crate），保留为 library，不要改为可执行程序或纯 virtual workspace。

- `qasmkit-common`：仅放 QASM 2 与 QASM 3 确定共享的基础原语（源码定位、诊断、版本表示、任意宽无符号整数、`include` 抽象）。**禁止**放入任一版本专属的 Token、AST、符号表或语义逻辑。
- `qasmkit-ir`：语言无关的中间表示、构造、校验、分析与变换。仅依赖 `qasmkit-common`，禁止依赖具体语言前端或仿真器。
- `qasmkit-sim`：独立的纯 Rust CPU 仿真库（态向量演化、Pauli 期望值、静态/动态采样与 Clifford 稳定子采样）。仅允许依赖 `qasmkit-common` 和 `qasmkit-ir`，禁止依赖具体语言前端；不由根 crate `qasmkit` 重导出（根 crate 仅可在 `[dev-dependencies]` 中用于跨 crate 集成测试）。
- `qasmkit-qasm2`：独立的 OpenQASM 2.0 前端，负责解析、语义分析、源码生成和与 IR 的双向转换。仅允许依赖 `qasmkit-common` 和 `qasmkit-ir`，禁止依赖 `qasmkit-qasm3` 或 `qasmkit-sim`。
- `qasmkit-qasm3`：独立的 OpenQASM 3.x 前端，负责本语言的前端处理和与 IR 的转换。仅允许依赖 `qasmkit-common` 和 `qasmkit-ir`，禁止依赖 `qasmkit-qasm2` 或 `qasmkit-sim`。
- `qasmkit`（根 crate）：统一导出核心子 crate（`common` / `ir` / `qasm2` / `qasm3`），承载跨语言工作流编排。具体语言的解析、语义、生成、IR 转换与仿真由相应子 crate 实现。
- `qasmkit-cli`（`crates/cli`）提供 `qasmkit` 可执行文件，负责命令行参数、文件输入输出和包含文件解析。Unix 文件访问使用 `rustix`。
- `qasmkit-python`（`bindings/python`）通过 PyO3 构建 Python 扩展，负责 Python API、数据转换和打包。
- `qasmkit-wasm`（`bindings/wasm`）通过 `wasm-bindgen` / `wit-bindgen` 构建 JS/TS 与 WASI Preview 2 绑定。
- `qasmkit-c`（`bindings/c`）提供 C11 稳定 ABI（`cdylib` / `staticlib`，头文件由 `cbindgen` 生成）与 Header-only C++17 封装，并附带 CMake / `pkg-config` 集成。
- CLI 与各语言绑定直接调用核心 crate 的解析、转换和仿真接口。
- 各 crate 显式声明直接使用的依赖，禁止通过 IR 转导公共基础设施来规避直接依赖。

## 关键设计约束

- **双版本解耦**：不要共用一套 Lexer / Parser / AST 硬兼容 QASM 2 与 3；改为在各自 crate 中独立实现，因为 OpenQASM 3 并非 2.0 的严格超集。
- **手写前端**：不要引入生成式解析器框架（如 `pest` / `lalrpop` / `antlr`）；改为手写 Lexer + 递归下降 / Pratt Parser，以保证错误恢复质量与精确源码位置。
- **无 panic 与显式资源预算**：面向任意非法 OpenQASM / IR 输入，不要在库代码中触发 `panic!`（避免无不变式保障的 `unwrap()` / `expect()`）；前端收集诊断信息并尽量继续恢复解析，IR 与仿真器在分配和执行前落实显式内存/工作量预算与可失败分配。核心库保持 `#![forbid(unsafe_code)]`；C ABI 绑定（`qasmkit-c`）的 `unsafe` 仅限于 FFI 边界，并通过 `catch_unwind` 阻止 panic 跨语言展开。
- **无磁盘强耦合**：不要在解析器、标准库加载或仿真器中直接硬编码 `std::fs` 读取；改为通过 `include` 解析抽象注入并内嵌标准库文件，以兼容 WASM 与无文件系统环境。
- **跨语言复用友好**：不要在公开 AST、诊断或配置类型中外泄复杂生命周期；改为使用清晰的所有权与值语义，便于后续接入 PyO3 / WASM / C ABI。
- **Workspace 依赖统一**：不要在子 crate 中硬编码 `version`、`edition` 或重复声明公共依赖；改为继承根 `Cargo.toml` 的 `[workspace.package]` 与 `[workspace.dependencies]`。

## 修改前先确认（Ask First）

- 新增任何第三方 crate 依赖（核心库默认仅使用 Rust `std`；如 `serde` 等可选能力后续经讨论通过 Cargo feature flag 接入）。
- 新增、删除、重命名 workspace crate，或调整根 crate 的公开导出结构。
- 修改 `README.md`、`LICENSE` 或本文件中的架构硬约束。

## 测试要求

- 新增或修改行为时按模块职责补充单元测试，不要为尚未实现的下游阶段提前造占位代码。
- 词法 / 语法 / 语义改动：同时覆盖合法用例与非法输入（验证错误恢复与诊断位置）。
- 源码生成改动：补充 `parse -> emit -> parse` 往返测试。
- 仿真与优化改动：验证与基线态向量/分布语义一致、固定种子可复现，并覆盖资源预算超限与非法输入边界。

## 维护约定

- 本文件保留稳定的跨 crate 约束。开发者使用说明从 [docs/README.md](docs/README.md) 进入，API 签名以 Rustdoc 和绑定 docstring 为准。公开行为有变更时，同步检查相关指南、示例与配置或诊断参考。
- `dev-docs/` 是 Git 忽略的本地设计笔记。可供团队和用户使用的当前说明写入 `docs/` 或相应 API 文档。
- 后续单个 crate 规范变复杂时，在对应目录下按需新增局部 `AGENTS.md`（如 `crates/qasm2/AGENTS.md`），保持根目录文件精简。
