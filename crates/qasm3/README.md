# qasmkit-qasm3

`qasmkit-qasm3` 是独立的 OpenQASM 3.0 / 3.1 前端，提供无损词法分析、带错误恢复的递归下降/Pratt 解析器、`include` 展开、类型与控制流检查、源码生成，以及可执行电路子集与 `qasmkit-ir` 之间的双向转换。

## 核心能力

- **完整语言前端分析**：覆盖子程序、循环、`switch`、数组、时序、脉冲/校准边界与 `const` 编译期求值；内置 `stdgates.inc`，自定义 `include` 通过 `IncludeResolver` 注入。
- **可执行电路子集转换**：`to_ir` / `to_ir_with_options` 将可执行子集（含门修饰符 `ctrl`/`negctrl`/`inv`/`pow`、`gphase`、测量复位与受限经典反馈 `if`）降级为 `VerifiedIr`，并验证明确初始化约束（`Q3C002`）。
- **源码生成与回升**：`from_ir` 将 `VerifiedIr` 回升为 OpenQASM 3.0 / 3.1 源码，支持单文件或展开后源码输出。

## 安装

```sh
cargo add qasmkit-qasm3 qasmkit-common
```

## 基础用法

### 分析 OpenQASM 3.1 并转换到 IR

```rust
use qasmkit_common::{RenderOptions, render_diagnostics_with};
use qasmkit_qasm3 as qasm3;

let src = r#"
OPENQASM 3.1;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("bell.qasm", src);
let verified = match out.verified() {
    Some(v) => v,
    None => {
        eprintln!(
            "{}",
            render_diagnostics_with(&out.diagnostics, &out.expansion().sources, &RenderOptions::rich())
        );
        return;
    }
};

let ir = qasm3::to_ir(verified).unwrap();
assert_eq!(ir.num_qubits(), 2);
```

### 假设零态输入（跳过显式 `reset`）

```rust
use qasmkit_qasm3::{self as qasm3, LowerOptions};

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
h q;
bit c = measure q;
"#;

let out = qasm3::analyze("zeroed.qasm", src);
let verified = out.verified().unwrap();

let mut opts = LowerOptions::default();
opts.assume_zeroed_qubits = true;
let ir = qasm3::to_ir_with_options(verified, &opts).unwrap();
assert_eq!(ir.num_qubits(), 1);
```

## 文档

- [读取与分析 OpenQASM 3](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/analyzing-circuits.md)
- [QASM 3 与 IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)
- [QASM 3 配置参考](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/options-reference.md)
- [Rust API 文档](https://docs.rs/qasmkit-qasm3)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-qasm3 (English)

`qasmkit-qasm3` is a standalone OpenQASM 3.0 / 3.1 frontend providing lossless lexing, an error-recovering recursive-descent/Pratt parser, `include` expansion, type and control-flow checking, source emission, and bidirectional conversion with `qasmkit-ir` for the executable circuit subset.

## Key Features

- **Broad language analysis**: Covers subroutines, loops, `switch`, arrays, timing, calibration boundaries, and compile-time `const` evaluation. Embeds `stdgates.inc` and accepts custom files via `IncludeResolver`.
- **Executable circuit IR lowering**: `to_ir` / `to_ir_with_options` lowers the executable subset (gate modifiers `ctrl`/`negctrl`/`inv`/`pow`, `gphase`, measurements/resets, and restricted classical feedback `if`) to `VerifiedIr` with definite-initialization checks (`Q3C002`).
- **Source lifting & emission**: `from_ir` lifts `VerifiedIr` back into OpenQASM 3.0 / 3.1 source.

## Installation

```sh
cargo add qasmkit-qasm3 qasmkit-common
```

## Basic Usage

### Analyze OpenQASM 3.1 and Lower to IR

```rust
use qasmkit_common::{RenderOptions, render_diagnostics_with};
use qasmkit_qasm3 as qasm3;

let src = r#"
OPENQASM 3.1;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("bell.qasm", src);
let verified = match out.verified() {
    Some(v) => v,
    None => {
        eprintln!(
            "{}",
            render_diagnostics_with(&out.diagnostics, &out.expansion().sources, &RenderOptions::rich())
        );
        return;
    }
};

let ir = qasm3::to_ir(verified).unwrap();
assert_eq!(ir.num_qubits(), 2);
```

### Assume Zero-Initialized Qubits (Skip Explicit `reset`)

```rust
use qasmkit_qasm3::{self as qasm3, LowerOptions};

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
h q;
bit c = measure q;
"#;

let out = qasm3::analyze("zeroed.qasm", src);
let verified = out.verified().unwrap();

let mut opts = LowerOptions::default();
opts.assume_zeroed_qubits = true;
let ir = qasm3::to_ir_with_options(verified, &opts).unwrap();
assert_eq!(ir.num_qubits(), 1);
```

## Documentation

- [Analyzing OpenQASM 3 Circuits](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/analyzing-circuits.md)
- [OpenQASM 3 and IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)
- [OpenQASM 3 Options Reference](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/options-reference.md)
- [Rust API Documentation](https://docs.rs/qasmkit-qasm3)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
