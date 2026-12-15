# qasmkit-qasm2

`qasmkit-qasm2` 是独立的 OpenQASM 2.0 前端，提供手写词法/语法分析（带错误恢复）、`include` 展开、语义校验、规范源码生成，以及与 `qasmkit-ir` 的双向转换。

## 核心能力

- **一站式分析**：`analyze` 与 `analyze_with_options` 自动完成解析、标准库/自定义 `include` 展开与语义校验，并保留结构化诊断。
- **内嵌 `qelib1.inc` 与可配置严格模式**：默认内嵌论文规范版 `qelib1.inc`，支持严格预设（`AnalyzeOptions::strict()`）与宽松预设（`AnalyzeOptions::relaxed()`），并可通过 `IncludeResolver` 注入自定义包含文件。
- **与 IR 双向转换**：`VerifiedProgram::to_ir` 支持广播展开与标准门识别；`from_ir` 支持将 `VerifiedIr` 导回 OpenQASM 2.0 并用 `emit_program` 生成规范源码。

## 安装

```sh
cargo add qasmkit-qasm2 qasmkit-common
```

## 基础用法

### 解析、检查并转换到 IR

```rust
use qasmkit_common::RenderOptions;
use qasmkit_qasm2::{self as qasm2, StdlibRecognition, ToIrOptions};

let src = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

let out = qasm2::analyze("bell.qasm", src);
let verified = match out.verified() {
    Some(v) => v,
    None => {
        eprintln!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
        return;
    }
};

assert_eq!(verified.total_qubits(), 2);
assert_eq!(verified.total_clbits(), 2);

let mut to_ir = ToIrOptions::default();
to_ir.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
let ir = verified.to_ir(&to_ir).unwrap();
assert_eq!(ir.num_qubits(), 2);
```

### 使用严格模式与内存 `IncludeResolver`

```rust
use qasmkit_common::MemoryIncludeResolver;
use qasmkit_qasm2::{self as qasm2, AnalyzeOptions};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("custom.inc", "gate flip a { U(pi, 0, pi) a; }\n");

let src = r#"
OPENQASM 2.0;
include "custom.inc";
qreg q[1];
flip q[0];
"#;

let out = qasm2::analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::strict());
assert!(out.verified().is_some());
```

## 文档

- [读取与分析 OpenQASM 2](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/analyzing-circuits.md)
- [QASM 2 与 IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- [QASM 2 兼容性说明](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/compatibility.md)
- [Rust API 文档](https://docs.rs/qasmkit-qasm2)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-qasm2 (English)

`qasmkit-qasm2` is a standalone OpenQASM 2.0 frontend providing hand-written lexing and error-recovering parsing, `include` expansion, semantic analysis, canonical source emission, and bidirectional conversion with `qasmkit-ir`.

## Key Features

- **One-shot analysis**: `analyze` and `analyze_with_options` run lexing, parsing, `include` expansion, and semantic checks while preserving structured diagnostics.
- **Embedded `qelib1.inc` & presets**: Ships with embedded `qelib1.inc`, supports `AnalyzeOptions::strict()` and `AnalyzeOptions::relaxed()` presets, and accepts custom files via `IncludeResolver`.
- **Bidirectional IR conversion**: `VerifiedProgram::to_ir` handles broadcast expansion and stdlib gate recognition; `from_ir` and `emit_program` lift `VerifiedIr` back to canonical OpenQASM 2.0 source.

## Installation

```sh
cargo add qasmkit-qasm2 qasmkit-common
```

## Basic Usage

### Analyze and Lower to IR

```rust
use qasmkit_common::RenderOptions;
use qasmkit_qasm2::{self as qasm2, StdlibRecognition, ToIrOptions};

let src = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

let out = qasm2::analyze("bell.qasm", src);
let verified = match out.verified() {
    Some(v) => v,
    None => {
        eprintln!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
        return;
    }
};

assert_eq!(verified.total_qubits(), 2);
assert_eq!(verified.total_clbits(), 2);

let mut to_ir = ToIrOptions::default();
to_ir.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
let ir = verified.to_ir(&to_ir).unwrap();
assert_eq!(ir.num_qubits(), 2);
```

### Strict Mode with an In-Memory `IncludeResolver`

```rust
use qasmkit_common::MemoryIncludeResolver;
use qasmkit_qasm2::{self as qasm2, AnalyzeOptions};

let mut resolver = MemoryIncludeResolver::new();
resolver.insert("custom.inc", "gate flip a { U(pi, 0, pi) a; }\n");

let src = r#"
OPENQASM 2.0;
include "custom.inc";
qreg q[1];
flip q[0];
"#;

let out = qasm2::analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::strict());
assert!(out.verified().is_some());
```

## Documentation

- [Analyzing OpenQASM 2 Circuits](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/analyzing-circuits.md)
- [OpenQASM 2 and IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- [OpenQASM 2 Compatibility](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/compatibility.md)
- [Rust API Documentation](https://docs.rs/qasmkit-qasm2)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
