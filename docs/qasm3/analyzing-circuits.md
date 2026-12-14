# 读取与分析 OpenQASM 3 电路

本指南面向**量子 SDK、模拟器、编译器和静态分析工具开发者**，介绍如何通过 `qasmkit::qasm3` 解析并校验 OpenQASM 3.0 / 3.1 源码、检查符号表与广播计划、以及访问编译期求值与延迟运行时检查记录。

---

## 1. 一站式分析：`analyze`、`analyze_with_options` 与 `analyze_with_id`

绝大多数场景推荐直接使用一站式入口，自动串联 **词法 → 语法 → `include` / `stdgates.inc` 展开 → 语义分析**：

```rust
use qasmkit::common::{render_diagnostics_with, RenderOptions};
use qasmkit::qasm3;

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("bell.qasm", src);

// 1) 失败或截断时渲染类 rustc 风格的诊断信息
let Some(verified) = out.verified() else {
    eprintln!(
        "{}",
        render_diagnostics_with(
            &out.diagnostics,
            &out.expansion().sources,
            &RenderOptions::rich(),
        )
    );
    return;
};

// 2) 通过 verified.resolved() 读取符号表、调用列表与物理量子比特集合
let resolved = verified.resolved();
println!(
    "符号数: {}, 门调用数: {}, 全局输出数: {}",
    resolved.symbols.len(),
    resolved.calls.len(),
    verified.outputs().len(),
);
```

三个入口的区别：

| 入口 | 适用场景 |
| :--- | :--- |
| `qasm3::analyze(name, source)` | 单文件或仅依赖内置 `stdgates.inc` 的程序（使用 `NoopIncludeResolver` 与 `AnalyzeOptions::default()`） |
| `qasm3::analyze_with_options(name, source, resolver, options)` | 需要自定义 `IncludeResolver` 或调整版本、标准库策略与资源预算 |
| `qasm3::analyze_with_id(id, name, source, resolver, options)` | 需要将根文件的规范去重/判环 ID（`id`）与人类可读显示名（`name`）分开 |

### `FullAnalyzeOutput` 与 `VerifiedProgram`

- `out.failed()`：只要存在任何错误或触发截断（`truncated`）即返回 `true`，即使将 `parse.max_diagnostics` 设为 `0` 也不会掩盖失败。
- `out.verified()`：仅在完整无错且未截断时返回 `Some(&VerifiedProgram)`。`VerifiedProgram` 绑定在本次内部展开结果上，无法由外部伪造。
- `out.resolved()` 与 `out.expansion()`：即便分析失败，也可访问已收集的部分语义表与展开树（适合 IDE 与静态检查）。

> **凭证边界**：`VerifiedProgram` 证明的是**OpenQASM 3 语言规则有效**（包含子程序、循环、时序、校准块与动态索引等），并不意味着程序一定满足下游 IR 或模拟器的可执行子集要求；需要 IR 转换时请进一步调用 [`to_ir`](./ir-conversion.md)。

---

## 2. 查询符号表、门调用与编译期求值

`ResolvedProgram` 按注册顺序保存所有声明，并通过紧凑句柄 `SymbolId(usize)` 建立引用关系：

```rust
use qasmkit::qasm3::{self, semantic::Binding};

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
const float[64] theta = pi / 4;
qubit[2] q;
bit[2] c;
rx(theta) q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("query.qasm", src);
let verified = out.verified().unwrap();
let resolved = verified.resolved();

// 1) 遍历符号表，区分门、标准库门、量子/经典存储、常量值与子程序
for sym in &resolved.symbols {
    match &sym.kind {
        Binding::Quantum(view) => println!("qubit {} (width={})", sym.name, view.len()),
        Binding::Classical(view) => println!("bit {} (width={})", sym.name, view.len()),
        Binding::Value(val) => println!("value {} = {val:?}", sym.name),
        Binding::Standard(gate) => {
            println!("stdlib gate {}({} params, {} qubits)", gate.name, gate.parameters, gate.qubits);
        }
        Binding::Gate { parameters, qubits } => {
            println!("user gate {}({parameters} params, {qubits} qubits)", sym.name);
        }
        Binding::Subroutine(sig) | Binding::Extern(sig) => {
            println!("routine {} ({} params, extern={})", sym.name, sig.params.len(), sig.is_extern);
        }
    }
}

// 2) 查询输出列表：若源码未显式声明 output，则按规范回退到所有可变全局经典变量
let outputs = verified.outputs();
assert_eq!(outputs.len(), 1);
assert_eq!(resolved.symbols[outputs[0].0].name, "c");
```

### 按表达式查询视图与值

`VerifiedProgram` 针对任意 `(instance, ExprId)` 提供三类查询方法：

- `verified.view(instance, expr_id) -> Option<&View>`：获取静态解析后的量子或经典比特存储视图（支持寄存器、下标、切片、集合与 `let` 别名）。
- `verified.value(instance, expr_id) -> Option<Value>`：获取推断出的经典类型以及编译期折叠值（若为常量表达式）。
- `verified.wide_bitstring(instance, expr_id) -> Option<&UnsignedInt>`：获取超过 128 位的宽比特串字面量的精确无符号整数值。

---

## 3. 门调用、修饰符与广播计划（`BroadcastPlan`）

每次门调用（含 `U`、`gphase`、内置标准库门与用户 `gate`）都会在 `resolved.calls` 中生成一条 `Call` 记录：

- `call.gate`：目标门符号 `SymbolId`。
- `call.modifiers`：按源码顺序记录的 `BoundModifier`（`Control { negative, offset, count }`、`Inverse`、`Power(ExprId)`）。
- `call.plan`：`BroadcastPlan`，描述参与广播的各操作数视图（控制位在前、门目标位在后）。

```rust
use qasmkit::qasm3::{self, semantic::Place};

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[3] a;
qubit[3] b;
ctrl @ x a, b;
"#;

let out = qasm3::analyze("broadcast.qasm", src);
let verified = out.verified().unwrap();
let call = &verified.resolved().calls[0];

assert!(call.plan.is_static());
assert_eq!(call.plan.width(), 3);

// 惰性按泳道（lane）迭代单次门应用涉及的量子位，无需一次性展开分配
for lane_idx in 0..call.plan.width() {
    let places: Vec<Place> = call.plan.lane(lane_idx).unwrap().collect();
    println!("lane {lane_idx}: {places:?}");
}
```

> **广播与重叠规则**：
> - 标量量子比特操作数会自动广播到寄存器宽度；不同宽度的寄存器混用触发 `Q3B001`。
> - 单条泳道内重复引用同一量子比特（含经 `let` 别名映射后的重叠）触发 `Q3B002`，并附带别名来源与底层声明的次级诊断标签。
> - 单次广播的最大泳道数受 `AnalyzeOptions::max_broadcast`（默认 `1_000_000`）保护，超限报 `Q3R001`。

---

## 4. 硬件量子比特、动态索引与延迟运行时检查

### 稀疏物理量子比特（`$N`）

OpenQASM 3 允许直接通过 `$0`、`$17` 等语法引用硬件物理量子比特。语义分析按 `u64` 原样收集所有出现过的物理地址到 `resolved.physical_qubits: BTreeSet<u64>`，**不做重编号**。硬件量子比特不允许出现在 `gate` 定义体或 `let` 别名中。

### 动态量子索引与 `runtime_checks`

默认情况下（`AnalyzeOptions::dynamic_qubit_indices == false`），量子寄存器的下标、切片和集合必须为编译期常量，以便静态验证越界与重叠。

如果宿主支持运行时索引检查，可将 `options.dynamic_qubit_indices = true`。此时分析器放行运行期量子下标，并把未能静态证明的义务登记到 `resolved.runtime_checks`：

| `RuntimeCheckKind` | 含义 |
| :--- | :--- |
| `Bounds(ExprId, usize)` | 需在运行时验证下标/切片未越界（含上界宽度） |
| `NonzeroStep(ExprId)` | 需在运行时验证切片步长非零 |
| `Distinct` | 需在运行时验证门调用、别名或 `delay` 中的量子位互不重叠 |
| `DeviceCycle` | 混合了 SI 时间单位与设备周期 `dt` 的时长运算，依赖后端校准周期换算 |
| `TimingSchedule` | 涉及 `stretch` 约束或 `durationof` 的时序调度义务 |

---

## 5. 语言特性表：子程序、时序、校准与指令

`ResolvedProgram` 为 OpenQASM 3 的扩展子系统保留了专门的索引表，方便下游编译器按需消费或拒绝：

- **输入输出（`input` / `output`）**：`resolved.inputs`、`resolved.outputs` 与 `resolved.globals`（按声明顺序）。
- **子程序与外部函数（`def` / `extern`）**：`resolved.subroutines`、`resolved.externs` 与 `resolved.recursive_subroutines`（记录直接自递归子程序）；函数签名通过 `Binding::Subroutine(RoutineSignature)` / `Binding::Extern(RoutineSignature)` 查询，包含 `has_side_effects` 与 `recursive` 标志。
- **时序系统（`duration` / `stretch` / `delay` / `box` / `durationof`）**：`resolved.timing_used` 标记程序是否使用任何时序特性，`resolved.stretch_constraints` 记录带初始化的 `stretch` 约束。
- **校准边界（`defcalgrammar` / `cal` / `defcal`）**：`resolved.calibrations` 记录 `OpaqueCalibration`（前端校验 `defcal` 头部参数/量子位/返回类型，但不解释方言校准体）。
- **编译指示与注解（`pragma` / `@annotation`）**：`resolved.directives` 记录 `OpaqueDirective`，注解所附着的目标语句仍正常参与语义检查。

---

## 6. 转换为 IR 与端到端往返

对可执行电路子集，可直接调用 `qasm3::to_ir` 转为 `VerifiedIr`，或用 `qasm3::from_ir` 提升回 OpenQASM 3 源码：

```rust
use qasmkit::qasm3;

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("bell.qasm", src);
let verified = out.verified().expect("valid OpenQASM 3");
let ir = qasm3::to_ir(verified).expect("lowers to IR");
let lifted = qasm3::from_ir(&ir).expect("lifts back to OpenQASM 3");
assert!(qasm3::analyze("lifted.qasm", &lifted).verified().is_some());
```

关于明确初始化证明（`Q3C002`）、`assume_zeroed_qubits`、`LiftInput`、条件重写与相位保持辅助门，详见 [QASM 3 与 IR 双向转换](./ir-conversion.md)。

---

## 相关文档

- 双向转换与可执行子集规则：[QASM 3 与 IR 双向转换](./ir-conversion.md)
- IR 构造、校验、内联与统计：[IR 中间表示](../ir.md)
- 配置自定义文件与 `stdgates.inc`：[Include 机制与标准库](./includes-and-stdlib.md)
- 查看全部选项默认值与预算：[配置项速查表](./options-reference.md)
- 查看全部 36 个诊断码与 `EmitError`：[诊断码与错误速查表](./diagnostics-reference.md)
