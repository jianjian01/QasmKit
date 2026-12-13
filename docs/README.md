# QasmKit 文档

欢迎使用 **QasmKit** —— 一个以 Rust 为核心、零第三方依赖、无文件系统强耦合的 OpenQASM 前端库，面向**量子 SDK、模拟器、编译器、Linter 与 IDE/LSP 工具**。

> **API 详细签名**：本目录侧重上手教程、场景指南、配置对照与规范边界；逐类型、逐方法的完整 API 参考请运行 `cargo doc --workspace --no-deps --open` 查看 Rustdoc。

---

独立的 [CLI](./cli.md) 可从源码安装，Unix 构建使用 `rustix` 处理文件访问。

## 按你的目标选文档

| 你想做什么 | 推荐阅读路径 |
| :--- | :--- |
| **在终端或 CI 中处理 OpenQASM 2.0** | [命令行指南](./cli.md) · 安装、六个命令、JSON v1 和退出码 |
| **5 分钟跑通 QasmKit**（读电路、拼电路、导出 QASM） | [快速上手](./getting-started.md) |
| **理解整体架构与设计承诺**（流水线、严格/宽松、安全边界） | [核心概念](./concepts.md) |
| **把 OpenQASM 2 接入模拟器或编译器** | [读取与分析电路](./qasm2/analyzing-circuits.md) → [规范兼容性与差异](./qasm2/compatibility.md) |
| **构造、校验、内联 IR 并统计电路** | [IR 中间表示](./ir.md) |
| **运行理想电路仿真、采样与计算期望值** | [仿真指南](./sim.md) |
| **转换 OpenQASM 2 与 IR，处理相位与标准门识别** | [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md) |
| **处理 `include` 与 `qelib1.inc` 标准门库** | [Include 机制与标准库](./qasm2/includes-and-stdlib.md) |
| **用代码构造电路或清洗不规范 QASM** | [程序构造与规范代码生成](./qasm2/building-and-emitting.md) |
| **开发 Linter、格式化工具或 IDE / LSP 插件** | [诊断渲染与工具链集成](./qasm2/diagnostics-and-tooling.md) |
| **查配置默认值 / 诊断码 / `EmitError`** | [配置项速查表](./qasm2/options-reference.md) · [诊断码与错误速查表](./qasm2/diagnostics-reference.md) |

---

## 文档目录

### 入门与总览

- [快速上手](./getting-started.md) — 引入依赖与 3 个最常用场景的完整可运行示例。
- [核心概念](./concepts.md) — crate 边界、五阶段前端流水线、`strict` 与 `relaxed` 预设、验证凭证与资源预算。

### IR 指南（`qasmkit::ir`）

- [IR 中间表示](./ir.md) — 三层程序类型、扁平 ID、门与相位、表达式、校验、能力分级、内联、基集分解和统计。

### 电路仿真（独立 crate `qasmkit-sim`）

- [仿真指南](./sim.md) — 从已验证的 IR 编译执行计划，选择态向量或稳定子采样，检查资源预算。

### OpenQASM 2 指南（`qasmkit::qasm2`）

- [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md) — 完整往返、U 约定、相位损失、可信 `qelib1` 识别、条件/屏障回折与转换错误。
- [读取与分析电路](./qasm2/analyzing-circuits.md) — `analyze`、`VerifiedProgram`、寄存器/门查询、条件广播展开（`iter_expanded` / `collect_expanded`）与零分配 `barrier` 遍历。
- [Include 机制与标准库](./qasm2/includes-and-stdlib.md) — 内置 `qelib1.inc`（论文原版 23 门 vs Qiskit Legacy 42 门）、`MemoryIncludeResolver`、自定义磁盘解析器、循环检测与去重。
- [程序构造与规范代码生成](./qasm2/building-and-emitting.md) — `ProgramBuilder` / `GateBodyBuilder`、宽松输入归一化到严格 2.0、`CustomBuiltinEmit` 与输出大小保护。
- [诊断渲染与工具链集成](./qasm2/diagnostics-and-tooling.md) — `plain` / `rich` / `terminal` 渲染器、单阶段错误恢复、`SourceMap` / `Utf16Position` 与词法校验辅助函数。

### OpenQASM 2 参考手册

- [配置项速查表](./qasm2/options-reference.md) — 前端、生成、IR 转换与诊断渲染选项的默认值和预设对照。
- [诊断码与错误速查表](./qasm2/diagnostics-reference.md) — 50 个 `Q2...` 前端诊断码、13 种 `EmitError`，以及 IR 转换错误与相位警告。
- [规范兼容性与差异](./qasm2/compatibility.md) — OpenQASM 2.0 规范边界、与 Qiskit / QDK 的显式行为差异以及防耗尽预算机制。

---

## 当前支持状态

- **`qasmkit::common`（共享原语）**：已就绪（源码定位、诊断与渲染、`include` 抽象、版本原语、任意宽无符号整数）。
- **`qasmkit::ir`**：已就绪（电路构造、校验、能力分级、门内联、基集分解与逻辑深度统计）。
- **`qasmkit-sim`（独立 CPU 仿真库）**：已就绪（单/双精度态向量演化、Pauli 期望值与批量求值、静态/动态采样、Clifford 稳定子采样、参数扫描与显式资源预算；不由根门面重导出）。
- **`qasmkit::qasm2`（OpenQASM 2 前端）**：已就绪（词法、语法、展开、内嵌 `qelib1.inc`、语义分析、广播模型、Builder 与严格 2.0 代码生成）。通过 [`to_ir` 与 `from_ir`](./concepts.md#ir-与双向转换) 在 OpenQASM 2 与 IR 之间转换。
- **`qasmkit::qasm3`（OpenQASM 3 前端）**：规划中，将独立实现并与 `qasm2` 保持解耦。
