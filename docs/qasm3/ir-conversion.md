# QASM 3 与 IR 双向转换

`qasmkit::qasm3` 面向**可执行电路子集**提供两个方向的受检转换：

- `to_ir(&VerifiedProgram)` / `to_ir_with_options(&VerifiedProgram, &LowerOptions)`：将已验证的 OpenQASM 3 电路下沉为 `VerifiedIr`。
- `from_ir(&VerifiedIr)` / `from_ir_with_options(&VerifiedIr, &LiftOptions)`：将已校验的 `VerifiedIr` 提升回规范的 OpenQASM 3.0 / 3.1 源码文本，并在返回前自动完成重分析自检。

两个方向都返回 `Result<_, qasmkit::common::Diagnostic>`。下沉诊断可配合分析结果中的 `SourceMap` 渲染。提升诊断可能使用 `Span::DUMMY` 或指向生成的源码。

---

## 1. 最小端到端往返

```rust
use qasmkit::qasm3::{self, LiftOptions, LowerOptions};

let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c = "00";
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
"#;

let out = qasm3::analyze("bell.qasm", src);
let verified = out.verified().expect("valid OpenQASM 3");

// 1) OpenQASM 3 -> VerifiedIr
let ir = qasm3::to_ir_with_options(verified, &LowerOptions::default())
    .expect("lower to IR");

// 2) VerifiedIr -> OpenQASM 3 源码（内置重分析自检）
let lifted = qasm3::from_ir_with_options(&ir, &LiftOptions::default())
    .expect("lift back to OpenQASM 3");
assert!(lifted.starts_with("OPENQASM 3.0;\n"));
```

---

## 2. 明确初始化证明（`Q3C002`）

QasmKit 默认要求电路显式初始化量子位和经典位。即使源码通过语义分析，转换时仍会检查该条件，包括程序退出时未被使用的位。

### 下沉端（`to_ir`）

`to_ir` 对每个逻辑量子位、物理量子位和经典比特位执行路径敏感的数据流分析：

- **默认模式（`LowerOptions::assume_zeroed_qubits = false`）**：
  - 所有量子位初始标记为未就绪，必须在任何门操作或测量之前沿所有控制流路径完成 `reset`。
  - 所有 `bit` / `bit[N]` 必须在 `if` 条件读取前通过零初始化（`0`、`false`、全零比特串或全零拼接表达式）或 `measure` 写入就绪。
  - `if` / `else` 分支交汇采用保守交集（仅在所有路径均已就绪时才视为就绪）。
  - 程序出口处若仍有任意量子位或经典位未就绪，同样报 `Q3C002`（附带声明或首次使用位置的次级标签）。
- **假设零态输入（`LowerOptions::assume_zeroed_qubits = true`）**：
  - 所有逻辑与物理量子位在入口即视为就绪，无需前置 `reset`；
  - **注意**：经典 `bit` / `bit[N]` 仍要求显式初始化，不受该开关影响。

### 提升端（`from_ir` 与 `LiftInput`）

`LiftOptions::input` 控制 `from_ir` 对 IR 输入量子态的初始化契约：

| `LiftInput` 变体 | 行为 |
| :--- | :--- |
| **`RequireReset`（默认）** | 证明每条量子线在首次使用前及程序出口处都沿所有路径经过 `Op::Reset`，否则返回 `Q3C002` |
| **`HostPrepared`** | 假设宿主已准备输入态；跳过 `Q3C002` 检查且不自动插入 `reset` |
| **`ResetToZero`** | 在入口块之前为所有量子线 `0..num_qubits` 自动插入 `reset q[i];` 或 `reset $id;` |

---

## 3. `to_ir`：支持的子集与拒绝规则（`Q3C001`）

### 支持下沉的构造

| OpenQASM 3 构造 | IR 表示 |
| :--- | :--- |
| 顶层 `qubit` / `qubit[N]` / `qreg` | 按声明顺序分配连续 `QubitReg` 逻辑位池 |
| 顶层 `bit` / `bit[N]` / `creg` | 全局可变 `ClassicalType::Bit` / `BitReg(N)`（初值仅限 `measure` 或编译期全零） |
| `const` 常量与 `let` 量子别名 | 编译期解析折叠，不生成额外运行时存储 |
| 稀疏物理量子比特 `$N`（$N \le \text{u32::MAX}$） | 追加在逻辑位池之后，`ir.hardware_qubits` 记录 `Some(N)` |
| `gate` 定义与调用 | 展开广播，保留 `inv`、`pow(...)`、`ctrl`/`negctrl` 修饰符与角度表达式 |
| `reset`、`measure`、`barrier` | 标量 `Op::Reset`、`Op::Measure`（含丢弃结果）、`Op::Barrier`；重复屏障目标按首次出现顺序去重 |
| 独立语句块 `{ ... }`（3.1） | 按顺序将块内操作写入当前 IR 块 |
| `if (...) { ... } [else { ... }]`（3.0 与 3.1） | 满足第 4 节反馈条件的分支生成 `Op::If` |

门形参与门实参遵循 OpenQASM 3 的 `angle` 语义：门体中的角度运算和门调用实参在进入 IR 前按模 $2\pi$ 归约。IR 表达式本身是无类型实数语言，因此下沉器显式生成 `MathFunc::Mod(..., 2π)` 来保留这一语义；标准门 `U`/`u2`/`u3`/`cu` 的相位辅助表达式也按同样的角度规则归约。`angle / angle` 结果是截断的无符号整数，下沉器会用 `floor` 保持该截断。

### 以下语言特性会在 `to_ir` 阶段以 `Q3C001` 明确拒绝

以下限制适用于从已通过语义分析的程序下沉到 IR 的过程。

- `input` / `output` 变量声明；
- 子程序（`def`）与外部函数（`extern`）；
- 校准语句（`defcalgrammar`、`cal`、`defcal`）；
- 编译指示与注解（`pragma`、`@annotation`）；
- 任何带 `runtime_checks` 的程序（如动态量子索引、`DeviceCycle`、`TimingSchedule`）；
- 非 `bit` 类的顶层经典变量（`int`、`uint`、`float`、`angle`、`bool`、`complex`、`array`、`duration`、`stretch`）以及局部可变存储声明；
- 时序语句与门时长限定符（`delay`、`box`、`gate[dur]`）；
- 常规经典赋值（除 `target = measure src` 外的 `Stmt::Assign`）；
- 循环（`while`、`for`）、`switch`、`break`、`continue`、`end`、`return` 及独立表达式语句；
- 存在物理量子比特时的隐式无参 `barrier;`（物理位作用域存在歧义；仅逻辑位时安全映射为 `Prefix(visible)` / `All`）；
- 门体外的运行期门参数或运行期 `pow` 指数、非有限浮点参数，以及绝对值超过 $2^{53}$ 的整数 `pow` 指数。

---

## 4. 反馈条件重写规则

下表中的 `b` 和 `reg` 分别指已初始化的标量 `bit` 变量和整个 `bit[N]` 寄存器，`k` 必须是类型兼容的编译期常量。`to_ir` 将支持的 `if` 条件重写为 IR 的整变量相等比较 `Var(v) == UnsignedInt(k)`（配合内部 `swap` 标志交换 `then`/`else` 分支）：

| OpenQASM 3 条件写法 | 下沉后的 IR 语义 |
| :--- | :--- |
| `if (b)` / `if (bool(b))`（标量 `bit`） | `b == 1` |
| `if (!b)`（标量 `bit`） | `b == 0` |
| `if (bool(reg))`（`bit[1]`） | `reg == 1` |
| `if (bool(reg))`（`bit[N]`，$N > 1$） | `reg == 0` 并交换 `then`/`else`（等价 `reg != 0`） |
| `if (b == k)` / `if (k == b)`（$k \in \{0,1,\text{false},\text{true},\text{"0"},\text{"1"}\}$) | `b == k` |
| `if (b != k)` / `if (k != b)` | `b == k` 并交换分支 |
| `if (reg == k)` / `if (k == reg)`（整寄存器与非负编译期整数或宽比特串） | `reg == k` |
| `if (reg != k)` / `if (k != reg)` | `reg == k` 并交换分支 |

转换器最多解包 48 层括号。复合布尔运算或单比特下标比较即使通过语义检查，也会在下沉时触发 `Q3C001`。下面的例子分别检查条件形式和初始化状态。

若条件在分析阶段已经是编译期常量（例如 `const bit` 变量），下沉器直接选取对应分支，不生成运行期 `Op::If`。`from_ir` 对越界的整寄存器常量比较也会输出 `true` / `false` 常量条件。

```rust
use qasmkit::qasm3;

for (src, code) in [
    (r#"OPENQASM 3.1; bit[2] c = "00"; qubit q; reset q; if (c[0] == 1) { reset q; }"#, "Q3C001"),
    ("OPENQASM 3.0; bit b; qubit q; reset q; if (b) { reset q; }", "Q3C002"),
] {
    let out = qasm3::analyze("feedback.qasm", src);
    let program = out.verified().expect("valid OpenQASM 3");
    let err = qasm3::to_ir(program).expect_err("conversion should fail");
    assert_eq!(err.code.as_deref(), Some(code));
}
```

---

## 5. 标准门映射与相位保持辅助门

OpenQASM 3 的内置 `U(θ, φ, λ)` 与 IR 的 `StandardGate::U` 相差全局相位 $e^{i\theta/2}$；同时 `u2`、`u3` 以及 3.1 的 `cu` 也带有各自规范定义的相位。在可表示的门参数范围内，双向转换通过按需生成轻量复合辅助门保持完整矩阵（含全局相位）：

### 下沉端（`to_ir`）

- **`gphase`**：直接映射为 `StandardGate::GPhase`。
- **内置 `U(t, p, l)`**：按需生成复合门 `q3_u(t, p, l) q { gphase(t / 2.0); ir::U(t, p, l) q; }`。
- **内置 `stdgates.inc`**：
  - `p`/`phase`/`u1`、`x`、`y`、`z`、`h`、`s`、`sdg`、`t`、`tdg`、`sx`、`rx`、`ry`、`rz`、`cx`/`CX`、`cy`、`cz`、`cp`/`cphase`、`crx`、`cry`、`crz`、`ch`、`swap`、`ccx`、`cswap`、`id` 直接映射为对应的 `StandardGate`。
  - `u2` → 复合门 `q3_u2`（含 `gphase(-(p + l) / 2.0)` + `ir::U(pi/2, p, l)`）。
  - `u3` → 复合门 `q3_u3`（含 `gphase(-(p + l) / 2.0)` + `ir::U(t, p, l)`）。
  - `cu`：**3.0** 直接映射为 `StandardGate::Cu`；**3.1** 生成复合门 `q3_cu31`（将第四参数调整为 `g + t / 2.0`）。
- **无损往返识别**：若用户门体恰好匹配 `from_ir` 生成的 `irU` 包装模式（`gphase(-p0 / 2.0); U(p0, p1, p2) q0;`），`to_ir` 会直接还原为 `StandardGate::U`，避免多次往返叠加包装层。

### 提升端（`from_ir`）

`from_ir` 始终输出 `OPENQASM <version>;` 与 `include "stdgates.inc";`，仅对实际用到的非直通标准门按需生成辅助定义：

- `StandardGate::U` → `gate irU(t0, p0, l0) a { gphase(-t0 / 2.0); U(t0, p0, l0) a; }`
- `StandardGate::Cu` → `gate irCu(t0, p0, l0, g0) a, b { p(g0) a; ctrl @ irU(t0, p0, l0) a, b; }`
- `StandardGate::Rzz` / `Rxx` / `Ryy` → 分别生成 `irZZ` / `irXX` / `irYY`
- `StandardGate::Sxdg` → 内联展开为 `inv @ sx`；`StandardGate::Csx` → 内联展开为 `ctrl @ sx`

用户复合门按拓扑序（被调用者在前）输出为 `gate0`、`gate1`...；IR 中的 `opaque` 门在 OpenQASM 3 中无对应语法，返回 `Q3C001`。

### 角度参数的可表示边界

IR 的门形参是实数，而 OpenQASM 3 的门形参是 `angle` 类型（模 $2\pi$）。`from_ir` 对静态标准门参数（`Rx`/`Ry`/`Rz`/`Rxx`/`Ryy`/`Rzz` 以及 `Crx`/`Cry`/`Crz`）在参数跨越整圈时插入必要的 `gphase` 或控制位 `p(π)` 校正，以保持提升前后的矩阵一致。对用户门参数或依赖外层门形参的符号实数表达式，QASM 3 的 `angle` 类型无法一般性地无损编码任意实数；这类 IR 需要在提升前规范化，或使用能表达其角度语义的 QASM 3 源。QASM 3 源经 `to_ir` 产生的 IR 仍可在角度语义下往返。

提升器识别下沉器插入的、模数为 $2\pi$ 的合成 `Mod` 标记并在 QASM 3 输出中依赖 `angle` 运算自身的归约。对类型为 `angle`、但模数不是 $2\pi$ 的 IR `mod`，目标语言没有等价表达式，提升返回 `Q3C001`。

---

## 6. `from_ir` 的存储布局与自检保障

- **物理量子位布局**：IR 的 `hardware_qubits` 必须是“全部逻辑位 `None` 在前、严格递增的 `Some(id)` 在后”的后缀形式；且每个声明的物理量子位必须在生成源码中被实际引用，否则返回 `Q3C001`。
- **经典变量**：仅支持全局、可变、本地 I/O（`IoKind::Local`）、无初值的 `Bit` 或非零宽 `BitReg(w)`，分别导出为 `bit v{i} = 0;` 与 `bit[{w}] v{i} = "00...0";`。
- **导出自检**：`from_ir_with_options` 在返回前会自动对生成文本运行 `qasm3::analyze_with_options` 复验；若复验失败，会返回带 `"occurred during IR export self-check analysis"` 注释的诊断，绝不静默返回非法源码。
- **反馈条件**：提升器仍只输出第 4 节列出的整寄存器/标量 `bit` 条件形式；一般布尔表达式以及其他可表达但当前提升器未覆盖的 IR 条件会返回 `Q3C001`。

---

## 7. 转换选项与预算

| 结构体 | 字段 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- |
| `LowerOptions` | `assume_zeroed_qubits` | `false` | 是否假设所有量子位在入口已为零态（仍检查经典比特初始化） |
| `LowerOptions` | `max_work` | `4_000_000` | 下沉和最终 IR 校验分别使用该预算（下沉超限报 `Q3R001`，IR 校验超限可报 `IR001`） |
| `LowerOptions` | `max_ops` | `1_000_000` | 广播展开后的累计指令上限；下沉和最终 IR 校验使用同一上限（超限报 `Q3R001` 或 `IR001`） |
| `LiftOptions` | `version` | `Version::new(3, 0)` | 目标输出版本（仅支持 `3.0` 或 `3.1`） |
| `LiftOptions` | `input` | `LiftInput::RequireReset` | 量子位初始化证明或自动插 `reset` 策略 |
| `LiftOptions` | `max_bytes` | `4 MiB` | 最大输出字节数（超限报 `Q3R001`） |
| `LiftOptions` | `max_work` | `10_000_000` | 预校验和导出分别使用该工作量预算（预校验超限可报 `IR001`，导出超限报 `Q3R001`） |

下沉端限制语句嵌套深度为 48、门体角度表达式深度为 40。提升端预校验将块深度和门深度限制为 32，表达式深度限制为 40。两个方向都会调用 IR 校验器，校验失败时保留 IR 诊断码（如预算超限的 `IR001`）。

---

## 相关文档

- IR 数据模型、校验、内联与统计：[IR 中间表示](../ir.md)
- 读取与分析 OpenQASM 3 电路：[读取与分析电路](./analyzing-circuits.md)
- 查看 `Q3C001`、`Q3C002` 与 `Q3R001` 详情：[诊断码与错误速查表](./diagnostics-reference.md)
