# 核心概念

本页介绍 QasmKit 的整体架构与关键设计承诺，帮助你理解为什么 API 会按当前方式分层，以及在生产环境中应该如何选用各阶段入口。

---

## 1. Workspace 结构与版本解耦

Workspace 包含门面库、它重导出的四个子库和独立的 [CPU 仿真库](sim.md)。

```text
qasmkit（统一门面，重导出以下四个子库）
├── qasmkit-common   # 跨版本共享原语：Span / SourceMap / Diagnostic / IncludeResolver / Version / UnsignedInt
├── qasmkit-ir       # 版本无关的电路 IR（仅依赖 qasmkit-common）
├── qasmkit-qasm2    # OpenQASM 2 前端与 IR 转换（依赖 qasmkit-common 和 qasmkit-ir）
└── qasmkit-qasm3    # 独立 OpenQASM 3 前端（规划中，仅依赖 qasmkit-common）

qasmkit-sim          # 独立使用，依赖 qasmkit-common 和 qasmkit-ir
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
- **`include` 展开**：最大嵌套深度（默认 `64`）、最大展开文件数（默认 `256`）、最大展开语句权重（默认 `100_000`）。另限制指令尝试次数、累计解析字节数与保留诊断数，详见[配置项速查表](./qasm2/options-reference.md)。
- **条件位宽检查** 共享 `max_condition_bit_work` 预算，默认最多扫描 `4_000_000` 个十进制分组。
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
- 运行理想电路仿真与采样：[仿真指南](./sim.md)

## IR 与双向转换

详细指南见 [IR 中间表示](./ir.md) 和 [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md)。

接入已有电路时，可直接依赖 `qasmkit-ir`，通过 `IrBuilder` 构造电路，用 `build_verified` 得到不可变的 `VerifiedIr`。需要修改表结构时，用 `build` 获取 `IrProgram`，编辑后调用 `into_verified` 重新校验。下游可查询 `capabilities()` 和 `profile()` 判断执行需求。

OpenQASM 2 的转换入口位于 `qasmkit::qasm2`。直接依赖 `qasmkit-qasm2` 时，可用 `use qasmkit_qasm2 as qasm2;` 访问相同接口。`verified.to_ir(&options)` 与 `qasm2::to_ir(verified, &options)` 等价。下面的例子先统计复合门调用，再内联并检查逻辑层深，最后导出并重新分析。

```rust
use qasmkit::{ir, qasm2};

let src = "OPENQASM 2.0; gate pair a,b { U(pi/2,0,pi) a; CX a,b; } qreg q[2]; pair q[0],q[1];";
let parsed = qasm2::analyze("pair.qasm", src);
let verified = parsed.verified().unwrap();
let circuit = verified.to_ir(&qasm2::ToIrOptions::default()).unwrap();
assert_eq!(ir::analyze_stats(&circuit, &Default::default()).unwrap().total_ops, 1);

let flat = ir::inline_gates(&circuit, &Default::default()).unwrap();
let stats = ir::analyze_stats(&flat, &Default::default()).unwrap();
assert_eq!(stats.depth, ir::DepthEstimate::Exact(2));

let lifted = qasm2::from_ir(&flat, &qasm2::FromIrOptions::default()).unwrap();
let text = qasm2::emit(&lifted.into_program()).unwrap();
assert!(qasm2::analyze("flat.qasm", &text).verified().is_some());
```

`analyze_stats` 对每个可达块计数一次，分支两侧都会计入。遇到分支、动态角度或经典计算时，深度为 `DepthEstimate::Dynamic`。静态电路中的屏障同步相关量子位，不增加层数。统计、内联和转换各自限制工作量。统计预算包括稠密层数组初始化和从稀疏表复制的条目。

双向转换默认采用 `UGateConvention::Qiskit`。使用论文的 SU(2) 约定时，两端都应选择 `SpecSu2`。导入默认保留用户和库门定义，`StdlibRecognition::VerifiedQelib1` 只识别来源可信、定义及其依赖通过检查的内嵌库门。导出默认拒绝无法表示的全局相位。显式开启 `drop_uncontrolled_gphase` 时，应在取出程序前检查 `FromIrOutput::phase_losses`，丢失相位的门在受控调用时可能改变相对相位。

导入和导出的错误分别由 `ToIrError` 和 `FromIrError` 表示。两者都提供 `to_diagnostics()` 方法，并在资源超限时用 `ConversionLimitKind` 标明超限的预算。

整数表达式先按整数规则计算，再传给实数门形参。例如，IR 的两个有符号整数相除时，`1 / 2` 得到 `0`，导出到 OpenQASM 2 时保留这个结果。需要半角时可使用实数除数 `2.0`。有符号整数按 `i64` 检查，无符号常量的算术运算限于 `u128`。更宽的无符号字面量可直接比较、取绝对值或提升到有限实数，常量 `popcount` 最多支持 4096 位十进制数字。非法整数运算即使在允许非有限浮点常量时也会被拒绝。

内联必须保留动态实参的读取次数。若展开使一次经典读取被丢弃或重复，`inline_gates` 返回 `InlineError::UnsupportedArgument`。可保留原始复合门调用供下游求值。
