# qasmkit-ir

`qasmkit-ir` 是 QasmKit 的语言无关电路中间表示（IR），仅依赖 `qasmkit-common`，不依赖具体语言前端，可直接嵌入量子 SDK、编译器或仿真器。

## 核心能力

- **三层模型**：使用 `IrBuilder` / `BlockBuilder` 增量构造电路，`IrProgram` 表示扁平表结构，`VerifiedIr` 作为不可变已校验凭证交给下游分析与后端。
- **结构与语义校验**：检查所有权唯一性、控制流与表达式无环、门递归、重复量子位、资源预算与算术边界。
- **分析与能力分级**：通过 `analyze_stats` 获取操作数、门分布与逻辑深度（`Exact` / `Dynamic`），通过 `IrCapabilities` 与 `IrProfile`（`PureUnitary`、`Static`、`DynamicFeedback`、`FullHybrid`）判断后端兼容性。
- **门内联与基集分解**：使用 `inline_gates` 展开复合门，或将电路分解到目标标准门基集（如 `u,cx`）。

## 安装

```sh
cargo add qasmkit-ir qasmkit-common
```

## 基础用法

### 用 `IrBuilder` 构造、校验并统计 Bell 电路

```rust
use qasmkit_common::Span;
use qasmkit_ir::{
    ClbitRef, DepthEstimate, GateTarget, IrBuilder, IrProfile, StandardGate, VerifyOptions,
    analyze_stats,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();

let q = b.add_qreg("q", 2, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let q1 = b.qubit(q, 1, s).unwrap();
let c = b.add_bit_reg("c", 2, s).unwrap();

b.entry()
    .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s)
    .unwrap()
    .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s)
    .unwrap()
    .measure(q0, Some(ClbitRef::new(c, 0)), s)
    .unwrap()
    .measure(q1, Some(ClbitRef::new(c, 1)), s)
    .unwrap();

let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
assert_eq!(circuit.num_qubits(), 2);
assert_eq!(circuit.profile(), IrProfile::Static);

let stats = analyze_stats(&circuit, &Default::default()).unwrap();
assert_eq!(stats.measure_count, 2);
assert_eq!(stats.depth, DepthEstimate::Exact(3));
```

### 将电路分解到 `{U, CX}` 基集

```rust
use qasmkit_common::Span;
use qasmkit_ir::{
    GateTarget, InlineBasis, InlineOptions, IrBuilder, StandardGate, VerifyOptions, inline_gates,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();
let q = b.add_qreg("q", 2, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let q1 = b.qubit(q, 1, s).unwrap();
b.entry()
    .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s)
    .unwrap()
    .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s)
    .unwrap();

let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
let mut opts = InlineOptions::default();
opts.basis = InlineBasis::UniversalUCx;
let decomposed = inline_gates(&circuit, &opts).unwrap();
assert_eq!(decomposed.num_qubits(), 2);
```

## 文档

- [IR 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md)
- [Rust API 文档](https://docs.rs/qasmkit-ir)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-ir (English)

`qasmkit-ir` is QasmKit's language-independent circuit Intermediate Representation (IR). It depends only on `qasmkit-common` with no dependency on language frontends, making it easy to embed directly into quantum SDKs, compilers, or simulators.

## Key Features

- **Three-layer model**: Construct circuits incrementally with `IrBuilder` / `BlockBuilder`, inspect flat tables via `IrProgram`, and pass immutable `VerifiedIr` handles to downstream analysis and backends.
- **Structural and semantic verification**: Checks unique ownership, acyclicity, gate recursion, duplicate qubits, resource budgets, and arithmetic bounds.
- **Statistics and capability profiles**: Query gate counts and logical depth (`Exact` / `Dynamic`) via `analyze_stats`, and classify backend compatibility via `IrCapabilities` and `IrProfile` (`PureUnitary`, `Static`, `DynamicFeedback`, `FullHybrid`).
- **Gate inlining and basis decomposition**: Expand composite gates or decompose into target standard gate bases (such as `U` + `CX`) via `inline_gates`.

## Installation

```sh
cargo add qasmkit-ir qasmkit-common
```

## Basic Usage

### Build, Verify, and Analyze a Bell Circuit with `IrBuilder`

```rust
use qasmkit_common::Span;
use qasmkit_ir::{
    ClbitRef, DepthEstimate, GateTarget, IrBuilder, IrProfile, StandardGate, VerifyOptions,
    analyze_stats,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();

let q = b.add_qreg("q", 2, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let q1 = b.qubit(q, 1, s).unwrap();
let c = b.add_bit_reg("c", 2, s).unwrap();

b.entry()
    .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s)
    .unwrap()
    .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s)
    .unwrap()
    .measure(q0, Some(ClbitRef::new(c, 0)), s)
    .unwrap()
    .measure(q1, Some(ClbitRef::new(c, 1)), s)
    .unwrap();

let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
assert_eq!(circuit.num_qubits(), 2);
assert_eq!(circuit.profile(), IrProfile::Static);

let stats = analyze_stats(&circuit, &Default::default()).unwrap();
assert_eq!(stats.measure_count, 2);
assert_eq!(stats.depth, DepthEstimate::Exact(3));
```

### Decompose a Circuit to the `{U, CX}` Basis

```rust
use qasmkit_common::Span;
use qasmkit_ir::{
    GateTarget, InlineBasis, InlineOptions, IrBuilder, StandardGate, VerifyOptions, inline_gates,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();
let q = b.add_qreg("q", 2, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let q1 = b.qubit(q, 1, s).unwrap();
b.entry()
    .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s)
    .unwrap()
    .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s)
    .unwrap();

let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
let mut opts = InlineOptions::default();
opts.basis = InlineBasis::UniversalUCx;
let decomposed = inline_gates(&circuit, &opts).unwrap();
assert_eq!(decomposed.num_qubits(), 2);
```

## Documentation

- [IR Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md)
- [Rust API Documentation](https://docs.rs/qasmkit-ir)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
