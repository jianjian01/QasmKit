# 诊断渲染与 IDE / LSP 工具链集成

本指南面向**命令行工具、Linter、格式化器和 IDE / Language Server（LSP）开发者**，介绍如何美化渲染诊断信息、利用错误恢复获取部分 AST、进行 UTF-16 行列转换，以及复用内置词法校验工具。

---

## 1. 诊断渲染：`plain`、`rich` 与 `terminal`

所有阶段的输出（`LexOutput`、`ParseOutput`、`IncludeParseOutput`、`ExpandOutput`、`AnalyzeOutput`、`FullAnalyzeOutput`、`FullAnalyzeParts`）都自带 `render_diagnostics` 与 `render_diagnostics_with` 便捷方法。

`qasmkit::common::RenderOptions` 提供三档开箱即用的预设，并支持按字段微调：

| 预设 | 适用场景 | 效果 |
| :--- | :--- | :--- |
| `RenderOptions::plain()`（默认） | 日志、单元测试断言、纯文本接口 | 无 ANSI 转义、单行定位、最紧凑 |
| `RenderOptions::rich()` | Web 控制台、CI 文本报告、Markdown 日志 | 无 ANSI；开启 1 行上下文、4 空格 Tab 展开、120 字符水平窗口、多行 Span 展示、同文件标签分组 |
| `RenderOptions::terminal()` | 交互式 CLI 终端 | 在 `rich()` 基础上开启 ANSI 彩色高亮与末尾统计汇总行（如 `error: 2 errors emitted`） |

```rust
use qasmkit::common::RenderOptions;
use qasmkit::qasm2;

let src = "\
OPENQASM 2.0;
qreg q[2];
CX q[0], q[0];
";

let out = qasm2::analyze("demo.qasm", src);

// 1) 终端彩色输出
let terminal_text = out.render_diagnostics_with(&RenderOptions::terminal());
eprintln!("{terminal_text}");

// 2) 自定义渲染参数（如 2 行上下文 + 2 空格 Tab + 汇总行）
let custom = RenderOptions::rich()
    .with_context_lines(2)
    .with_tab_width(Some(2))
    .with_summary(true);
let report = out.render_diagnostics_with(&custom);
assert!(report.contains("error[Q2S014]"));
```

> **安全特性**：渲染器会自动转义源码、诊断标题和路径中的不可见控制字符与 Unicode 双向（BiDi）控制字符，避免恶意源码通过终端转义序列或双向文本伪造输出。

如果需要直接写入 `fmt::Write`（如复用缓冲区），可使用 `qasmkit::common::write_diagnostics_with`。

---

## 2. 编辑器实时解析：错误恢复与部分 AST

用户编辑代码时，源码常常是不完整的（缺少分号、括号未闭合、门名刚打一半）。只需要高亮时可调用 `lex`。需要语法树时，`parse` 会在遇到语法错误后尽量恢复后续语句。

```rust
use qasmkit::qasm2::{self, Stmt};

let src = r#"
// 正在编辑的电路
OPENQASM 2.0;
qreg q[2]
h q[0];
"#;

let parsed = qasm2::parse(src);

// 第 4 行漏了分号，但第 5 行 `h q[0];` 仍被恢复
assert!(parsed.has_errors());
assert_eq!(parsed.comments.len(), 1);
assert_eq!(parsed.comments[0].text, "// 正在编辑的电路");
assert!(parsed.program.statements.iter().any(|s| matches!(s, Stmt::QOp(_))));
```

编辑器可用 `lex_limited` 或 `parse_with_tokens_limited` 限制保留的诊断数（`NonZeroUsize`），达到上限后仍会继续扫描和恢复。完整分析入口 `analyze_with_root_id_limited` 分别限制根文件的词法与语法诊断总数、展开阶段诊断数和语义诊断数。展开阶段还受 `ExpandOptions::max_diagnostics` 限制。

若要限制扫描量，请设置 `ParseOptions::max_tokens`。超限时，`Q2L010` 指向第一个超出额度的 token 起点。该文件的 token 流只剩 EOF，注释和语句均为空。此时不能把结果当作已解析的源码前缀。

- 解析头文件（无 `OPENQASM` 版本头）时使用 `qasm2::parse_include` / `parse_include_with_options`。
- 完整分析模式下，即使源码报错导致 `out.verified()` 为 `None`，仍可通过 `out.partial_program()` 获取已成功解析的寄存器、门定义与操作，以及 `out.include_edges()` 获取跳转目标文件关系。

---

## 3. LSP 位置映射：`SourceMap` 与 `Utf16Position`

LSP 协议使用 **0-based 行号 + UTF-16 code unit 列偏移**，而 Rust 字符串与 QasmKit `Span` 使用 **UTF-8 字节偏移**。`qasmkit::common::SourceMap` / `SourceFile` 内置了双向定位支持，并统一识别 LF、CRLF 与裸 CR 换行：

```rust
use qasmkit::common::{SourceMap, Span};

let mut sources = SourceMap::new();
let id = sources.add_file("lsp.qasm", "// 量子😀\nqreg q[2];\n").unwrap();
let file = sources.get(id).unwrap();

// 1) 获取第 0 行（不含换行符）的字节 Span
let line0_span = file.line_span(0).unwrap();
assert_eq!(file.slice(line0_span), Some("// 量子😀"));

// 2) 将任意字节 Span 转为 1-based 人类行列与 0-based LSP UTF-16 位置
let start = Span::new(id, line0_span.end, line0_span.end);
let human = sources.line_col(start).unwrap();
let lsp = sources.utf16_position(start).unwrap();

// "// 量子😀" 有 6 个 Unicode 标量，但 😀 占 2 个 UTF-16 code unit（共 7）
assert_eq!((human.line, human.column), (1, 7));
assert_eq!((lsp.line, lsp.character), (0, 7));
```

- 常用位置辅助：`Span::byte_range()`、`SourceFile::line_start(line)`、`SourceFile::line_text(line)`、`SourceFile::line_span(line)`、`SourceMap::slice(span)`。

---

## 4. 复用词法校验工具与 `DiagnosticPolicy`

开发 Linter、代码生成器或重构工具时，可直接复用 `qasmkit::qasm2` 导出的单源词法校验纯函数：

```rust
use qasmkit::qasm2;

assert!(qasm2::is_keyword("exp"));       // OpenQASM 2 中 exp 是关键字
assert!(!qasm2::is_keyword("id"));       // id 不是关键字（qelib1 中用作门名）

assert!(qasm2::is_valid_ident("q_0"));
assert!(!qasm2::is_valid_ident("Q0"));   // 必须以 ASCII 小写字母开头

assert!(qasm2::is_valid_int_literal("0"));
assert!(!qasm2::is_valid_int_literal("01")); // 禁止前导零

assert!(qasm2::is_valid_real_literal("1e-5"));
assert!(!qasm2::is_strict_real_literal("1e-5")); // 严格模式必须含小数点
assert!(qasm2::is_strict_real_literal("1.0e-5"));
```

同时，你可以通过 `SemanticOptions` 将灰区规则按需切为 `DiagnosticPolicy::Allow` / `Warn` / `Error`，或将 `allow_gate_param_shadowing` 设为 `false` 作为 Linter 规则（触发 `Q2S009`）。

---

## 相关文档

- 查看 `RenderOptions` 与 `SemanticOptions` 全部字段：[配置项速查表](./options-reference.md)
- 查看全部 50 个诊断码与含义：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解 `analyze_with_options` 与 `include_edges`：[Include 机制与标准库](./includes-and-stdlib.md)
