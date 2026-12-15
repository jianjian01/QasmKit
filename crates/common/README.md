# qasmkit-common

`qasmkit-common` 提供 QasmKit 各语言前端和 IR 共享的版本无关基础原语，无第三方依赖。

它是 [QasmKit](https://github.com/jianjian01/QasmKit) 工作区的一部分。

## 核心能力

- **源码管理与定位**：`SourceMap`、`SourceFile`、`Span`、`LineCol`（1-based 行列号）和 LSP 兼容的 `Utf16Position`（0-based UTF-16 坐标），统一处理 LF / CRLF / CR 换行。
- **结构化诊断与渲染**：`Diagnostic`、`Label`、`Severity`、`RenderOptions` 与 `render_diagnostics_with`，支持类 rustc 风格的纯文本或 ANSI 彩色诊断输出。
- **无文件系统耦合的 `include` 抽象**：`IncludeResolver`、`MemoryIncludeResolver`、`ChainIncludeResolver`、`NoopIncludeResolver`，便于在 WASM、内存测试或自定义虚拟文件系统中使用。
- **版本与大整数**：轻量级 `Version` 表示以及任意宽无符号整数 `UnsignedInt`（用于大位宽经典寄存器比较）。

## 安装

```sh
cargo add qasmkit-common
```

## 基础用法

### 源码定位与诊断渲染

```rust
use qasmkit_common::{Diagnostic, RenderOptions, SourceMap, Span};

let mut sources = SourceMap::new();
let id = sources
    .add_file("bell.qasm", "OPENQASM 2.0;\nqreg q[2];\n")
    .unwrap();
let span = Span::new(id, 14, 24);

let pos = sources.line_col(span).unwrap();
assert_eq!((pos.line, pos.column), (2, 1));
assert_eq!(sources.slice(span), Some("qreg q[2];"));

let diag = Diagnostic::warning("example warning")
    .with_code("EX001")
    .with_primary_label(span, "declared here");
let rendered = diag.render_with(&sources, &RenderOptions::rich());
assert!(rendered.contains("warning[EX001]: example warning"));
```

### 内存虚拟 `include` 解析器

```rust
use qasmkit_common::{IncludeResolver, MemoryIncludeResolver};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("custom.inc", "gate my_h a { U(pi/2, 0, pi) a; }\n");

let resolved = resolver.resolve("custom.inc", None).unwrap();
assert!(resolved.content.contains("gate my_h"));
```

## 文档

- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [Rust API 文档](https://docs.rs/qasmkit-common)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-common (English)

`qasmkit-common` provides the zero-dependency, version-agnostic foundational primitives shared across QasmKit language frontends and IR.

It is part of the [QasmKit](https://github.com/jianjian01/QasmKit) workspace.

## Key Features

- **Source storage and spans**: `SourceMap`, `SourceFile`, `Span`, 1-based `LineCol`, and LSP-ready 0-based `Utf16Position` with unified LF / CRLF / CR line indexing.
- **Structured diagnostics**: `Diagnostic`, `Label`, `Severity`, `RenderOptions`, and `render_diagnostics_with` for rustc-style plain or ANSI-colored diagnostic rendering.
- **Filesystem-free `include` resolution**: `IncludeResolver`, `MemoryIncludeResolver`, `ChainIncludeResolver`, and `NoopIncludeResolver` for WASM, in-memory testing, and virtual filesystems.
- **Versions and big integers**: Lightweight `Version` representation and arbitrary-width `UnsignedInt` for wide classical register comparisons.

## Installation

```sh
cargo add qasmkit-common
```

## Basic Usage

### Source Spans and Diagnostic Rendering

```rust
use qasmkit_common::{Diagnostic, RenderOptions, SourceMap, Span};

let mut sources = SourceMap::new();
let id = sources
    .add_file("bell.qasm", "OPENQASM 2.0;\nqreg q[2];\n")
    .unwrap();
let span = Span::new(id, 14, 24);

let pos = sources.line_col(span).unwrap();
assert_eq!((pos.line, pos.column), (2, 1));
assert_eq!(sources.slice(span), Some("qreg q[2];"));

let diag = Diagnostic::warning("example warning")
    .with_code("EX001")
    .with_primary_label(span, "declared here");
let rendered = diag.render_with(&sources, &RenderOptions::rich());
assert!(rendered.contains("warning[EX001]: example warning"));
```

### In-Memory `include` Resolver

```rust
use qasmkit_common::{IncludeResolver, MemoryIncludeResolver};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("custom.inc", "gate my_h a { U(pi/2, 0, pi) a; }\n");

let resolved = resolver.resolve("custom.inc", None).unwrap();
assert!(resolved.content.contains("gate my_h"));
```

## Documentation

- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [Rust API Documentation](https://docs.rs/qasmkit-common)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
