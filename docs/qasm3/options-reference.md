# 配置项速查表

本页汇总 `qasmkit::qasm3` 的全部公开配置结构体与枚举的字段、类型和默认值。所有选项结构体均实现 `Default`、`Clone`、`Debug`，直接修改公开字段即可配置。

---

## 1. `ParseOptions`

控制单文件词法分析、语法分析、版本默认策略以及 `ProgramBuilder` 的默认预算。

| 字段 | 类型 | 默认值 | 超限/禁用时触发 | 说明 |
| :--- | :--- | :---: | :---: | :--- |
| `default_version` | `Version` | `Version::new(3, 0)` | `Q3V002` | 无版本头文件的默认版本（支持 `3.0` / `3.1`） |
| `require_header` | `bool` | `false` | `Q3V004` | 是否强制要求根文件以 `OPENQASM` 版本头开头 |
| `max_bytes` | `usize` | `4 * 1024 * 1024`（4 MiB） | `Q3R001` | 单文件最大源字节数（同时受 `u32::MAX` 限制） |
| `max_tokens` | `usize` | `250_000` | `Q3R001` | 单文件最大词法单元数（含空白、换行与注释） |
| `max_literal_bytes` | `usize` | `16_384` | `Q3R002` | 单个字面量/版本/行内容 token 的最大字节数 |
| `max_diagnostics` | `usize` | `100` | `truncated = true` | 最多保留的诊断条数（设为 `0` 仍记录失败状态，检查单阶段输出的 `.failed` 或完整分析的 `.failed()`） |
| `max_depth` | `usize` | `48` | `Q3R001` | 表达式树高度上限可调高。解析器递归上限为 `min(max_depth, 48)`，校准块嵌套上限为 `max_depth.clamp(1, 256)` |
| `max_nodes` | `usize` | `125_000` | `Q3R001` | 单文件最大 AST 节点数（`stmts + exprs + switch cases + annotations`） |
| `max_steps` | `usize` | `2_000_000` | `Q3R001` | 解析器工作步数上限（推进 token 与跳过 trivia 均计步） |

---

## 2. `StdlibPolicy`

控制精确路径 `"stdgates.inc"` 的解析优先级（`Default` 为 `BuiltinFirst`）。

| 变体 | 说明 |
| :--- | :--- |
| `StdlibPolicy::BuiltinFirst`（默认） | 优先使用内置 `stdgates.inc`（不调用宿主 resolver） |
| `StdlibPolicy::ExternalFirst` | 先查宿主 resolver；仅在返回 `IncludeError::NotFound` 时回退到内置库 |
| `StdlibPolicy::Disabled` | 禁用内置库，完全交由宿主 resolver 处理 |

---

## 3. `AnalyzeOptions`

聚合 `expand*` 与 `analyze_with_options` / `analyze_with_id` 的跨文件展开与语义分析预算。

| 字段 | 类型 | 默认值 | 超限时触发 | 说明 |
| :--- | :--- | :---: | :---: | :--- |
| `parse` | `ParseOptions` | `ParseOptions::default()` | — | 单文件语法限制与整次请求的诊断条数上限 |
| `stdlib` | `StdlibPolicy` | `StdlibPolicy::BuiltinFirst` | — | 内置 `stdgates.inc` 解析策略 |
| `max_files` | `usize` | `128` | `Q3R001` | 最多允许的不同规范文件数 |
| `max_include_depth` | `usize` | `32` | `Q3R001` | 最大 `include` 嵌套层数 |
| `max_resolutions` | `usize` | `1_024` | `Q3R001` | 最多调用宿主 `IncludeResolver` 的次数 |
| `max_unique_bytes` | `usize` | `8 * 1024 * 1024`（8 MiB） | `Q3R001` | 所有不同文件的累计去重字节上限 |
| `max_expanded_bytes` | `usize` | `16 * 1024 * 1024`（16 MiB） | `Q3R001` | 展开过程中累计访问的总字节上限（含缓存命中） |
| `max_expanded_nodes` | `usize` | `1_000_000` | `Q3R001` | 所有展开实例的累计 `tokens + stmts + exprs` 上限 |
| `max_work` | `usize` | `2_000_000` | `Q3R001` | 语义绑定、常量求值、视图构造与重叠检查的工作量上限 |
| `dynamic_qubit_indices` | `bool` | `false` | — | 允许运行期量子下标，并将越界/非零步长/重叠义务记入 `runtime_checks` |
| `max_width` | `usize` | `1_000_000` | `Q3R001` | 单个寄存器、数组总元素数、比特串或存储视图的最大宽度 |
| `max_broadcast` | `usize` | `1_000_000` | `Q3R001` | 单次门调用广播的最大泳道数 |

---

## 4. `EmitOptions`

控制 `emit_program_with_options` 与 `emit_resolved` 的行为。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- |
| `inline_includes` | `bool` | `false` | 仅对 `emit_resolved` 生效；`true` 时内联用户 `include` 到单文件输出 |
| `preserve_stdlib_include` | `bool` | `true` | 内联模式下保留 `include "stdgates.inc";`；设为 `false` 遇到内置标准库时返回 `EmitError` |
| `max_bytes` | `usize` | `4 * 1024 * 1024`（4 MiB） | 输出 UTF-8 字节上限（内部钳制为不超过 `ParseOptions::default().max_bytes`） |

---

## 5. `LowerOptions`

控制 `to_ir_with_options`（OpenQASM 3 → IR）。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- |
| `assume_zeroed_qubits` | `bool` | `false` | `true` 时假设所有逻辑与物理量子位在入口已为零态；经典 `bit`/`bit[N]` 仍需显式初始化 |
| `max_work` | `usize` | `4_000_000` | 下沉和最终 IR 校验分别使用该预算（下沉超限报 `Q3R001`，IR 校验超限可报 `IR001`） |
| `max_ops` | `usize` | `1_000_000` | 广播展开后的累计指令上限；最终 IR 校验也使用该上限（超限报 `Q3R001` 或 `IR001`） |

---

## 6. `LiftOptions` 与 `LiftInput`

控制 `from_ir_with_options`（IR → OpenQASM 3）。

| 字段 | 类型 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- |
| `version` | `Version` | `Version::new(3, 0)` | 目标输出版本（仅支持 `3.0` 或 `3.1`，其他版本报 `Q3C001`） |
| `input` | `LiftInput` | `LiftInput::RequireReset` | `RequireReset`（证明全路径 `reset`，否则 `Q3C002`）、`HostPrepared`（跳过证明，不插 `reset`）、`ResetToZero`（入口前自动插 `reset`） |
| `max_bytes` | `usize` | `4 * 1024 * 1024`（4 MiB） | 生成源码的最大 UTF-8 字节上限（超限报 `Q3R001`） |
| `max_work` | `usize` | `10_000_000` | IR 预校验和导出分别使用该工作量预算（预校验超限可报 `IR001`，导出超限报 `Q3R001`） |

---

## 7. 诊断渲染选项（`RenderOptions`）

`qasmkit::common::RenderOptions` 与 QASM 2 共享，详见 [QASM 2 配置项速查表中的 `RenderOptions` 章节](../qasm2/options-reference.md#8-renderoptionsqasmkitcommon)。

---

## 相关文档

- 查看各配置项关联的错误码：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解 3.0 与 3.1 的行为差异和实现上限：[规范兼容性与实现边界](./compatibility.md)
