# Include 机制与内置标准库（`qelib1.inc`）

QasmKit 遵循**无文件系统强耦合**原则：库本身不会自动读取磁盘。本指南介绍如何选用内置 `qelib1.inc` 变体、使用内存解析器、编写自定义磁盘解析器，以及配置循环检测和展开预算。

---

## 1. 内置 `qelib1.inc` 标准门库

当源码写 `include "qelib1.inc";` 时，`analyze` / `analyze_with_options` 默认通过内置 `Qelib1Resolver` 提供标准门定义，无需在磁盘上放置任何文件。

通过 `AnalyzeOptions::with_qelib1(...)` 可在 3 种模式间切换：

| 选项 | 说明 | 门数量 | 规范 ID |
| :--- | :--- | :---: | :--- |
| **`Qelib1::Spec`（默认）** | arXiv:1707.03429 §3.1 论文原版标准头（含 `u3`、`u2`、`u1`、`cx`、`id`、`x`、`y`、`z`、`h`、`s`、`sdg`、`t`、`tdg`、`rx`、`ry`、`rz`、`cz`、`cy`、`ch`、`ccx`、`crz`、`cu1`、`cu3`） | 23 门 | `builtin:qasm2/qelib1_spec.inc` |
| **`Qelib1::QiskitLegacy`** | Qiskit 传统 `qelib1.inc`，在 23 门基础上补充 19 个常用扩展门（`u0`、`u`、`p`、`sx`、`sxdg`、`swap`、`cswap`、`crx`、`cry`、`cp`、`csx`、`cu`、`rxx`、`rzz`、`rccx`、`rc3x`、`c3x`、`c3sqrtx`、`c4x`） | 42 门 | `builtin:qasm2/qelib1_qiskit_legacy.inc` |
| **`Qelib1::None`** | 不提供内置 `qelib1.inc`，所有 `include` 均交给你的 `resolver` 处理 | 0 | — |

> **关键差异提示**：
> 1. 如果你的电路来自 Qiskit 并调用了 `swap`、`cswap`、`p`、`sx`、`rzz` 等门，请显式启用 `AnalyzeOptions::default().with_qelib1(Qelib1::QiskitLegacy)`。
> 2. `Qelib1::Spec` 与 `Qelib1::QiskitLegacy` 在 `cu3` 分解上对应不同的 `U` 矩阵相位约定（论文 Eq. (2) 的 $SU(2)$ 约定 vs Qiskit 实首元 `U` 约定）；详见 [规范兼容性与差异](./compatibility.md#2-qelib1inc-门集与-u-相位约定)。
> 3. 内置 `Qelib1Resolver` 仅对精确小写的 `"qelib1.inc"` 生效，不会拦截 `"./qelib1.inc"` 或 `"dir/qelib1.inc"`。
>
> 转换为 IR 时，库门默认仍保留为复合门。`StdlibRecognition::VerifiedQelib1` 只会识别具有内部可信来源且定义闭包逐项匹配的内嵌库门；用户 resolver 提供相同文本不会取得该信任。详见 [QASM 2 与 IR 双向转换](./ir-conversion.md#4-qelib1inc-标准门识别)。

### 覆盖内置 `qelib1.inc`：`Qelib1Precedence`

- `Qelib1Precedence::BuiltinFirst`（默认）：先查内置 `qelib1.inc`，未命中再查调用方传入的 `resolver`。
- `Qelib1Precedence::UserFirst`：先查调用方 `resolver`，只有返回 `IncludeError::NotFound` 时才回退到内置 `qelib1.inc`。如果你想用自定义版本覆盖 `qelib1.inc`，设为 `UserFirst` 即可：

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm2::{self, AnalyzeOptions, Qelib1Precedence};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("qelib1.inc", "gate h a { U(pi/2, 0, pi) a; }");

let opts = AnalyzeOptions::strict()
    .with_qelib1_precedence(Qelib1Precedence::UserFirst);
let out = qasm2::analyze_with_options(
    "main.qasm",
    "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nh q[0];\n",
    &resolver,
    &opts,
);
assert!(out.verified().is_some());
```

---

## 2. 使用内置内存解析器：`MemoryIncludeResolver`

测试、WASM、Web IDE 或多文件内存项目可直接使用 `qasmkit::common::MemoryIncludeResolver`：

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm2::{self, AnalyzeOptions};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("lib/common.inc", "gate my_x a { U(pi, 0, pi) a; }");
resolver.insert("lib/bell.inc", "include \"common.inc\";\ngate bell a, b { h a; cx a, b; }");

let main_src = r#"
OPENQASM 2.0;
include "qelib1.inc";
include "lib/bell.inc";
qreg q[2];
bell q[0], q[1];
my_x q[0];
"#;

let out = qasm2::analyze_with_options(
    "main.qasm",
    main_src,
    &resolver,
    &AnalyzeOptions::strict(),
);
assert!(out.verified().is_some());
```

### `MemoryIncludeResolver` 路径查找规则

1. **相对请求者优先**：若 `path` 不是绝对路径（不以 `/` 开头且不含 `scheme://`），且 `requester_id` 包含父目录（如 `lib/bell.inc` 的 `lib`），优先查找 `lib/<path>`。
2. **裸相对路径回退根表**：像 `common.inc` 或 `sub/part.inc` 这样不含 `.` / `..` 段的路径，若在请求者目录未命中，会回退到根表查找；而显式包含 `.` / `..` 段的路径（如 `./part.inc`、`../part.inc`）**不会**静默越界回退到根表。
3. **路径规范化与别名**：`insert` 会规范化 `/`-分隔路径（保留 `scheme://authority` 前缀与目录尾斜杠）；如需让多个请求路径映射到同一个规范文件 ID（用于准确检测循环或去重），可使用 `insert_resolved(request_path, ResolvedInclude::new(id, display_name, content))`。
4. **增删改查辅助**：提供 `get`、`contains`、`remove`、`clear`、`iter`、`len`、`is_empty`。

> **避坑提示**：配合 `MemoryIncludeResolver` 调用 `analyze_with_options` 时，根文件名 `source_name` 请传入与 resolver 规范化形式一致的路径（例如 `"main.qasm"` 而非 `"./main.qasm"`），以确保 `main.qasm -> a.inc -> main.qasm` 在第一跳就能准确触发循环检测 `Q2I002`。

---

## 3. 组合多个解析器：`ChainIncludeResolver`

使用 `ChainIncludeResolver` 按顺序串联多个解析器：

```rust
use qasmkit::common::{ChainIncludeResolver, MemoryIncludeResolver};
use qasmkit::qasm2::{Qelib1, Qelib1Resolver};

let mut project_files = MemoryIncludeResolver::new();
project_files.insert("custom.inc", "gate my_z a { U(0, 0, pi) a; }");

let chain = ChainIncludeResolver::new()
    .with(&project_files)
    .with(Qelib1Resolver::new(Qelib1::Spec));
assert_eq!(chain.len(), 2);
```

> **重要**：`ChainIncludeResolver` 仅在前一个解析器返回 `IncludeError::NotFound` 时才会继续查下一个解析器；遇到 `PermissionDenied`、`InvalidPath` 或 `Other` 会立即中止并透传错误，避免掩盖真实故障。

---

## 4. 编写自定义本地磁盘 `IncludeResolver`

在 CLI 或桌面编译器中，可以非常容易地为本地目录实现 `IncludeResolver`：

```rust
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use qasmkit::common::{IncludeError, IncludeResolver, ResolvedInclude};

struct FsIncludeResolver {
    search_dirs: Vec<PathBuf>,
}

impl IncludeResolver for FsIncludeResolver {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        let mut candidates = Vec::new();
        if let Some(req_dir) = requester_id.and_then(|id| Path::new(id).parent()) {
            if !req_dir.as_os_str().is_empty() {
                candidates.push(req_dir.join(path));
            }
        }
        for dir in &self.search_dirs {
            candidates.push(dir.join(path));
        }

        for candidate in candidates {
            match fs::read_to_string(&candidate) {
                Ok(content) => {
                    // 使用 canonicalize 生成稳定的规范 ID，确保符号链接与相对别名准确去重和判环
                    let canonical = fs::canonicalize(&candidate).unwrap_or(candidate.clone());
                    let id = canonical.to_string_lossy().into_owned();
                    let display = candidate.to_string_lossy().into_owned();
                    return Ok(ResolvedInclude::new(id, display, content));
                }
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                    return Err(IncludeError::PermissionDenied {
                        path: path.to_owned(),
                        detail: err.to_string(),
                    });
                }
                Err(err) => {
                    return Err(IncludeError::Other {
                        path: path.to_owned(),
                        detail: err.to_string(),
                    });
                }
            }
        }

        Err(IncludeError::NotFound {
            path: path.to_owned(),
        })
    }
}
```

---

## 5. 循环检测、重复引入去重与展开预算

一站式分析先从 `ParseOptions::max_tokens` 扣除根文件用量，再用剩余额度扫描新引入的文件。相同规范 ID 命中解析缓存时，即使再次展开，也不会重复扣除 token。超限时报告 `Q2L010` 并停止展开。单独调用 `expand` 时，根文件已经解析完毕，传入的 token 额度仅用于引入文件。

`ExpandOptions` 另行控制展开预算与去重策略。

- **循环检测（`Q2I002`）**：按 `ResolvedInclude.id` 判定当前活跃展开栈上的循环。不同目录的同名文件（如 `dir_a/part.inc` 与 `dir_b/part.inc`）拥有不同 ID，**不会**误报循环；同一文件的不同路径别名（如 `a.inc` 与 `./a.inc`）映射到同一 ID，能准确报错。
- **展开去重（`deduplicate_includes`，默认 `false`）**：
  - OpenQASM 2 默认按纯文本内联展开。若项目中多个子文件各自写了 `include "qelib1.inc";`，默认会在第二次展开时触发重复门定义 `Q2S002`。
  - 将 `ExpandOptions::default().with_deduplicate_includes(true)` 开启后，同一规范 `id` 只展开一次，后续被跳过的引入不再扣减 `max_included_files` 预算，但仍会在 `include_edges` 中记录依赖边（便于 LSP 跳转与依赖图分析）。
- **身份冲突（`Q2I005`）** 同一规范 ID 的文本和来源必须一致。已缓存文件再次出现时，先检查冲突，再判断循环与去重。
- **展开预算**
  - `max_include_directives`（默认 `4_096`）限制全部指令尝试，包括失败和去重的尝试，超限报告 `Q2I004`。
  - `max_resolved_bytes`（默认 64 MiB）累计成功解析返回的内容字节数，包括重复、循环和身份冲突的文件，超限报告 `Q2I004`。
  - `max_diagnostics`（默认 `1_024`）限制展开及引入文件解析所保留的诊断。警告占满额度时，首个错误替换最后一条警告。即使额度为零，仍保留首个错误。
  - `max_depth`（默认 `64`）：超限时报错 `Q2I003`；内部采用显式堆栈迭代展开，不会触发 Rust 调用栈溢出。
  - `max_included_files`（默认 `256`）：超限时报错 `Q2I004`。
  - `max_expanded_statements`（默认 `100_000`）：统计来自被引入文件的累计 AST 权重（**根文件语句不计入此预算**，无 `include` 的超大单文件电路不会被误拦），防止菱形依赖和重复引入大 `gate` 体的指数级放大。

---

## 相关文档

- 查看 `ExpandOptions` 与 `AnalyzeOptions` 全部默认值：[配置项速查表](./options-reference.md)
- 查看 `Q2I001`–`Q2I005` 详情：[诊断码与错误速查表](./diagnostics-reference.md)
- 了解与 Qiskit / QDK 的 `include` 查找顺序差异：[规范兼容性与差异](./compatibility.md)
