# 程序构造与规范代码生成

本指南介绍如何用 `qasmkit::qasm3::ProgramBuilder` 以代码方式构造 OpenQASM 3 AST，以及如何用 `emit` / `emit_program` / `emit_program_with_options` / `emit_resolved` 输出通过语法自检的规范 OpenQASM 3 源码。

---

## 1. 使用 `ProgramBuilder` 构造程序

`ProgramBuilder` 是有预算约束的单文件 AST 构造器（默认目标版本 `3.0`，默认继承 `ParseOptions::default()` 的 `max_nodes = 125_000` 与 `max_depth = 48`）。可失败的构造方法返回 `Result<_, EmitError>`。

```rust
use qasmkit::common::Version;
use qasmkit::qasm3::{self, ProgramBuilder};

let mut b = ProgramBuilder::with_version(Version::new(3, 0));
b.include("stdgates.inc")?;
b.qubit_reg("q", 2)?;
b.bit_reg("c", 2, None)?;

let q = b.ident("q")?;
let c = b.ident("c")?;
b.reset(q)?;

let i0 = b.int(0)?;
let i1 = b.int(1)?;
let q0 = b.index_single(q, i0)?;
let q1 = b.index_single(q, i1)?;

b.gate_call("h", vec![], vec![], vec![q0])?;
b.gate_call("cx", vec![], vec![], vec![q0, q1])?;
let meas = b.measure_expr(q)?;
b.assign(c, "=", meas)?;

let program = b.build()?;
let source = qasm3::emit(&program)?;
assert!(source.starts_with("OPENQASM 3.0;\n"));
# Ok::<(), qasmkit::qasm3::EmitError>(())
```

### 常用构造方法概览

- **构造器初始化**：`ProgramBuilder::new()`（3.0）、`ProgramBuilder::with_version(Version)`、`ProgramBuilder::with_options(ParseOptions)`。
- **表达式构造**：`ident`、`int(i128)`、`float(f64)`（拒绝 `NaN`/`±inf`）、`bit_string`、`bool_lit`、`hardware(u64)`、`duration`、`durationof`、`unary`、`binary`、`cast`、`call_expr`、`measure_expr`、`index`、`index_single`。
- **语句与块构造**：`include`、`declare`、`qubit`、`qubit_reg`、`bit_reg`、`alias`、`reset`、`barrier`、`measure`、`assign`、`gate_call`、`gate_def`、`def_stmt`、`extern_stmt`、`return_stmt`、`if_stmt`、`delay`、`box_stmt`、`pragma`、`defcalgrammar`、`cal`、`build_block`。
- **类型辅助**：`ProgramBuilder::name(...)`、`ProgramBuilder::simple_type(keyword, width)`。

> **安全边界**：`ProgramBuilder` 检查表达式索引是否越界，并限制块嵌套深度和节点数。不同构造器可能分配相同的索引，调用方应避免混用 `ExprId`。`build()` 会校验所有块已闭合且版本为 `3.0` 或 `3.1`。

---

## 2. 导出路径：`emit_program*` vs `emit_resolved`

`qasm3` 提供两类导出入口：

| 入口 | 输入 | 说明 |
| :--- | :--- | :--- |
| `emit` / `emit_program` | `&Program` | 使用默认 `EmitOptions` 导出单个 AST（不展开 `include`） |
| `emit_program_with_options` | `&Program, &EmitOptions` | 按自定义字节预算导出单个 AST |
| `emit_resolved` | `&VerifiedProgram, &EmitOptions` | 从已验证的分析结果导出；默认仅输出根文件（保留 `include`），可通过 `inline_includes` 展开用户头文件 |

### `EmitOptions` 控制 `include` 内联与字节预算

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm3::{self, AnalyzeOptions, EmitOptions};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("helpers.inc", "gate flip a { x a; }\n");

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
include "helpers.inc";
qubit q;
flip q;
"#;

let out = qasm3::analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::default());
let verified = out.verified().unwrap();

let opts = EmitOptions {
    inline_includes: true,
    preserve_stdlib_include: true,
    ..EmitOptions::default()
};
let flattened = qasm3::emit_resolved(verified, &opts).unwrap();
assert!(flattened.contains("include \"stdgates.inc\";"));
assert!(flattened.contains("gate flip a {"));
assert!(!flattened.contains("helpers.inc"));
```

`EmitOptions` 字段说明：

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- |
| `inline_includes` | `bool` | `false` | 仅对 `emit_resolved` 生效；`true` 时将用户 `include` 内联到单文件输出 |
| `preserve_stdlib_include` | `bool` | `true` | 在 `inline_includes == true` 且程序引用了内置 `stdgates.inc` 时保留 `include "stdgates.inc";`；设为 `false` 会返回 `EmitError`（内置标准库以数学模型实现，不支持展开为源码定义） |
| `max_bytes` | `usize` | `4 MiB` | 输出 UTF-8 字节上限（内部会与 `ParseOptions::default().max_bytes` 取较小值，即上限不超过 4 MiB） |

---

## 3. 规范化规则与输出自检契约

每次调用 `emit*` 返回 `Ok(text)` 前，都会执行以下严格保障：

1. **版本头规范化**：始终输出 `OPENQASM 3.0;\n` 或 `OPENQASM 3.1;\n`；拒绝其他版本号。
2. **统一排版与括号化**：
   - 使用 4 空格缩进，所有语句块统一带花括号 `{ ... }`。
   - 按 OpenQASM 3 运算符优先级（含右结合 `**`）自动插入必要括号。
3. **逐词法单元校验**：每个输出的标识符、字面量、硬件位、时长、运算符与校准体都会经 `lex_with_options` 复验，拒绝非法拼写、含换行符的 `pragma`/`@annotation`、不安全的 `include`/`defcalgrammar` 路径以及不平衡的校准块。
4. **防环与预算保护**：对语句/表达式遍历强制执行 `max_depth`（48）与 `max_nodes`（125,000）检查，防止手工构造的 AST 环或超深树。
5. **输出后重解析自检**：返回前自动对生成文本执行 `qasm3::parse(&text)`；若任何语法或解析器预算未通过，直接返回 `EmitError`（`"output violates syntax or parser limits"`）。

---

## 4. 处理 `EmitError`

`EmitError` 结构体包含公开字段 `span: Span`、`path: String` 与 `message: &'static str`，实现了 `Display`（格式为 `"{path}: {message}"`）与 `std::error::Error`，并提供便捷方法：

- `err.is_budget_error() -> bool`：判断是否因字节、节点或深度预算超限失败。

完整错误消息与触发条件清单见 [诊断码与错误速查表](./diagnostics-reference.md#十源码生成错误emiterror)。

---

## 相关文档

- 从 IR 直接导出 OpenQASM 3 源码：[QASM 3 与 IR 双向转换](./ir-conversion.md)
- 查看 `EmitOptions` 与 `ParseOptions` 默认值：[配置项速查表](./options-reference.md)
- 查看全部 `EmitError` 触发条件：[诊断码与错误速查表](./diagnostics-reference.md)
