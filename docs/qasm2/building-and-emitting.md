# 程序构造与规范代码生成

本指南介绍如何用 `ProgramBuilder` 以代码方式组装 OpenQASM 2 电路，以及如何用 `emit` / `emit_program` / `emit_resolved` 输出保证符合**严格 OpenQASM 2.0 语法**的源码文本。

---

## 1. 使用 `ProgramBuilder` 与 `GateBodyBuilder` 构造电路

`ProgramBuilder` 构造的是拥有所有权的 `Program` AST（自动携带 `OPENQASM 2.0;` 头，所有合成节点带 `Span::DUMMY`）：

```rust
use qasmkit::qasm2::{self, Argument, Expr, QOp, ProgramBuilder};

let mut b = ProgramBuilder::new();
b.include("qelib1.inc")
    .qreg("q", 2)
    .creg("c", 2)
    // 定义自定义门，门体通过 GateBodyBuilder 组装（仅开放门体合法指令）
    .gate("bell", &[], &["a", "b"], |body| {
        body.call("h", vec![], &["a"])
            .cx("a", "b");
    })
    // 调用带参数表达式的门
    .call(
        "rz",
        vec![Expr::div(Expr::pi_lit(), Expr::int(4))],
        vec![Argument::indexed("q", 0)],
    )
    .call("bell", vec![], vec![Argument::indexed("q", 0), Argument::indexed("q", 1)])
    .barrier(vec![Argument::reg("q")])
    .measure(Argument::reg("q"), Argument::reg("c"))
    // 经典条件语句（超过 u64::MAX 时可用 if_eq_raw）
    .if_eq("c", 3, QOp::call("x", vec![], vec![Argument::indexed("q", 0)]));

let program = b.build();
let qasm = qasm2::emit(&program).expect("valid strict OpenQASM 2.0");
println!("{qasm}");
```

### `Expr` 表达式构造辅助

- 字面量与常量：`Expr::int(u64)`、`Expr::int_raw(...)`、`Expr::real(f64) -> Option<Expr>`（拒绝 `NaN`/`±inf`，`-0.0` 归一化为 `0.0`，负数自动包一层一元负号）、`Expr::real_raw(...)`、`Expr::pi_lit()`、`Expr::ident(...)`。
- 运算符：`Expr::neg`、`Expr::add`、`Expr::sub`、`Expr::mul`、`Expr::div`、`Expr::pow`。
- 数学函数：`Expr::sin`、`Expr::cos`、`Expr::tan`、`Expr::exp`、`Expr::ln`、`Expr::sqrt`。

### 检查与拼装已有语句

- `ProgramBuilder` 提供 `from_statements(Vec<Stmt>)`、`len()`、`is_empty()`、`statements()`、`statements_mut()`、`barrier_all()`、`empty_stmt()`、`stmt(Stmt)` 和 `build_statements()`（用于构建不含版本头的 `include` 文件片段）。
- `GateBodyBuilder` 提供 `len()`、`is_empty()`、`ops()`、`ops_mut()`、`op(GateOp)` 和 `barrier_all()`。

> **避坑提示**：`ProgramBuilder` 是纯 AST 构造器，不做隐式校验。如果你写入了非法原始字段（如 `b.qreg("BadName", 1)` 或 `Expr::real_raw("NaN")`）并直接传给 `analyze_program`，它会返回 `verified() == None` 且不额外发语义诊断；需要拿到结构化字段报错时，建议先调用 `emit_program` 获取具体的 `EmitError`（例如 `EmitError::InvalidIdentifier`）。

---

## 2. 两条导出路径：`emit_program` vs `emit_resolved`

| 入口 | 输入类型 | 特点 | 适用场景 |
| :--- | :--- | :--- | :--- |
| `emit` / `emit_program` | `&Program`（AST） | 保留 `include` 指令与语句顺序，规范化宽松语法（补 `OPENQASM 2.0;`、去掉空 `;` / 尾逗号 / 一元 `+`、单引号转双引号、`1e-5` 补小数点为 `1.0e-5`） | 代码构造导出、不展开 `include` 的代码清洗与归一化 |
| `emit_resolved` | `&VerifiedProgram` | 展开 `include`，默认省略自定义内建门声明，声明按 `OPENQASM 2.0;` → `qreg` → `creg` → `gate`/`opaque` → 操作顺序归整，按原位置展开空 `barrier;`，省略没有目标寄存器的顶层空屏障 | 编译器输出、将多文件/宽松电路归整为单文件标准 OpenQASM 2.0 |

### 清洗不规范的宽松 QASM

```rust
use qasmkit::qasm2::{self, EmitOptions, LineEnding};

// 缺版本头、单引号 include、一元 +、无小数点科学计数法、尾随逗号、空 barrier
let messy = "include 'qelib1.inc'; qreg q[2]; rx(+1e-5,) q[0],; barrier;";

let out = qasm2::analyze("messy.qasm", messy);
let verified = out.verified().expect("valid under relaxed mode");

let opts = EmitOptions::new()
    .with_indent("    ")
    .with_line_ending(LineEnding::Lf);

let strict = qasm2::emit_resolved(verified, &opts).expect("emit succeeds");
assert!(strict.starts_with("OPENQASM 2.0;\n"));
assert!(strict.contains("rx(1.0e-5) q[0];"));
assert!(strict.contains("barrier q;"));
```

> **重要**：如果把 `parse(src)` 的结果直接传给 `emit` / `emit_program`，**务必先检查 `!parsed.has_errors()`**。解析器具备错误恢复能力（例如遇到 `2 ** 3` 或未闭合字符串时会报错并恢复出合法形状的 AST），跳过 `has_errors()` 检查可能会把恢复后的残缺语句静默导出。需要检查所有前端阶段时，请将 `analyze*` 返回的 `verified()` 结果交给 `emit_resolved`。生成文本不会保留原始注释与排版。

---

## 3. 严格输出契约与最小括号化

只要 `emit` / `emit_program` / `emit_resolved` 返回 `Ok(text)`（且长度不超过 `u32::MAX` 字节、表达式在解析预算内），输出保证满足：

- **可被严格模式零错误重解析**：`parse_with_options(&text, &ParseOptions::strict())` 零诊断通过。
- **语义验证**：如果下游要求严格语义，请再用 `AnalyzeOptions::strict()` 分析输出。零长度寄存器等宽松模式允许的结构仍可能被拒绝，见[重分析示例与选项对齐](./compatibility.md#4-emit_resolved-重分析时的选项对齐)。
- **最小括号与迭代打印**：按 OpenQASM 2 精确优先级与右结合 `^` 打印最少括号，深表达式采用显式栈迭代打印防爆栈；连续一元负号以空格分隔为 `- -x`（而非额外包裹 `-(-x)`），确保重解析时表达式深度与节点数不会翻倍。

---

## 4. 导出自定义内建门：`CustomBuiltinEmit`

当 `VerifiedProgram` 中调用了通过 `SemanticOptions::custom_gates` 注入的自定义内建门时，`EmitOptions::custom_builtins` 控制 `emit_resolved` 的行为：

- **`CustomBuiltinEmit::Omit`（默认）**：不输出 `opaque` 声明；下游重新分析该输出时需携带相同的 `custom_gates`。
- **`CustomBuiltinEmit::EmitOpaque`**：为被引用的自定义内建门自动生成 `opaque` 声明（自动避让已有门名与寄存器名生成占位形参 `p0`/`q0`），使输出完全自包含。
- **`CustomBuiltinEmit::Reject`**：只要引用到自定义内建门，立即返回 `Err(EmitError::UnemittableCustomBuiltin { name, span })`（在分配输出缓冲区之前即快速拒绝）。

```rust
use qasmkit::common::NoopIncludeResolver;
use qasmkit::qasm2::{
    self, AnalyzeOptions, CustomBuiltinEmit, CustomGateSig, EmitOptions, SemanticOptions,
};

let opts = AnalyzeOptions::strict().with_semantic(
    SemanticOptions::strict().with_custom_gates(vec![CustomGateSig::new("iswap", 0, 2)]),
);
let out = qasm2::analyze_with_options(
    "hw.qasm",
    "OPENQASM 2.0;\nqreg q[2];\niswap q[0], q[1];\n",
    &NoopIncludeResolver,
    &opts,
);
let verified = out.verified().unwrap();

let self_contained = qasm2::emit_resolved(
    verified,
    &EmitOptions::new().with_custom_builtins(CustomBuiltinEmit::EmitOpaque),
)
.unwrap();
assert!(self_contained.contains("opaque iswap q0, q1;"));
```

---

## 5. 输出字节预算与 `EmitError` 处理

`EmitOptions` 默认启用 **`max_output_bytes = Some(64 * 1024 * 1024)`**（64 MiB）并配合可失败容量预留，防止大量空 `barrier;` 展开时触发平方级内存爆炸。你可以通过 `.with_max_output_bytes(Some(limit))` 调小或 `.with_max_output_bytes(None)` 取消上限。

所有生成失败均返回结构化 `EmitError`（`err.span()` 返回 `Option<Span>`，`InvalidIndent` 与 `OutputTooLarge` 没有关联位置），完整变体清单见 [诊断码与错误速查表](./diagnostics-reference.md#五源码生成错误emiterror)。

---

## 相关文档

- 从 IR 生成 `Program` 并处理标准门定义与相位：[QASM 2 与 IR 双向转换](./ir-conversion.md)
- 查看 `EmitOptions` 全部字段：[配置项速查表](./options-reference.md#5-emitoptions)
- 查看 `EmitError` 全部 13 种变体：[诊断码与错误速查表](./diagnostics-reference.md#五源码生成错误emiterror)
- 了解 `emit_resolved` 重分析时的选项对齐要求：[规范兼容性与差异](./compatibility.md)
