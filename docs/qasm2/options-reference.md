# 配置项速查表

本页汇总 `qasmkit::qasm2` 与 `qasmkit::common` 的主要公开配置结构体、字段默认值与对应诊断码。前端和渲染选项支持直接修改公开字段，并按类型提供链式 `with_*` 方法；`ToIrOptions` 与 `FromIrOptions` 通过公开字段配置。

---

## 1. `ParseOptions`

控制词法分析与语法分析。`ParseOptions::default()` 等价于 `ParseOptions::relaxed()`。

| 字段 | 类型 | `relaxed()`（默认） | `strict()` | 关联诊断码 | 说明 |
| :--- | :--- | :---: | :---: | :---: | :--- |
| `allow_missing_version` | `bool` | `true` | `false` | `Q2P001` | 允许主程序省略 `OPENQASM 2.0;` 头 |
| `allow_integer_version` | `bool` | `true` | `false` | `Q2P002` | 允许整数版本号 `OPENQASM 2;` |
| `allow_empty_program` | `bool` | `true` | `false` | `Q2P005` | 允许不含任何语句的主程序 |
| `allow_empty_statements` | `bool` | `true` | `false` | `Q2P006` | 允许顶层多余空语句 `;` |
| `allow_trailing_commas` | `bool` | `true` | `false` | `Q2P007` | 允许参数、实参、量子比特列表尾随逗号 |
| `allow_exponent_without_decimal` | `bool` | `true` | `false` | `Q2L003` | 允许无小数点的科学计数法（如 `1e-5`） |
| `allow_unary_plus` | `bool` | `true` | `false` | `Q2P015` | 允许前缀一元加号 `+expr` |
| `allow_empty_barrier` | `bool` | `true` | `false` | `Q2P008` | 允许顶层与门体内的无参 `barrier;` |
| `allow_single_quoted_include` | `bool` | `true` | `false` | `Q2L005` | 允许单引号 `include 'qelib1.inc';` |
| `max_tokens` | `usize` | `usize::MAX` | `usize::MAX` | `Q2L010` | 扫描的 token 数上限，含注释，不含空白和 EOF。一站式分析中，根文件与新扫描的引入文件共享额度 |
| `max_expr_depth` | `u32` | `256` | `256` | `Q2P014` | 单个表达式的最大实际树深（解析、`Clone`、`PartialEq` 递归深度受此保护，面对不可信输入请勿随意调成极大值） |
| `max_expr_nodes` | `usize` | `4_096` | `4_096` | `Q2P014` | 单个表达式的最大 AST 节点数 |

用 `ParseOptions::strict().with_max_tokens(100_000)` 可在严格语法下限制扫描量。超限时丢弃当前文件的扫描结果，详见[诊断与错误恢复](./diagnostics-and-tooling.md#2-编辑器实时解析错误恢复与部分-ast)。

---

## 2. `ExpandOptions`

控制 `include` 展开的安全预算与去重行为。`ExpandOptions::default()`、`relaxed()` 与 `strict()` 默认值一致。

| 字段 | 类型 | 默认值 | 超限时触发 | 说明 |
| :--- | :--- | :---: | :---: | :--- |
| `max_depth` | `usize` | `64` | `Q2I003` | 最大 `include` 嵌套层数（根文件深度为 `0`） |
| `max_included_files` | `usize` | `256` | `Q2I004` | 累计实际展开的最大 `include` 次数 |
| `max_include_directives` | `usize` | `4_096` | `Q2I004` | 指令总数，含失败和去重的尝试 |
| `max_resolved_bytes` | `usize` | `64 * 1024 * 1024` | `Q2I004` | 成功解析返回的累计内容字节数，含重复、循环和身份冲突 |
| `max_diagnostics` | `usize` | `1_024` | — | 展开和解析引入文件时累计保留的诊断数，失败时至少保留首个错误 |
| `max_expanded_statements` | `usize` | `100_000` | `Q2I004` | 来自被引入文件的累计 AST 权重上限（不含根文件自身语句） |
| `deduplicate_includes` | `bool` | `false` | — | 设为 `true` 时，同一规范 `ResolvedInclude.id` 仅展开一次（不重复扣减 `max_included_files`，仍记录 `IncludeEdge`） |

---

## 3. `SemanticOptions`

控制语义分析规则与灰区诊断策略。`SemanticOptions::default()` 等价于 `SemanticOptions::relaxed()`。

| 字段 | 类型 | `relaxed()`（默认） | `strict()` | 关联诊断码 | 说明 |
| :--- | :--- | :---: | :---: | :---: | :--- |
| `allow_zero_length_register` | `bool` | `true` | `false` | `Q2S006` | 允许 `qreg q[0];` / `creg c[0];` |
| `allow_gate_param_shadowing` | `bool` | `true` | `true` | `Q2S009` | 允许门形参遮蔽先前已声明的全局门名（论文原版 `qelib1.inc` 自身在 `gate t` 后定义了 `gate cu3(...) c, t`，因此 `strict()` 也默认开启；可手动设为 `false` 作为 Linter 规则） |
| `duplicate_barrier_qubit` | `DiagnosticPolicy` | `Warn` | `Error` | `Q2S016` | 同一 `barrier` 中出现重复/重叠量子比特的策略 |
| `impossible_if_condition` | `DiagnosticPolicy` | `Warn` | `Warn` | `Q2S018` | `if (c == n)` 满足 `n >= 2^len(c)`（永假）的策略 |
| `max_condition_bit_work` | `Option<usize>` | `Some(4_000_000)` | `Some(4_000_000)` | `Q2S021` | 整次分析精确检查条件位宽时累计扫描的十进制分组数，每组最多 9 位，`None` 取消限制 |
| `non_finite_expr` | `DiagnosticPolicy` | `Error` | `Error` | `Q2S019` | 顶层常量角度表达式求值为 `NaN` 或 `±inf` 的策略 |
| `custom_gates` | `Vec<CustomGateSig>` | `[]` | `[]` | `Q2S001` | 预注册的自定义内建门签名（无需源码声明 `gate`/`opaque`） |

---

## 4. `AnalyzeOptions`

聚合一站式 `analyze_with_options` 的全部选项。`AnalyzeOptions::default()` 等价于 `AnalyzeOptions::relaxed()`。

| 字段 | 类型 | `relaxed()`（默认） | `strict()` | 说明 |
| :--- | :--- | :--- | :--- | :--- |
| `parse` | `ParseOptions` | `ParseOptions::relaxed()` | `ParseOptions::strict()` | 根文件与子文件共用的词法/语法配置 |
| `expand` | `ExpandOptions` | `ExpandOptions::relaxed()` | `ExpandOptions::strict()` | `include` 展开预算与去重配置 |
| `semantic` | `SemanticOptions` | `SemanticOptions::relaxed()` | `SemanticOptions::strict()` | 语义分析配置 |
| `qelib1` | `Qelib1` | `Qelib1::Spec` | `Qelib1::Spec` | 内置 `qelib1.inc` 变体（`Spec` 23 门 / `QiskitLegacy` 42 门 / `None`） |
| `qelib1_precedence` | `Qelib1Precedence` | `BuiltinFirst` | `BuiltinFirst` | 内置 `qelib1.inc` 与用户 `resolver` 的查询优先级（`BuiltinFirst` / `UserFirst`） |

---

## 5. `EmitOptions`

控制 `emit_program` 与 `emit_resolved` 的格式化与输出边界。`EmitOptions::default()` 等价于 `EmitOptions::new()`。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `indent` | `String` | `"  "` | `gate` 体内每行缩进（仅允许 ASCII 空格与 `\t`，否则返回 `EmitError::InvalidIndent`） |
| `line_ending` | `LineEnding` | `LineEnding::Lf` | 行尾风格（`Lf` `\n` 或 `CrLf` `\r\n`） |
| `emit_empty_parens` | `bool` | `false` | 零参数门声明与调用是否显式输出空括号 `()` |
| `ensure_trailing_newline` | `bool` | `true` | 输出末尾是否保证带一个换行符 |
| `custom_builtins` | `CustomBuiltinEmit` | `CustomBuiltinEmit::Omit` | `emit_resolved` 遇到自定义内建门引用的策略：`Omit`（省略声明）、`EmitOpaque`（自动生成 `opaque`）、`Reject`（返回 `UnemittableCustomBuiltin`） |
| `max_output_bytes` | `Option<usize>` | `Some(64 MiB)` | 最大输出 UTF-8 字节数保护（`None` 表示不设上限，分配失败仍返回 `EmitError::OutputTooLarge`） |

---

## 6. `ToIrOptions`

控制 `to_ir` / `VerifiedProgram::to_ir`。先创建 `ToIrOptions::default()`，再修改公开字段。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `u_convention` | `UGateConvention` | `Qiskit` | 原生 `U` 的矩阵约定；论文 SU(2) 语义选择 `SpecSu2` |
| `recognize_stdlib` | `StdlibRecognition` | `None` | 是否识别可信且定义闭包匹配的内嵌 `qelib1` 门 |
| `max_expanded_ops` | `usize` | `1_000_000` | 广播、门体、条件和相位修正等累计生成指令上限 |
| `max_work` | `usize` | `10_000_000` | 转换访问、文本与表达式复制预算 |
| `max_barrier_qubits` | `usize` | `1_000_000` | 显式屏障累计物化的唯一目标位数 |
| `verify` | `qasmkit::ir::VerifyOptions` | `VerifyOptions::default()` | 输出 IR 的校验预算与数值策略 |

## 7. `FromIrOptions`

控制 `from_ir`，同样通过公开字段配置。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `u_convention` | `UGateConvention` | `Qiskit` | 输出原生 `U` 的矩阵约定，应与导入端一致 |
| `drop_uncontrolled_gphase` | `bool` | `false` | 是否显式丢弃无控全局相位并记录 `LQ2W001` 损失 |
| `synthesize_standard_gate_defs` | `bool` | `true` | 为引用的非原生标准门生成仅依赖 `U`/`CX` 的定义 |
| `max_statements` | `usize` | `1_000_000` | 顶层与门体累计输出语句上限 |
| `max_work` | `usize` | `10_000_000` | 导出扫描、表达式及文本复制预算 |
| `max_barrier_qubits` | `usize` | `1_000_000` | 未对齐前缀尾部与显式屏障的累计展开位数 |

转换语义和 `ConversionLimitKind` 见 [QASM 2 与 IR 双向转换](./ir-conversion.md#8-转换选项与预算)。

---

## 8. `RenderOptions`（`qasmkit::common`）

控制人类可读诊断文本的渲染样式。`RenderOptions::default()` 等价于 `RenderOptions::plain()`。

| 字段 | 类型 | `plain()` | `rich()` | `terminal()` | 说明 |
| :--- | :--- | :---: | :---: | :---: | :--- |
| `color` | `bool` | `false` | `false` | `true` | 是否输出 ANSI 彩色转义序列 |
| `context_lines` | `usize` | `0` | `1` | `1` | 标注行上下额外显示的源码上下文行数 |
| `tab_width` | `Option<usize>` | `None` | `Some(4)` | `Some(4)` | 将 `\t` 展开为空格的对齐宽度（`Some(0)` 视为 `None`，上限钳制为 `64`） |
| `max_line_chars` | `Option<usize>` | `None` | `Some(120)` | `Some(120)` | 单行最大显示字符数，超出时围绕高亮位置窗口截断并加 `...`（最小有效值 `20`） |
| `multiline_spans` | `bool` | `false` | `true` | `true` | 是否跨行渲染多行 Span |
| `max_multiline_span_lines` | `usize` | `6` | `6` | `6` | 单个多行 Span 最多打印的行数，超出折叠中间行（最小有效值 `2`） |
| `group_labels` | `bool` | `false` | `true` | `true` | 是否将指向同一文件的标签按行号合并渲染 |
| `summary` | `bool` | `false` | `false` | `true` | 批量渲染末尾是否追加错误/警告计数汇总行 |

---

## 相关文档

- 查看每个配置项关联的诊断码：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解 `strict` 与 `relaxed` 的工程取舍：[规范兼容性与差异](./compatibility.md)
