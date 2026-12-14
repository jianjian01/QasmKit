# OpenQASM 2.0 规范兼容性与行为差异

本页说明 QasmKit 在 OpenQASM 2.0 规范边界上的明确设计决定，以及与 **Qiskit (`qiskit.qasm2`)** 和 **Microsoft QDK** 等常见生态实现的关键差异，方便你迁移现有电路或评估兼容性。

---

## 1. 严格模式基准

`ParseOptions::strict()` / `AnalyzeOptions::strict()` 以 OpenQASM 2.0 原论文（Cross et al., *Open Quantum Assembly Language*, [arXiv:1707.03429](https://arxiv.org/pdf/1707.03429)）Appendix A 文法及正文定义的 `include` 语句为基准：

- 标识符严格遵循 `[a-z][A-Za-z0-9_]*`（排除保留关键字；内置仅 `U`、`CX`、`OPENQASM` 大写；`id` 不是关键字，`exp` 是关键字）。
- 幂运算符是右结合的 `^`，优先级高于一元负号（例如 `-2^2 == -(2^2)`、`2^3^2 == 2^(3^2)`、`2^-3^2 == 2^(-(3^2))`）。`**` 会直接报错 `Q2P013`（不会把 `^` 当按位异或）。
- 仅支持 `//` 行注释；块注释 `/* ... */` 报错 `Q2L007`。
- 字符串路径按原始 UTF-8 扫描，不做反斜杠转义；空路径与含 `\0` 路径在 `include` 解析层统一拒收（`Q2I001`）。
- 换行符统一支持 LF (`\n`)、CRLF (`\r\n`) 和裸 CR (`\r`)（包括行注释边界与行列计算）。
- 版本头按原文分段严格解析，拒绝 `OPENQASM 2.0e0;`、`OPENQASM 2.;`、`OPENQASM .0;`、`OPENQASM 02.0;` 与溢出整数（接受 `2.0`、`2.00`，宽松模式接受 `2`）。

---

## 2. `qelib1.inc` 门集与 `U` 相位约定

QasmKit 内置两套权威上游 `qelib1.inc` 预设，避免外部用户混淆门集合和相位：

1. **`Qelib1::Spec`（默认，23 门）**：逐字取自 arXiv:1707.03429 §3.1，包含 `u3`、`u2`、`u1`、`cx`、`id`、`x`、`y`、`z`、`h`、`s`、`sdg`、`t`、`tdg`、`rx`、`ry`、`rz`、`cz`、`cy`、`ch`、`ccx`、`crz`、`cu1`、`cu3`。
   - 不包含 `swap`、`cswap`、`p`、`sx` 等后续 Qiskit 扩展门。
   - `cu3` 保留论文 5 门分解（匹配论文 Eq. (2) 的 $SU(2)$ `U` 矩阵约定）。
2. **`Qelib1::QiskitLegacy`（42 门）**：取自 Qiskit 传统 `qelib1.inc`，额外包含 `u0`、`u`、`p`、`sx`、`sxdg`、`swap`、`cswap`、`crx`、`cry`、`cp`、`csx`、`cu`、`rxx`、`rzz`、`rccx`、`rc3x`、`c3x`、`c3sqrtx`、`c4x`。
   - `cu3` 带前置 `u1((lambda+phi)/2) c;`（匹配 Qiskit 实首元 `U` 矩阵约定）。

> **迁移 Qiskit 电路时**：只需在 `AnalyzeOptions` 中添加 `.with_qelib1(Qelib1::QiskitLegacy)` 即可直接支持全部 42 个传统门。
>
> 转换为 IR 时，`ToIrOptions::u_convention` 与 `FromIrOptions::u_convention` 必须选择同一约定。可信库识别还会按实际上游定义保留相位修正，详见 [QASM 2 与 IR 双向转换](./ir-conversion.md)。

---

## 3. 与 Qiskit / QDK 的关键行为差异对照

| 场景 | QasmKit 行为 | 常见上游实现差异说明 |
| :--- | :--- | :--- |
| **`if (c == 0) measure q -> c;`** | **保留单一外层条件**（`ExpandedGroup.condition` 挂在整组测量外层），符合论文中 `if` 作用于整条 `qop` 的语义 | 部分旧版实现会拆成多条独立 `if (c == 0) measure q[i] -> c[i];`，若 `q[0]` 测出 `1` 会导致后续测量被跳过 |
| **空 `barrier;`**（宽松模式） | 顶层与 `gate` 体内均支持；顶层仅覆盖**该语句之前已声明**的 `qreg`（不涵盖后声明的寄存器），与 Qiskit 一致；内部以 $O(1)$ 前缀表示 | 论文严格文法要求非空参数列表（`strict()` 报错 `Q2P008`） |
| **门形参遮蔽全局门**（如 `gate t` 后定义 `gate cu3(...) c, t`） | `relaxed()` 与 `strict()` 均默认允许（`allow_gate_param_shadowing = true`），以保证论文原版 `qelib1.inc` 可零错误通过严格分析；同时门体内调用位置先查全局门、参数与操作数查局部形参 | 若作为 Linter 需要禁止遮蔽，可手动设为 `false` 启用 `Q2S009` |
| **数字紧贴标识符**（如 `qreg q[2a];`） | 词法层拆分为 `Integer` + `Ident`，**语法层**在标识符处精确报错 `Q2P009` 拒绝整句 | Qiskit 在词法层直接报错；两者最终都会拒绝非法语句，只是诊断阶段不同 |
| **`include` 查找顺序** | `MemoryIncludeResolver` 优先相对请求者父目录查找，裸相对路径未命中再回退根表（接近 QDK）；显式 `./`、`../` 不跨目录回退 | 原论文写的是相对当前工作目录，Qiskit 按搜索路径列表查找；QasmKit 将查找策略解耦在 `IncludeResolver` 中，宿主可自由定制 |
| **裸 `\r` 换行** | 词法行注释与 `SourceFile` 统一将 `\r` 视为换行符，避免 `// note\rqreg q[1];` 静默吞掉后续语句 | 部分旧版工具只认 `\n` 而吞掉 `\r` 后的语句 |
| **UTF-8 BOM (`\u{FEFF}`)** | 不静默剥离，报 `Q2L008` 并附可操作提示 | 如需兼容带 BOM 的文本文件，调用方可在传入前 `src.strip_prefix('\u{FEFF}')` |
| **门体内常量表达式求值** | 延迟到下游调用 `GateExpr::evaluate(&args)` 时求值，语义阶段不提前求值未调用门体 | 顶层操作角度在语义阶段即完成有限性检查（`Q2S019`） |

---

## 4. `emit_resolved` 重分析时的选项对齐

在[输出大小与表达式预算](./building-and-emitting.md#3-严格输出契约与最小括号化)内，`emit_resolved` 成功生成的源码可以通过严格语法解析。严格分析还会检查寄存器宽度等语义规则。例如，默认分析允许零长度寄存器，导出时会保留这个宽度。

```rust
use qasmkit::common::NoopIncludeResolver;
use qasmkit::qasm2::{self, AnalyzeOptions, EmitOptions, ParseOptions};

let input = qasm2::analyze("input.qasm", "qreg q[0];");
let text = qasm2::emit_resolved(input.verified().unwrap(), &EmitOptions::default()).unwrap();
assert!(!qasm2::parse_with_options(&text, &ParseOptions::strict()).has_errors());

let mut opts = AnalyzeOptions::strict();
let out = qasm2::analyze_with_options("output.qasm", &text, &NoopIncludeResolver, &opts);
assert!(out.verified().is_none());
assert!(out.diagnostics().iter().any(|d| d.code.as_deref() == Some("Q2S006")));

opts.semantic.allow_zero_length_register = true;
let out = qasm2::analyze_with_options("output.qasm", &text, &NoopIncludeResolver, &opts);
assert!(out.verified().is_some());
```

重分析时，按目标环境检查以下语义选项。

1. **零长度寄存器**：若原程序含 `qreg q[0];`，重分析时 `allow_zero_length_register` 需为 `true`。
2. **自定义内建门**：在 `CustomBuiltinEmit::Omit` 模式下，重分析时需传入相同的 `SemanticOptions::custom_gates`（使用 `CustomBuiltinEmit::EmitOpaque` 则自包含，无需再传）。
3. **三项策略开关**：若原程序因放宽 `duplicate_barrier_qubit`、`impossible_if_condition` 或 `non_finite_expr` 而通过验证，重分析时也需保持对应策略不更严。
4. **门形参遮蔽**：`allow_gate_param_shadowing` 默认允许形参与先前声明的全局门同名。关闭后，`qelib1.inc` 中 `cu3` 的形参 `t` 会遮蔽门 `t`，触发 `Q2S009`。

---

## 5. 资源预算与平台边界

- **寄存器宽度与下标**：当前语义层使用宿主 `usize` 表示寄存器宽度与下标；超宽寄存器（超过 `usize::MAX`）触发 `Q2S005` / `Q2S007`。在 32 位目标（含 `wasm32`）上超过 `u32::MAX` 的寄存器宽度会被拒绝。
- **单文件上限**：`SourceMap` 与词法器限制单文件不超过 `u32::MAX` 字节（4 GiB 减 1 字节），超限返回 `SourceTooLargeError` / `Q2L009`。
- **递归深度说明**：`Expr`、`ResolvedConstExpr`、`GateExpr` 的 `Drop` 以及 `emit` 均为迭代实现；解析、`Clone`、`PartialEq` 与语义表达式遍历仍受 `ParseOptions::max_expr_depth`（默认 `256`）保护。面对不可信输入请保持合理的深度上限。

---

## 相关文档

- 查看完整开关矩阵：[配置项速查表](./options-reference.md)
- 查看 `qelib1.inc` 切换方法：[Include 机制与标准库](./includes-and-stdlib.md)
- 返回文档总索引：[QasmKit 文档](../README.md)
