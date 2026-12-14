# 核心概念

如果你在给编辑器做补全，能恢复的语法树和已绑定的符号就很有用。如果你要采样或转换方言，还需要完整的前端验证和一次 IR 转换。本页说明各个阶段会给调用方什么，以及下一步的入口在哪里。

## 两套前端，共享一套电路 IR

根 crate `qasmkit` 公开 `common`、`ir`、`qasm2` 和 `qasm3`。两套前端各自维护词法规则、AST 和语义模型。比如同一个 `^` 在 QASM 2 中用于幂运算，在 QASM 3 中用于按位异或。源码位置、诊断和 `include` 解析接口由 `common` 共享。可转换的电路进入同一个 `ir`。

CPU 仿真器 `qasmkit-sim` 直接使用 IR。它是独立的 Rust 依赖。CLI 和 Python 绑定在宿主层组合两套前端、IR 和仿真器。CLI 可以读取磁盘上的包含文件，Python 允许调用方传入虚拟文件。Rust 前端通过 `IncludeResolver` 请求自定义包含文件，`qelib1.inc` 和 `stdgates.inc` 也可由库内置提供。见 [QASM 2 包含文件](./qasm2/includes-and-stdlib.md)和 [QASM 3 包含文件](./qasm3/includes-and-stdlib.md)。

## 从任务选择入口

| 任务 | 入口 | 你可以使用的结果 |
| --- | --- | --- |
| 高亮源码或写词法规则 | `lex` | token、源码范围和词法诊断。QASM 2 将注释单独收集，QASM 3 将空白与注释保存在 token 流中 |
| 查看节点、做大纲或从 AST 生成源码 | `parse` | 单文件 AST 和语法诊断。错误恢复后可继续查看已有节点 |
| 检查跨文件引用、类型或门调用 | `analyze` 或 `analyze_with_options` | 展开包含文件并合并各阶段诊断。成功时通过 `verified()` 得到 `VerifiedProgram` |
| 根据现有 AST 或分析结果生成源码 | `emit` 或 `emit_resolved` | 规范化的源码。前者直接读取 AST，后者使用已验证程序 |
| 统计、变换、执行或跨方言导出 | `to_ir` | 转换成功时得到 `VerifiedIr`，再交给对应的分析、变换、仿真或导出入口 |

单独调用 `parse` 时，所有 `include` 仍保留在 AST 中。编辑器可以先按文件解析，等到需要查定义和类型时再跑完整分析。分析失败后，QASM 2 通过 `partial_program()` 暴露部分语义结果，QASM 3 通过 `resolved()` 暴露部分语义表。对于会导出或运行电路的工具，请检查 `verified()`，尤其不要用空诊断数组推断成功，因为诊断可能已被截断。若自行拼装 QASM 2 的 `parse`、`expand`、`analyze_program`，还需要检查各前序阶段的错误状态。

同名入口在两种方言中返回各自的类型。需要访问符号、广播计划或部分结果时，参考 [QASM 2 分析指南](./qasm2/analyzing-circuits.md)和 [QASM 3 分析指南](./qasm3/analyzing-circuits.md)。

## 解析、源码生成与严格检查

QASM 2 的默认 `relaxed()` 预设接受常见写法，例如省略版本头、单引号包含路径、尾随逗号和空 `barrier;`。`strict()` 为解析和语义检查选择更严格的选项。生成器会规范化源码写法，例如补齐版本头或移除尾随逗号。原先允许的零长度寄存器仍可能出现在输出里，并在严格语义分析时触发 `Q2S006`。需要严格语义结果时，用目标预设重新运行 `analyze_with_options`。自定义门和标准库也应按目的地的配置解析。参阅 [QASM 2 生成与重分析](./qasm2/compatibility.md#4-emit_resolved-重分析时的选项对齐)。

QASM 3 由版本头选择语言规则。Rust 的 `ParseOptions` 默认允许缺失版本头，并按 3.0 解释。可以要求根文件带版本头，也可以为无头输入指定 3.1。编译工具通常应保留显式版本头。例子和选项见 [QASM 3 兼容性](./qasm3/compatibility.md)和[配置参考](./qasm3/options-reference.md)。

两种方言的源码生成都面向规范化输出。如果要保留空白、注释和编辑边界，使用 token、源码跨度和原始文本来定位修改。标注编辑器位置时，可以通过 `SourceMap` 把字节跨度映射为 0-based UTF-16 行列。参阅 [QASM 2 工具集成](./qasm2/diagnostics-and-tooling.md)或 [QASM 3 工具集成](./qasm3/diagnostics-and-tooling.md)。

## 从通过验证的程序到可运行电路

`VerifiedProgram` 表示前端已经按选定的语言版本和选项完成检查。后端还要判断自己能消费哪些构造。例如，有循环的 QASM 3 程序可以通过前端分析，但转换为当前 IR 时会报告 `Q3C001`。受限的测量反馈 `if` 可以转换，默认转换还要求能在所有路径上证明初始化。在条件读取或量子操作前发现未就绪的存储时，会报告 `Q3C002`。完整规则见 [QASM 3 与 IR 双向转换](./qasm3/ir-conversion.md)。

有了 `VerifiedIr`，可以查询 `capabilities()` 和 `profile()`，根据电路需求选择统计、内联、基集分解或仿真。反向生成 QASM 时，目标方言也有自己的表示范围。例如，QASM 2 导出默认会拒绝无法表达的残余全局相位。见 [IR 指南](./ir.md)、[QASM 2 转换指南](./qasm2/ir-conversion.md)和[仿真指南](./sim.md)。

## 预算与诊断

Rust 前端接收 `&str`。如果从磁盘或网络拿到的是字节，先在宿主侧完成 UTF-8 解码。前端遇到语法错误时会尽量恢复。当深度、工作量或诊断数量达到上限时，结果可能不完整。使用结果前应检查成功状态和入口提供的截断信息。

两种方言的预算分别配置。以词法预算为例，QASM 2 的 `ParseOptions::max_tokens` 默认是 `usize::MAX`。设定上限后，一次完整分析中的根文件和新扫描的包含文件共享额度。QASM 3 按单文件限制 token，并对整次展开另设预算。CLI 和 Python 绑定也各自有输入、输出和后端执行限制，集成时请看实际使用入口的配置与错误说明。

- [QASM 2 配置](./qasm2/options-reference.md) · [诊断参考](./qasm2/diagnostics-reference.md)
- [QASM 3 配置](./qasm3/options-reference.md) · [诊断参考](./qasm3/diagnostics-reference.md)
- [CLI 退出码与预算](./cli.md#退出码与预算) · [Python 限制](./python.md#限制)
