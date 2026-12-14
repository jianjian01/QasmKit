# 诊断渲染与 IDE / LSP 工具链集成

本指南面向 **Linter、格式化器、重构工具和 IDE / Language Server（LSP）开发者**，介绍如何利用 `qasmkit::qasm3` 的无损词法流、扁平 Arena AST、错误恢复、部分语义表与 `qasmkit::common` 渲染/位置映射能力构建开发工具。

---

## 1. 无损词法分析与扁平 Arena AST

编辑器可以同时使用词法流和 AST。前者保留源码细节，后者提供语句和表达式结构。

- **无损词法流（`lex` / `lex_with_options`）**：按源码顺序保留全部 19 种 `TokenKind`（含 `Whitespace`、`Newline`、`LineComment`、`BlockComment` 与 `CalibrationBlock`），不复制切片文本，也不附加 EOF 哨兵；通过 `token.is_trivia()` 区分空白与注释。
- **扁平 Arena AST（`Program`）**：所有语句存放在 `program.stmts: Vec<Node<Stmt>>`，表达式存放在 `program.exprs: Vec<Node<Expr>>`，通过 `Copy` 句柄 `StmtId(usize)` / `ExprId(usize)` 相互引用。每个 `Node<T>` 同时携带精确的字节 `span: Span` 与指向 `ParseOutput::tokens` 的半开区间 `tokens: Range<usize>`，方便精准提取节点原文与附着注释。
- **遍历深层 AST**：克隆和释放节点时无需沿句柄递归。自行遍历 AST 时仍需限制深度，或使用显式栈。

```rust
use qasmkit::qasm3::{self, TokenKind, ast::Stmt};

let src = r#"
// 正在编辑的电路
OPENQASM 3.0;
qubit[2] q
h q[0];
"#;

let parsed = qasm3::parse(src);

// 第 4 行末尾缺少分号。解析器把插入点标在下一条语句的 h 前。
assert!(parsed.failed);
let diag = parsed.diagnostics.iter()
    .find(|d| d.code.as_deref() == Some("Q3P002")).unwrap();
let span = diag.primary_span().unwrap();
assert_eq!(span.start as usize, src.find("h q[0]").unwrap());
assert_eq!(span.end, span.start);
assert!(parsed.tokens.iter().any(|t| t.kind == TokenKind::LineComment));

// 本例中声明和后续调用都得到保留，不能靠统计 Stmt::Error 判断成败。
let stmts = &parsed.program.stmts;
assert_eq!(stmts.len(), 2);
assert!(matches!(stmts[0].kind, Stmt::Declare { .. }));
assert!(matches!(stmts[1].kind, Stmt::Call { .. }));
```

### 面向不同场景的单阶段入口

| 入口 | 说明 |
| :--- | :--- |
| `qasm3::lex(src)` / `lex_with_options(src, &opts)` | 仅做词法扫描（适合语法高亮、词法检查） |
| `qasm3::parse(src)` / `parse_with_options(src, &opts)` | 单文件解析（`SourceId::ROOT`），无 `include` 展开 |
| `qasm3::parse_in_source(src, id, &opts)` | 指定自定义 `SourceId` 解析独立文件 |
| `qasm3::parse_include(src, id, &opts)` | 按不含版本头的片段解析（继承 `opts.default_version`） |

---

## 2. 利用错误恢复与部分语义表支持 IDE 功能

在完整分析模式下（`qasm3::analyze*`），即使源码存在语法或语义错误导致 `out.verified()` 返回 `None`，你依然可以消费：

- `out.resolved().symbols`：已注册的符号声明及位置（用于跳转定义、大纲视图、符号补全）。
- `out.resolved().references`：所有已成功绑定的标识符引用（用于查找引用、重命名）。
- `out.expansion().instances`：跨文件 `include` 实例树与父级调用点 `Span`（用于头文件跳转与依赖图）。
- `out.diagnostics`：合并了词法、语法、展开与语义的全部诊断，并自动为跨文件错误附带 `"included here"` 引入链标签。

---

## 3. 渲染人类可读诊断信息

`qasm3` 复用 `qasmkit::common` 的诊断渲染器，支持 `RenderOptions::plain()`、`RenderOptions::rich()` 与 `RenderOptions::terminal()` 三档预设：

```rust
use qasmkit::common::{render_diagnostics_with, RenderOptions};
use qasmkit::qasm3;

let src = "\
OPENQASM 3.0;
include \"stdgates.inc\";
qubit[2] q;
cx q[0], q[0];
";

let out = qasm3::analyze("demo.qasm", src);
let report = render_diagnostics_with(
    &out.diagnostics,
    &out.expansion().sources,
    &RenderOptions::rich(),
);
assert!(report.contains("error[Q3B002]"));
```

对于默认使用 `SourceId::ROOT` 的 `lex` / `parse`，把源码登记为新 `SourceMap` 的首个文件，即可用同样的 `render_diagnostics_with` 渲染：

```rust
use qasmkit::common::{render_diagnostics_with, RenderOptions, SourceMap};
use qasmkit::qasm3;

let src = "OPENQASM 3.0; qubit q = ;";
let parsed = qasm3::parse(src);

let mut sources = SourceMap::new();
sources.add_file("edit.qasm", src).unwrap();
let report = render_diagnostics_with(&parsed.diagnostics, &sources, &RenderOptions::plain());
eprintln!("{report}");
```

---

## 4. LSP UTF-16 位置映射与截断感知

- **LSP 行列转换**：`out.expansion().sources` 是标准的 `qasmkit::common::SourceMap`。`sources.utf16_position(span)` 将起始字节偏移转换为从 0 开始的行号与 UTF-16 码元列号。`sources.line_col(span)` 返回从 1 开始的行号和 Unicode 标量列号（完整示例见 [QASM 2 诊断渲染与工具链集成](../qasm2/diagnostics-and-tooling.md#3-lsp-位置映射sourcemap-与-utf16position)）。
- **截断感知**：`LexOutput::truncated`、`ParseOutput::truncated`、`ExpansionOutput::truncated` 与 `FullAnalyzeOutput::truncated` 表示诊断被抑制或输入处理被截断。诊断上限 `max_diagnostics` 默认为 `100`。设为 `0` 后即使诊断列表为空，也应检查失败状态。前三种输出读取 `.failed` 字段，完整分析结果调用 `FullAnalyzeOutput::failed()`。

---

## 相关文档

- 查看全部预算与 `RenderOptions` 预设：[配置项速查表](./options-reference.md)
- 查看全部 36 个 `Q3...` 诊断码：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解 `expand` 与引入链标签：[Include 机制与标准库](./includes-and-stdlib.md)
