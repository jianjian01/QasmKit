# CPU 仿真、采样与参数扫描（`qasmkit-sim`）

`qasmkit-sim` 是 QasmKit workspace 中独立的纯 Rust CPU 仿真库，零第三方依赖、`#![forbid(unsafe_code)]`、无文件系统强耦合，面向已校验的 [`VerifiedIr`](./ir.md) 提供：

- **纯酉态向量演化**：单精度（`f32`）与双精度（`f64`），保留完整全局相位。
- **Pauli 期望值计算**：无抽样误差的确定性归约，支持单计划与批量并行求值。
- **静态与动态测量采样**：静态电路一次演化多次抽样；含中途测量、有效复位或经典反馈的动态电路按独立轨迹执行。
- **大宽度 Clifford 稳定子采样**：基于紧凑 tableau 支持上百量子位 Clifford 电路的精确采样。
- **参数扫描与显式资源预算**：原地更新静态标准门参数，所有路径均可在分配前预估并校验内存、输出和工作量上限。

> **独立依赖**：门面库 `qasmkit` **不会**重导出 `qasmkit-sim`，需要仿真能力时请单独在 `Cargo.toml` 中添加依赖。

---

## 1. 添加依赖与整体流程

在 `Cargo.toml` 中添加 `qasmkit-sim`（若同时从 OpenQASM 2 或 3 源码导入，一并添加 `qasmkit`；若直接构造 IR，可改为依赖 `qasmkit-common` 和 `qasmkit-ir`）：

```toml
[dependencies]
qasmkit = { path = "/path/to/qasmkit" }
qasmkit-sim = { path = "/path/to/qasmkit/crates/sim" }
```

将示例里的路径替换为本地源码检出位置。项目的 Rust 版本要求见 [Rust 快速上手](./getting-started.md)。

典型执行流程如下：

```text
OpenQASM 2 / OpenQASM 3 源码 / IrBuilder
  │  qasm2::analyze → to_ir  /  qasm3::analyze → to_ir  /  IrBuilder::build_verified
  ▼
VerifiedIr（不可变已校验电路）
  │  Simulator::compile(ir, OutputKind)
  ▼
ExecutionPlan（拥有所有权、可多次复用，可立即释放 VerifiedIr）
  │  estimate_resources / estimate_run_resources / estimate_expectation_resources
  ▼
ResourceEstimate::check()（分配前统一检查双端限额）
  │
  ▼
evolve / evolve_single / run / expectation / expectation_batch
```

关键模型说明：

- **计划与 IR 生命周期解耦**：`ExecutionPlan` 拥有全部预计算门内核与读出表，编译完成后即可丢弃 `VerifiedIr`，并可配合不同的 `RunOptions` 或执行期 `ResourceLimits` 多次复用。
- **编译与执行双端限额取交集**：`ExecutionPlan` 会保存编译它的 `Simulator` 的 `CompileOptions`（含精度和优化开关）与 `ResourceLimits`；执行时，`ResourceLimits` 各字段取**编译端与执行端的较小值**。
- **配置类型均标记 `#[non_exhaustive]`**：`CompileOptions`、`ResourceLimits`、`RunOptions` 外部构造时请先调用 `Default::default()`，再按字段赋值，不要使用结构体字面量。

---

## 2. 从 OpenQASM 源码到采样

下面用 [OpenQASM 2](./qasm2/ir-conversion.md) 的 Bell 电路演示完整流程。使用 OpenQASM 3 时，请用 [QASM 3 Bell 电路示例](./qasm3/ir-conversion.md#1-最小端到端往返) 中生成 `ir` 的代码替换前两步，从第 3 步开始复用同一份采样代码。转换前请确认程序符合 [QASM 3 电路子集和初始化要求](./ir.md#openqasm-3)。

```rust
use qasmkit::qasm2::{self, StdlibRecognition, ToIrOptions};
use qasmkit_sim::{OutputKind, RunOptions, Simulator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

    // 1. 解析并语义校验 OpenQASM 2
    let parsed = qasm2::analyze("bell.qasm", source);
    let verified = parsed
        .verified()
        .ok_or_else(|| parsed.render_diagnostics())?;

    // 2. 转换为 VerifiedIr（识别可信 qelib1 标准门，避免不必要的 U 分解）
    let mut to_ir = ToIrOptions::default();
    to_ir.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    let ir = verified.to_ir(&to_ir)?;

    // 3. 编译采样计划并在分配前检查预算
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples)?;

    let mut run = RunOptions::default();
    run.shots = 4096;
    run.seed = 42;
    sim.estimate_run_resources(&plan, &run)?.check()?;

    // 4. 运行采样并读取结果
    let result = sim.run(&plan, &run)?;
    println!(
        "algorithm={:?}, evolutions={}",
        result.metadata.algorithm, result.metadata.evolutions
    );
    for (bits, count) in &result.counts {
        println!("{bits} (words={:?}): {count}", bits.words());
    }
    Ok(())
}
```

---

## 3. 选择输出模式与典型场景

默认使用**单线程、双精度**，所有优化开关关闭。下表列出三种 `OutputKind` 对应的执行入口与适用场景：

| 编译时的 `OutputKind` | 执行方法 | 适用场景与限制 |
| :--- | :--- | :--- |
| `Statevector` | `evolve` / `evolve_single` | 纯酉线路的完整振幅，保留全局相位，`q[0]` 对应最低位。调用方法须与计划精度一致 |
| `Statevector` | `expectation` / `expectation_batch` | 实系数 Pauli 和的 `f64` 期望值，批量结果按输入顺序返回。无抽样误差，单/双精度计划均可调用 |
| `Samples` | `run`（或一步式 `sample`） | 支持测量、复位和受限的经典分支，返回显式经典写入的结果 |
| `StabilizerSamples` | `run` | 仅含支持范围内的 Clifford 门与角度的电路，可处理上百量子位；遇到非 Clifford 门在编译期报错并保留源码位置 |

### 3.1 态向量演化与直接 `Statevector` API

对于纯酉线路，可以通过 `ExecutionPlan` 演化，也可以不经 IR 直接操作 `Statevector`（`f64`）或 `Statevector32`（`f32`）：

```rust
use qasmkit::ir::StandardGate::{Cx, H};
use qasmkit::qasm2;
use qasmkit_sim::{CompileOptions, OutputKind, Precision, Simulator, Statevector};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 方式一：直接操作态向量（q0 为最低有效位；多比特门首个操作数为局部最高位）
    let mut state = Statevector::zero(3)?;
    state.apply(H, &[], &[0])?;
    state.apply(Cx, &[], &[0, 2])?; // q0=1 翻转 q2，映射到基态 |101> = 5
    assert!((state.probability(5)? - 0.5).abs() < 1e-12);

    // 方式二：单精度计划必须配对使用 evolve_single（内存减半，概率仍以 f64 计算）
    let mut opts = CompileOptions::default();
    opts.precision = Precision::Single;
    let sim = Simulator::new(opts, Default::default());

    let ir = qasm2::analyze("h.qasm", "OPENQASM 2.0; qreg q[1]; U(pi/2,0,pi) q[0];")
        .into_verified()
        .unwrap()
        .to_ir(&Default::default())?;
    let plan = sim.compile(&ir, OutputKind::Statevector)?;
    sim.estimate_resources(&plan)?.check()?;
    let sv32 = sim.evolve_single(&plan)?;
    assert!((sv32.probability(1)? - 0.5).abs() < 1e-6);
    Ok(())
}
```

单精度与双精度的差异：

- 存储：每个复振幅分别占用 **8 字节**（`Complex32`）和 **16 字节**（`Complex`）。
- 规约：概率、范数平方和 Pauli 期望值始终在 `f64` 中做补偿求和（Kahan summation）。
- 范数容差：演化边界检查的范数容差按门数增长，双精度上限 `1e-8`，单精度上限 `1e-3`。

### 3.2 静态与动态采样、`RunOptions` 及经典位序

两种采样模式（`Samples` 与 `StabilizerSamples`）均返回 `SampleResult`：

- `layout`：按 IR 声明顺序排列的 `ClassicalRegister`（含 `name`、`offset`、`width`）。
- `counts`：按**首次出现顺序**排列的 `(BitString, u64)`。
- `memory`：`RunOptions::memory = true` 时按 shot 顺序保存的 `Vec<BitString>`。
- `metadata`：记录实际精度、线程数、`shots`、`seed`、随机流版本（`"philox4x32-10-v1"`）、选中算法、逻辑位宽、`execution_width` 与演化次数。

位序与经典写入语义：

- 经典位按声明顺序从低位向高位拼接，**后写覆盖先写，未写位保持为 0，没有隐式测量**。
- `BitString` 打印（`Display`）时**高位在左**，`words()` 按**低 64 位字在前**返回切片（宽度为 0 时返回空切片 `&[]`）。例如 3 位寄存器仅第 0 位为 1 时，打印为 `"001"`，`words()` 返回 `&[1]`。
- 在经典等值判断中，**零宽位寄存器**（`creg c[0];`）只与整数 `0` 相等，不访问相邻存储。

用 `Simulator::compile` 编译 `Samples` 时，仿真器从全零态出发，会移除入口块中冗余的复位。它扫描到第一次测量或分支为止，只移除对应量子位尚未参与门操作时的 `reset`。因此，即使原始 IR 的档位是 `DynamicFeedback`，只含前置复位、门和末端测量的电路也可使用静态采样。这项优化不适用于 `Statevector`、`StabilizerSamples` 或可重复绑定参数的计划。

若仍有中途测量、复位或经典反馈，`Samples` 使用逐 shot 轨迹（`SamplingAlgorithm::Trajectory`）。下面的电路包含测量反馈。

```rust
use qasmkit::qasm2::{self, StdlibRecognition, ToIrOptions};
use qasmkit_sim::{OutputKind, RunOptions, SamplingAlgorithm, Simulator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg m[1];
creg out[1];
h q[0];
measure q[0] -> m[0];
if (m == 1) x q[1];
reset q[0];
measure q[1] -> out[0];
"#;
    let verified = qasm2::analyze("feedback.qasm", source)
        .into_verified()
        .unwrap();
    let mut to_ir = ToIrOptions::default();
    to_ir.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    let ir = verified.to_ir(&to_ir)?;

    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples)?;
    let mut run = RunOptions::default();
    run.shots = 1024;
    run.seed = 42;
    let result = sim.run(&plan, &run)?;
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::Trajectory);
    // m[0] 在低位、out[0] 在高位，所有结果均为 "00" (0) 或 "11" (3)
    assert!(result.counts.iter().all(|(b, _)| matches!(b.words(), [0] | [3])));
    Ok(())
}
```

### 3.3 稳定子采样（`StabilizerSamples`）与 Clifford 门清单

对纯 Clifford 电路使用 `OutputKind::StabilizerSamples` 可突破态向量 $2^n$ 内存限制；若只有前置门操作加末端测量，开启 `stabilizer_joint` 还能只演化一次 tableau 并快速联合抽样：

```rust
use qasmkit::common::Span;
use qasmkit::ir::{
    ClbitRef,
    GateTarget::Standard,
    IrBuilder,
    StandardGate::{Cx, H},
};
use qasmkit_sim::{CompileOptions, OutputKind, RunOptions, SamplingAlgorithm, Simulator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut b = IrBuilder::new();
    let s = Span::DUMMY;
    let q = b.add_qreg("q", 100, s)?;
    let c = b.add_bit_reg("c", 100, s)?;
    let q0 = b.qubit(q, 0, s)?;
    b.entry().gate(Standard(H), vec![], &[q0], s)?;
    for i in 1..100 {
        let qi = b.qubit(q, i, s)?;
        b.entry().gate(Standard(Cx), vec![], &[q0, qi], s)?;
    }
    for i in 0..100 {
        let qi = b.qubit(q, i, s)?;
        b.entry().measure(qi, Some(ClbitRef::new(c, i)), s)?;
    }
    let ir = b.build_verified(&Default::default()).unwrap();

    let mut opts = CompileOptions::default();
    opts.stabilizer_joint = true;
    let sim = Simulator::new(opts, Default::default());
    let plan = sim.compile(&ir, OutputKind::StabilizerSamples)?;

    let mut run = RunOptions::default();
    run.shots = 256;
    run.seed = 42;
    sim.estimate_run_resources(&plan, &run)?.check()?;

    let result = sim.run(&plan, &run)?;
    assert_eq!(result.metadata.algorithm, SamplingAlgorithm::StabilizerJoint);
    assert_eq!(result.metadata.evolutions, 1);
    // 100 位 GHZ 仅产生全 0 或全 1
    assert_eq!(result.counts.len(), 2);
    Ok(())
}
```

`StabilizerSamples` 按内联展开后的 IR 标准门逐项校验。下表中“**四分之一圈的整数倍**”要求角度与 `k as f64 * std::f64::consts::FRAC_PI_2` 的 IEEE-754 `f64` 乘积**精确相等**（整数 `k` 满足 `-4096 <= k <= 4096`），不使用浮点容差：

| 标准门 | 参数要求 |
| :--- | :--- |
| `Id`、`H`、`X`、`Y`、`Z`、`S`、`Sdg`、`Sx`、`Sxdg`、`Cx`、`Cy`、`Cz`、`Swap` | 无参数 |
| `GPhase` | 任意有限角度（全局相位不影响采样） |
| `P`、`Rx`、`Ry`、`Rz`、`Rxx`、`Ryy`、`Rzz` | 四分之一圈的整数倍 |
| `Cp`、`Crx`、`Cry`、`Crz` | 四分之一圈的整数倍，且 `k` 为偶数（半圈整数倍） |
| `U(θ, φ, λ)` | `θ` 为四分之一圈的整数倍；`k` 为奇数时 `φ`、`λ` 各自须满足同一规则；`k % 4 == 0` 时检查精确和 `φ + λ`，`k % 4 == 2` 时检查精确差 `φ - λ` |

`U` 的各参数均须有限且绝对值不超过 `4096 × π/2`，求精确和/差时若发生浮点舍入损失会被保守拒绝。其他门（如 `T`、`Tdg`、`Ch`、`Csx`、`Cu`、`Ccx`、`Cswap`）会在编译时返回 `SimError::Unsupported` 并保留原始调用 `Span`。

---

## 4. Pauli 期望值与参数扫描

### 4.1 原地扫描与批量求值示例

下面对单比特 `Ry` 的直接参数与表达式叶节点做参数扫描，并演示 `expectation` 和 `expectation_batch`：

```rust
use qasmkit::common::Span;
use qasmkit::ir::{BinaryOp, ExprNode, GateTarget, IrBuilder, Param, StandardGate};
use qasmkit_sim::{OutputKind, ParameterSlot, Pauli, PauliTerm, Simulator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut builder = IrBuilder::new();
    let span = Span::DUMMY;
    let reg = builder.add_qreg("q", 1, span)?;
    let q = builder.qubit(reg, 0, span)?;

    // 构造一个直接参数门与一个表达式参数门（2.0 * leaf）
    let leaf = builder.expr(ExprNode::Float(0.0, span))?;
    let two = builder.expr(ExprNode::Float(2.0, span))?;
    let scaled = builder.expr(ExprNode::Binary {
        op: BinaryOp::Mul,
        lhs: leaf,
        rhs: two,
        span,
    })?;
    builder
        .entry()
        .gate(GateTarget::Standard(StandardGate::Ry), vec![Param::Float(0.0)], &[q], span)?
        .gate(GateTarget::Standard(StandardGate::Ry), vec![Param::Expr(scaled)], &[q], span)?;
    let ir = builder.build_verified(&Default::default()).unwrap();

    let sim = Simulator::default();
    let gate_slot = ParameterSlot::Gate {
        block: ir.entry(),
        operation: 0,
        parameter: 0,
    };
    let expr_slot = ParameterSlot::Expression(leaf);

    // 1. 原地扫描（推荐用于静态标准门循环）
    let mut sweep = sim.compile_parameterized(&ir, OutputKind::Statevector)?;
    let terms = [
        PauliTerm::new(0.25, vec![]),               // 单位算符偏移
        PauliTerm::new(1.0, vec![(0, Pauli::Z)]),   // Z 期望
    ];
    for angle in [0.0, 0.25, 0.5] {
        let plan = sweep.bind(&[(gate_slot, angle), (expr_slot, 0.1)])?;
        let value = sim.expectation(plan, &terms)?;
        println!("angle={angle}: <H>={value:.6}");
    }

    // 2. 批量求值（适用于需要独立持有多个计划快照并并发求值的场景）
    let p0 = sim.compile_bound(&ir, OutputKind::Statevector, &[(gate_slot, 0.0)])?;
    let p1 = sim.compile_bound(&ir, OutputKind::Statevector, &[(gate_slot, std::f64::consts::PI)])?;
    let batch = sim.expectation_batch(&[&p0, &p1], &terms)?;
    assert!((batch[0] - 1.25).abs() < 1e-12);
    assert!((batch[1] + 0.75).abs() < 1e-12);
    Ok(())
}
```

### 4.2 `compile_parameterized` 与 `compile_bound` 对比

| 维度 | `compile_parameterized` + `bind` | `compile_bound` |
| :--- | :--- | :--- |
| 适用范围 | 仅静态标准门（无复合门调用、无修饰符），支持 `Statevector` 与静态 `Samples` | 任意受支持电路：含复合门展开、修饰符、动态反馈和 `StabilizerSamples` |
| 更新开销 | 仅重算受变更/恢复影响的门内核，复用其余内核、源码表与读出表；保留的一份 IR 与索引计入 `plan_bytes` | 每次复制 IR、按 `inline.verify` 重新校验（空绑定亦然）、重新内联与融合 |
| 融合行为 | 带参数的门作为融合边界，周围固定门仍可融合 | 按绑定后的具体角度做完整融合 |
| 失败与省略语义 | 省略槽位恢复原始字面量；失败时保持上次成功计划不变 | 省略槽位保持原值；返回独立拥有的 `ExecutionPlan` |

两条路径均拒绝重复槽位、无效位置和非有限绑定值。`expectation_batch(&[&plan_a, &plan_b], &terms)` 遵循以下语义：

- 空项列表返回 `0.0`，空因子列表表示单位算符；系数必须有限，量子位不可重复且不超过最窄计划的位宽。
- 即使 `plans` 为空，也会校验 `max_threads`、项的合法性以及量子位索引是否可用机器字位掩码表示。
- 按整批最严格限额汇总工作量与结果字节数，内存紧张时自动降低并发数；多个并发计划失败时按输入顺序返回最早错误。
- 固定分块边界与归约顺序保证结果与线程数无关。

---

## 5. 可复现性、优化开关与采样策略

### 5.1 确定性与可复现性边界

- **固定种子逐 shot 一致**：在 `philox4x32-10-v1` 随机流下，调整 `max_threads`、开启 `cache_prefix` 或 `stabilizer_joint` 均**保持完全相同的逐 shot 序列**（包括丢弃与重复测量的事件计数）。
- **独立分量会改变随机流**：开启 `split_components`（或内存压力下自动退化为 `ComponentMarginals`）会为每个连通分量分配独立流 ID，**保持联合分布精确一致，但单个 shot 结果与整体采样不同**。
- **WASM 平台**：在 `target_family = "wasm"` 上并发数自动退化为 `1`，不创建线程。
- **与 QASM 2 转换的交互**：`UGateConvention::Qiskit` 与 `SpecSu2` 仅在全局相位上存在差异——影响 `Statevector` 的复振幅，不影响 `Samples`、`StabilizerSamples` 和 `expectation`。开启 `StdlibRecognition::VerifiedQelib1` 可保留标准门形态，减少 `U` 分解并利于内核特化与 Clifford 检查。

### 5.2 `CompileOptions` 优化开关

以下优化默认全部关闭，按需显式开启：

| `CompileOptions` 字段 | 何时生效 | 额外代价与注意事项 |
| :--- | :--- | :--- |
| `fusion` | 直线区域优先做单比特与对角特化融合；2/3/4 比特连续区域分别剩余至少 8/16/32 个普通内核才构建稠密矩阵 | 稠密矩阵各占 256/1024/4096 字节并计入编译工作量；极小电路需关注含编译在内的总耗时 |
| `cache_prefix` | 首次测量或复位之前沿全零经典存储确定分支；多 shot 时在预算内自动对比缓存与重放的预计耗时（计入快照构建与线程初始化） | `prefix_bytes` 为一份状态或 tableau；内存不足或并行非缓存更快时自动回退 |
| `stabilizer_joint` | `StabilizerSamples` 仅门操作后接连续末端测量、多 shot 且预算充足时只演化一次（`evolutions = 1`） | 单线程执行，`measurement_bytes` 存投影主元 X 位图与暂存；遇复位或分支自动走轨迹 |
| `compress_qubits` | 采样计划仅重编号被门/测量/复位触及的活跃量子位；`StabilizerSamples` 可压缩 | 完整态向量输出始终保留全部逻辑位 |
| `split_components` | 仅静态 `Samples` 计划拆分互不连通的分量（自动隐含压缩） | 改变各分量随机流；动态电路与稳定子计划不拆分 |

### 5.3 `SamplingAlgorithm` 策略一览

`ResourceEstimate::algorithm` 与 `SampleMetadata::algorithm` 会报告最终选中的采样策略：

| 策略 | 含义与触发条件 |
| :--- | :--- |
| `Constant` | 静态 `Samples` 计划无可观测经典写入；不分配态向量，`execution_width = 0`，直接产出全零结果 |
| `FullCdf` | 基于完整 $2^n$ 累积分布表抽样（静态采样，观测比特占比较高时优先） |
| `MarginalCdf` | 先投影到被观测比特再构建较小 CDF（观测比特不超过总位宽一半时优先） |
| `Sorted { batch_size }` | 内存不足以容纳 CDF 时按有序阈值分批扫描态向量 |
| `Components` / `ComponentMarginals` | 静态分量独立抽样；内存紧张时自动投影为 `ComponentMarginals` |
| `Trajectory` | 动态电路逐 shot 态向量轨迹执行 |
| `Stabilizer` / `StabilizerJoint` | 逐 shot 稳定子轨迹 / 单次参考投影联合抽样 |

---

## 6. 资源预算与配置默认值速查

始终建议按 `estimate_*() → check() → 执行` 的顺序做预检。

### `CompileOptions` 默认值

| 字段 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `precision` | `Precision::Double` | 编译后锁定，影响状态内存与演化精度 |
| `fusion` / `cache_prefix` / `stabilizer_joint` / `compress_qubits` / `split_components` | 全部 `false` | 显式按需启用的优化开关 |
| `inline` | `InlineOptions::default()` | 仿真器强制选择目标基集、禁用 `opaque` 与非有限常量，并按 `max_bytes` 钳制内联表上限 |
| `max_instructions` | `1_000_000` | 降低/展开后的可执行指令上限（含跳转与 Clifford 展开） |
| `max_work` | `10_000_000` | 仿真器编译遍历、表达式折叠与发射工作量上限 |

### `ResourceLimits` 默认值

受管内存计入计划、状态缓冲、工作线程/快照与采样结果，**不含**调用方输入、IR 内联内部暂存、线程栈与标准库同步原语。

| 字段 | 默认上限 | 说明 |
| :--- | :--- | :--- |
| `max_threads` | `1` | 最大并发线程数（含调用线程），必须 $\ge 1$ |
| `max_bytes` | `512 MiB` | 同时存活的受管缓冲峰值字节数（也作用于编译期） |
| `max_output_bytes` | `512 MiB` | 返回结果的字节数上限（态向量 / `SampleResult` / 期望值结果） |
| `max_shots` | `1_000_000` | 单次 `run` / `sample` 请求的最大采样次数 |
| `max_execution_work` | `2³⁴` | 振幅访问、指令分派与归约工作单位上限 |

---

## 7. 不支持的能力与错误处理

### 当前拒绝的 IR 能力

`qasmkit-sim` 校验 `VerifiedIr` 时会显式拒绝以下超出当前执行模型的能力（保留源码 `Span`）：

- 显式经典变量初始化（`ClassicalVar::init`）及非 `Var == UnsignedInt` 形式的条件表达式。左侧可以是标量 `Bit` 或整个 `BitReg`，例如 [QASM 3 的 `if (c)` 可转换为标量等值判断](./qasm3/ir-conversion.md#4-反馈条件重写规则)。
- 一般门幂（`GENERAL_POWER`）、读取可变经典存储的动态角度（`DYNAMIC_ANGLES`）与可达的 `opaque` 门。
- `OutputKind::Statevector` 下的 `Measure`、`Reset`、`If`。
- `OutputKind::StabilizerSamples` 下不在第 3.3 节清单内的门或角度。

注：带 `HARDWARE_QUBITS` 物理位绑定的 IR **会被正常接受**，但不改变逻辑量子位顺序。

### `SimError` 与源码诊断渲染

`SimError` 标记为 `#[non_exhaustive]`，匹配时请保留兜底分支。调用 `SimError::to_diagnostics()` 可与 `qasmkit::common` 渲染器无缝集成：

| 变体 | 诊断码 | 含义 |
| :--- | :---: | :--- |
| `Unsupported` | `SIM001` | 不支持的操作、条件、声明或非 Clifford 门，携带原始源码 `Span` |
| `Invalid` / `Overflow` / `Allocation` | `SIM002` | 非法参数/槽位/精度不匹配、整数或平台布局溢出、可失败分配失败 |
| `Limit` / `Norm` | `SIM002` | 超出资源预算（含 `resource`/`required`/`limit`）或演化范数漂移超差 |
| `Inline` / `Expression` | 沿用 IR 原码 | 无损保留底层 `InlineError` 或 `IrError` 的诊断与源码位置 |

将仿真编译错误直接渲染回 OpenQASM 2 源码位置：

```rust
use qasmkit::common::{RenderOptions, render_diagnostics_with};
use qasmkit::qasm2::{self, StdlibRecognition, ToIrOptions};
use qasmkit_sim::{OutputKind, Simulator};

fn main() {
    let source = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\nt q[0];\n";
    let parsed = qasm2::analyze("non_clifford.qasm", source);
    let mut to_ir = ToIrOptions::default();
    to_ir.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
    let ir = parsed.verified().unwrap().to_ir(&to_ir).unwrap();

    let err = Simulator::default()
        .compile(&ir, OutputKind::StabilizerSamples)
        .unwrap_err();
    let report = render_diagnostics_with(
        &err.to_diagnostics(),
        parsed.sources(),
        &RenderOptions::rich(),
    );
    assert!(report.contains("SIM001"));
    assert!(report.contains("t q[0];"));
}
```

---

## 相关文档

- [IR 中间表示](./ir.md) — `IrBuilder`、`VerifiedIr`、能力分级、内联与基集分解。
- [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md) — `to_ir`、`UGateConvention` 与 `StdlibRecognition`。
- [QASM 3 与 IR 双向转换](./qasm3/ir-conversion.md) — 电路子集、初始化与反馈条件。
- [核心概念](./concepts.md) — Workspace 边界与防资源耗尽设计承诺。
- [快速上手](./getting-started.md) — 从源码分析到电路构造与导出。
- 完整 API 参考与可执行 doctest：运行 `cargo doc -p qasmkit-sim --no-deps --open`。
