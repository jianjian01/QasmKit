# Include 机制与内置标准库（`stdgates.inc`）

与 OpenQASM 2 前端一样，`qasmkit::qasm3` 遵循**无文件系统强耦合**原则：库本身从不直接读写磁盘。本指南介绍内置 `stdgates.inc` 的 32 个标准门、`StdlibPolicy` 优先级控制、内存与自定义解析器，以及循环检测、一致性检查与展开预算。

---

## 1. 内置 `stdgates.inc` 标准门库

当源码包含精确路径 `include "stdgates.inc";` 时，`qasm3::analyze*` 默认通过内置数学模型提供 OpenQASM 3 标准门库，无需外部文件。

### `StdlibPolicy` 策略

通过 `AnalyzeOptions::stdlib` 在 3 种模式间切换：

| 策略 | 行为 |
| :--- | :--- |
| **`StdlibPolicy::BuiltinFirst`（默认）** | 优先使用内置 `stdgates.inc`，跳过宿主 `IncludeResolver` |
| **`StdlibPolicy::ExternalFirst`** | 先查询宿主 `IncludeResolver`；仅在返回 `IncludeError::NotFound` 时回退到内置 `stdgates.inc`（其他 I/O 或权限错误直接报 `Q3I002`） |
| **`StdlibPolicy::Disabled`** | 完全交由宿主 `IncludeResolver` 处理，不启用内置标准库 |

> **重要说明**：
> - 内置标准库仅对精确字面路径 `"stdgates.inc"` 生效（不拦截 `"./stdgates.inc"` 或 `"lib/stdgates.inc"`）。
> - 与 `qasm2` 内嵌文本不同，`qasm3::stdlib` 以结构化 `StandardGate` 数学分解建模（不暴露原始文本常量），因此语义阶段和 IR 转换无需重新解析文本即可直接获得精确矩阵与相位语义。
> - 如果你在 `ExternalFirst` 或 `Disabled` 模式下用自定义文件替换了 `"stdgates.inc"`，其中的门会作为普通用户 `gate` 处理，不再享有内置标准门的直通识别。

### 全部 32 个内置标准门

内置 `stdgates.inc` 在 OpenQASM 3.0 与 3.1 下均提供以下 32 个门（可通过 `StandardGate::decomposition(&angles)` 求取以弧度表示的 `GateDecomposition::U` 或 `GateDecomposition::Swap`）：

| 类别 | 门名称 | 参数数 | 量子位数 | 说明 |
| :--- | :--- | :---: | :---: | :--- |
| 单比特固定门 | `id`, `x`, `y`, `z`, `h`, `s`, `sdg`, `t`, `tdg`, `sx` | 0 | 1 | 基础 Pauli / Clifford / T / $\sqrt{X}$ 门 |
| 单比特参数门 | `p`, `phase`, `u1`, `rx`, `ry`, `rz` | 1 | 1 | `p`/`phase`/`u1` 同为相位门 |
| 通用单比特门 | `u2` (2), `u3` (3) | 2 / 3 | 1 | 保留 OpenQASM 3 规范定义的全局相位 |
| 双比特固定受控门 | `cx`, `CX`, `cy`, `cz`, `ch` | 0 | 2 | `CX` 按语言正文语义为标准 CNOT（非 $iX$） |
| 双比特参数受控门 | `cp`, `cphase`, `crx`, `cry`, `crz` | 1 | 2 | 受控相位与受控旋转门 |
| 四参数受控通用门 | `cu` | 4 | 2 | **3.0 与 3.1 相位不同**：3.0 相对 $U_{Q3}$ 相位为 $\gamma - \theta/2$，3.1 为 $\gamma$ |
| 交换与三比特门 | `swap` (2), `ccx` (3), `cswap` (3) | 0 | 2 / 3 | 交换门、Toffoli 与 Fredkin 门 |

> **3.0 vs 3.1 的 `cu` 相位差异**：OpenQASM 3.0 与 3.1 对 `cu(theta, phi, lambda, gamma)` 的规范定义存在 $\theta/2$ 的受控相位差异。`qasm3` 会根据根文件的有效版本号自动选择对应版本（`3.0` 或 `3.1`）的标准门定义。

---

## 2. 使用 `MemoryIncludeResolver` 与自定义解析器

`qasm3` 复用了 `qasmkit::common` 中的 `IncludeResolver`、`MemoryIncludeResolver`、`ChainIncludeResolver` 与 `NoopIncludeResolver`：

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm3::{self, AnalyzeOptions, StdlibPolicy};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert(
    "lib/bell.inc",
    "gate bell a, b { h a; cx a, b; }\n",
);

let main_src = r#"
OPENQASM 3.0;
include "stdgates.inc";
include "lib/bell.inc";
qubit[2] q;
bell q[0], q[1];
"#;

let mut opts = AnalyzeOptions::default();
opts.stdlib = StdlibPolicy::BuiltinFirst;

let out = qasm3::analyze_with_options("main.qasm", main_src, &resolver, &opts);
assert!(out.verified().is_some());
```

如果需要从本地磁盘加载，可直接复用与 QASM 2 相同的 `IncludeResolver` 实现（见 [QASM 2 Include 指南中的 `FsIncludeResolver` 示例](../qasm2/includes-and-stdlib.md#4-编写自定义本地磁盘-includeresolver)）。

### 使用 `analyze_with_id` 分离规范 ID 与显示名

当根文件的磁盘规范路径（用于相对路径查找、缓存与判环）与希望展示在诊断里的文件名不同时，使用 `analyze_with_id`：

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm3::{self, AnalyzeOptions};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("pkg/helpers.inc", "gate my_x q { x q; }");

let out = qasm3::analyze_with_id(
    "pkg/main.qasm",        // 规范 ID（作为相对 include 的 requester_id 与判环键）
    "main.qasm",            // 诊断显示名
    "OPENQASM 3.0;\ninclude \"stdgates.inc\";\ninclude \"helpers.inc\";\nqubit q;\nmy_x q;\n",
    &resolver,
    &AnalyzeOptions::default(),
);
assert!(out.verified().is_some());
```

---

## 3. 展开语义：版本继承、缓存、判环与一致性

独立调用 `qasm3::expand` / `qasm3::expand_with_id` 或通过 `analyze*` 触发的展开阶段具有以下行为：

1. **仅允许顶层 `include`**：`include` 必须出现在全局作用域；嵌套在块、门体或子程序内的 `include` 会在语义阶段报 `Q3S003`。
2. **继承根文件版本**：所有被引入文件按无头片段（`parse_include`）解析，自动继承根文件的有效版本（`3.0` 或 `3.1`），并且不允许自带 `OPENQASM` 版本头（否则报 `Q3V005`）。
3. **按规范 ID 缓存与重复展开**：同一 `ResolvedInclude.id` 的源码只解析一次并缓存在 `ExpansionOutput::files` 中；每次 `include` 出现都会创建一条新的 `Expansion` 实例并按源码插入点展开其语句。
4. **内容一致性检查（`Q3I003`）**：如果同一规范 ID 在后续解析中返回了不同的文本内容，立即报错 `Q3I003`，避免缓存污染。
5. **循环检测（`Q3I001`）**：基于当前活跃展开栈的规范 ID 判环，报错时附带 `"cycle closes here"` 与 `"first entered here"` 双标签。
6. **引入链诊断标签**：来自被引入文件的语法与语义诊断会自动附加沿 `Expansion::parent` 回溯的 `"included here"` 次级标签，便于快速定位跨文件错误。

---

## 4. 展开安全预算

为防止恶意菱形依赖或超大文件导致内存/时间耗尽，`AnalyzeOptions` 对展开阶段施加了多维预算（超限均报 `Q3R001` 并停止继续展开）：

| 预算字段 | 默认值 | 说明 |
| :--- | :---: | :--- |
| `max_files` | `128` | 最多允许的不同规范文件数 |
| `max_include_depth` | `32` | 最大 `include` 嵌套深度（使用显式栈迭代，不会 Rust 爆栈） |
| `max_resolutions` | `1_024` | 最多调用宿主 `IncludeResolver::resolve` 的次数 |
| `max_unique_bytes` | `8 MiB` | 所有不同文件的去重总字节数上限 |
| `max_expanded_bytes` | `16 MiB` | 累计访问的展开字节数上限（**计入缓存命中**） |
| `max_expanded_nodes` | `1_000_000` | 所有展开实例的累计 `tokens + stmts + exprs` 上限 |
| `parse.max_bytes` | `4 MiB` | 单个文件最大字节数（同时受 `u32::MAX` 限制） |

---

## 相关文档

- 查看 `AnalyzeOptions` 与 `StdlibPolicy` 完整字段：[配置项速查表](./options-reference.md)
- 查看 `Q3I001`–`Q3I003` 与 `Q3R001` 详情：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解内置 `stdgates.inc` 在 IR 转换中的映射：[QASM 3 与 IR 双向转换](./ir-conversion.md)
