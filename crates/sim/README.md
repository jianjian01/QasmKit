# qasmkit-sim

`qasmkit-sim` 是独立的纯 Rust CPU 量子电路仿真库，零第三方依赖、`#![forbid(unsafe_code)]`，仅依赖 `qasmkit-common` 和 `qasmkit-ir`，不依赖具体语言前端，也不通过根库 `qasmkit` 重导出。

## 核心能力

- **态向量演化**：支持 `f64`（`Statevector`）与 `f32`（`Statevector32`）纯酉演化，保留完整全局相位。
- **Pauli 期望值**：无抽样误差的确定性计算，支持单计划与批量求值（`expectation` / `expectation_batch`）。
- **静态与动态采样**：静态电路一次演化多次抽样；含中途测量、复位或经典反馈的电路按独立轨迹执行，支持固定种子复现。
- **Clifford 稳定子采样**：基于紧凑 tableau 支持上百量子位 Clifford 电路的精确采样。
- **显式资源预算与参数扫描**：分配前预估并校验内存、输出和工作量上限；支持静态标准门原地参数绑定。

## 安装

```sh
cargo add qasmkit-sim
```

如需从 OpenQASM 源码导入，同时添加 `qasmkit`；如需直接构造 IR，添加 `qasmkit-ir` 和 `qasmkit-common`。

## 基础用法

### 直接操作 `Statevector`

```rust
use qasmkit_ir::StandardGate;
use qasmkit_sim::Statevector;

let mut state = Statevector::zero(2).unwrap();
state.apply(StandardGate::H, &[], &[0]).unwrap();
state.apply(StandardGate::Cx, &[], &[0, 1]).unwrap();

let probs = state.probabilities().unwrap();
assert!((probs[0b00] - 0.5).abs() < 1e-12);
assert!((probs[0b11] - 0.5).abs() < 1e-12);
```

### 编译 `VerifiedIr` 并运行带预算检查的采样

```rust
use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, GateTarget, IrBuilder, StandardGate, VerifyOptions};
use qasmkit_sim::{OutputKind, RunOptions, Simulator};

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
let ir = b.build_verified(&VerifyOptions::default()).unwrap();

let sim = Simulator::default();
let plan = sim.compile(&ir, OutputKind::Samples).unwrap();

let mut run = RunOptions::default();
run.shots = 1024;
run.seed = 42;
sim.estimate_run_resources(&plan, &run).unwrap().check().unwrap();

let result = sim.run(&plan, &run).unwrap();
let total: u64 = result.counts.iter().map(|(_, c)| *c).sum();
assert_eq!(total, 1024);
```

## 文档

- [CPU 仿真指南](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md)
- [Rust API 文档](https://docs.rs/qasmkit-sim)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-sim (English)

`qasmkit-sim` is a standalone, zero-dependency, `#![forbid(unsafe_code)]` pure-Rust CPU quantum circuit simulation library. It depends only on `qasmkit-common` and `qasmkit-ir`, has no dependency on specific language frontends, and is not re-exported by the root `qasmkit` crate.

## Key Features

- **Statevector evolution**: `f64` (`Statevector`) and `f32` (`Statevector32`) unitary evolution preserving full global phase.
- **Pauli expectation values**: Exact deterministic evaluation without shot noise, supporting single and batched plans (`expectation` / `expectation_batch`).
- **Static & dynamic sampling**: Single-evolution sampling for static circuits and per-shot trajectories for mid-circuit measurement, reset, and classical feedback, with deterministic seeding.
- **Clifford stabilizer sampling**: Compact tableau backend supporting exact sampling for 100+ qubit Clifford circuits.
- **Explicit resource budgets & parameter sweeps**: Pre-allocation memory, output, and work checks, plus in-place parameter binding for static standard gates.

## Installation

```sh
cargo add qasmkit-sim
```

Add `qasmkit` if importing from OpenQASM source, or `qasmkit-ir` and `qasmkit-common` if constructing IR directly.

## Basic Usage

### Direct `Statevector` Evolution

```rust
use qasmkit_ir::StandardGate;
use qasmkit_sim::Statevector;

let mut state = Statevector::zero(2).unwrap();
state.apply(StandardGate::H, &[], &[0]).unwrap();
state.apply(StandardGate::Cx, &[], &[0, 1]).unwrap();

let probs = state.probabilities().unwrap();
assert!((probs[0b00] - 0.5).abs() < 1e-12);
assert!((probs[0b11] - 0.5).abs() < 1e-12);
```

### Compile `VerifiedIr` and Run Budget-Checked Sampling

```rust
use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, GateTarget, IrBuilder, StandardGate, VerifyOptions};
use qasmkit_sim::{OutputKind, RunOptions, Simulator};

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
let ir = b.build_verified(&VerifyOptions::default()).unwrap();

let sim = Simulator::default();
let plan = sim.compile(&ir, OutputKind::Samples).unwrap();

let mut run = RunOptions::default();
run.shots = 1024;
run.seed = 42;
sim.estimate_run_resources(&plan, &run).unwrap().check().unwrap();

let result = sim.run(&plan, &run).unwrap();
let total: u64 = result.counts.iter().map(|(_, c)| *c).sum();
assert_eq!(total, 1024);
```

## Documentation

- [CPU Simulation Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md)
- [Rust API Documentation](https://docs.rs/qasmkit-sim)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
