# 核心概念

本页介绍 QasmKit 的整体架构与关键设计承诺，帮助你理解为什么 API 会按当前方式分层，以及在生产环境中应该如何选用各阶段入口。

---

## 1. Workspace 结构与版本解耦

QasmKit 由门面库和 3 个独立子 crate 组成：

```text
qasmkit（统一门面 re-export）
├── qasmkit-common   # 跨版本共享原语：Span / SourceMap / Diagnostic / IncludeResolver / Version
├── qasmkit-qasm2    # 独立 OpenQASM 2 前端（仅依赖 qasmkit-common）
└── qasmkit-qasm3    # 独立 OpenQASM 3 前端（规划中，仅依赖 qasmkit-common）
```

**为什么 OpenQASM 2 与 OpenQASM 3 不共用一套前端？**

OpenQASM 3 并不是 OpenQASM 2.0 的严格超集（例如 `^` 在 2.0 中是幂运算符，在 3.x 中是按位异或；标识符规则、经典类型、作用域与注释语义均存在根本差异）。强制共用 Lexer/Parser/AST 往往导致互相妥协。QasmKit 将两者彻底隔离，仅在 `qasmkit-common` 中共享版本无关的基础设施。

---

## 2. OpenQASM 2 的五阶段流水线

`qasmkit::qasm2` 将前端拆分为清晰、可独立调用的五个阶段：

```text
源码 (&str)
  │
  ▼  1. Lex        qasm2::lex*          → Token 流 + 旁路 Comment + 词法诊断 (Q2L*)
  ▼  2. Parse      qasm2::parse*        → 拥有所有权的 Program AST + 语法诊断 (Q2P*)
  ▼  3. Expand     qasm2::expand        → 展开 include + IncludeEdge + 展开诊断 (Q2I*)
  ▼  4. Analyze    qasm2::analyze_program → ResolvedProgram / VerifiedProgram + 语义诊断 (Q2S*)
  ▼  5. Emit       qasm2::emit*         → 规范化的严格 OpenQASM 2.0 源码文本
```

- **大多数业务直接用一站式入口**：`qasm2::analyze` 或 `qasm2::analyze_with_options`，自动串起第 1–4 阶段并合并所有文件、注释与诊断。
- **IDE / LSP / 格式化器用单阶段入口**：直接调用 `lex*` 或 `parse*`，无需展开 `include`，在输入残缺时仍能获得部分 AST 与精确源码位置。

---

## 3. 核心工程承诺

### 无 `panic!` 解析与错误恢复
面向任意非法、截断或恶意构造的 UTF-8 输入，库代码不会触发 `panic!`。词法与语法阶段遇到错误后会收集结构化 `Diagnostic`，插入 `Error` 占位节点并尽量恢复后续合法语句，确保编辑器与批量校验场景一次能报告尽可能多的问题。

### 无文件系统强耦合
前端本身从不调用 `std::fs`。所有 `include` 请求都通过 `common::IncludeResolver` 抽象注入，内置的 `qelib1.inc` 也在编译期直接嵌入库中。因此你可以零修改地将 QasmKit 编译到 WASM、浏览器、Python 扩展或无磁盘沙箱中。

### 跨语言（FFI）友好的值语义
所有公开 AST（`Program`）、语义模型（`ResolvedProgram` / `VerifiedProgram`）、诊断（`Diagnostic`）与配置类型（`*Options`）均拥有自己的数据，不外泄复杂生命周期，便于后续桥接到 PyO3、WASM 或 C ABI。

### 显式防资源耗尽预算
面对不可信外部输入，QasmKit 在每个可能放大的环节都设置了显式上限：
- **单文件大小**：不超过 `u32::MAX` 字节（`Q2L009` / `SourceTooLargeError`）。
- **表达式树**：`max_expr_depth`（默认 `256`）与 `max_expr_nodes`（默认 `4_096`，触发 `Q2P014`）；AST 与语义表达式的 `Drop` 及 `emit` 均为显式栈迭代实现，防止深树爆栈。
- **`include` 展开**：最大嵌套深度（默认 `64`）、最大展开文件数（默认 `256`）、最大展开语句权重（默认 `100_000`），配合迭代展开栈，防止循环与菱形依赖炸弹。
- **宽寄存器广播与空 `barrier;`** ：空 `barrier;` 以 $O(1)$ 前缀紧凑存储；`collect_expanded(op, max_ops)` 与 `iter_barrier_qubits` 防止宽寄存器触发 OOM。
- **源码输出**：`EmitOptions::max_output_bytes`（默认 `64 MiB`）配合可失败预分配，防止大量空 `barrier;` 导出时平方级内存放大。

---

## 4. `relaxed`（默认）与 `strict` 预设

所有解析与分析选项都提供两个内置预设，并且支持用 `with_*` 逐项微调：

- **`relaxed()`（`Default` 默认值）**：实用宽松预设，兼容工程中常见的 OpenQASM 2 写法（如省略 `OPENQASM 2.0;`、写 `OPENQASM 2;`、`1e-5`、一元 `+`、尾随逗号、单引号 `include`、空 `;`、空 `barrier;`、零长度寄存器等）。
- **`strict()`**：遵循 OpenQASM 2.0 原论文（arXiv:1707.03429 Appendix A 及正文 `include`）的严格规范。

无论你用哪种宽松写法输入，只要通过校验，调用 `emit_program` 或 `emit_resolved` 都会**自动规范化为严格 OpenQASM 2.0**。完整差异见 [配置项速查表](./qasm2/options-reference.md) 与 [规范兼容性与差异](./qasm2/compatibility.md)。

---

## 5. `ResolvedProgram` 与 `VerifiedProgram`

语义分析结果区分两个类型，用于表达“是否可安全交给下游执行/编译”：

- **`ResolvedProgram`**：包含解析出的寄存器、门定义、操作列表与紧凑句柄。当源码中存在错误时，可以通过 `output.partial_program()` 访问不完整的 `ResolvedProgram`（非常适合 IDE 补全、跳转和 Linter）。
- **`VerifiedProgram`**：不可外部伪造的**验证凭证**（proof token），只有在**零 `Severity::Error` 且零被跳过的错误节点**时才会签发（通过 `output.verified()` 或 `output.into_parts()` 取得）。它实现了 `Deref<Target = ResolvedProgram>` 和 `AsRef<ResolvedProgram>`，只读使用与 `ResolvedProgram` 一样方便；同时 `emit_resolved` 等强契约入口要求显式传入 `&VerifiedProgram`。

> **注意**：一站式 `analyze` / `analyze_with_options` 签发的 `VerifiedProgram` 覆盖**词法、语法、展开、语义全部四阶段**；如果你手动分步调用 `parse` → `expand` → `analyze_program`，则必须自行先检查前序步骤的 `has_errors()`，再信任 `analyze_program` 返回的 `VerifiedProgram`。

---

## 相关文档

- 立即跑通示例：[快速上手](./getting-started.md)
- 深入了解语义模型与广播：[读取与分析电路](./qasm2/analyzing-circuits.md)
- 查看全部选项预设：[配置项速查表](./qasm2/options-reference.md)
