# QASM 2 与 IR 双向转换

`qasmkit::qasm2` 提供两个方向的转换：

- `to_ir(&VerifiedProgram, &ToIrOptions)`：把已通过语义检查的 OpenQASM 2 程序转换为 `VerifiedIr`。
- `from_ir(&VerifiedIr, &FromIrOptions)`：把已校验 IR 转换为 OpenQASM 2 AST，并返回显式相位损失记录。

`VerifiedProgram::to_ir(&options)` 与自由函数 `to_ir` 等价。直接依赖子 crate 时使用 `qasmkit_qasm2`；通过根门面时使用 `qasmkit::qasm2`，接口相同。

转换实现位于 `crates/qasm2/src/convert/`，IR crate 本身不依赖 QASM 2 前端。

---

## 1. 最小端到端往返

```rust
use qasmkit::qasm2::{self, FromIrOptions, ToIrOptions};

let src = "OPENQASM 2.0; qreg q[2]; creg c[2]; \
           CX q[0], q[1]; measure q -> c;";

let verified = qasm2::analyze("input.qasm", src)
    .into_verified()
    .expect("valid OpenQASM 2");
let circuit = qasm2::to_ir(&verified, &ToIrOptions::default())
    .expect("lower to IR");

let lifted = qasm2::from_ir(&circuit, &FromIrOptions::default())
    .expect("lift to OpenQASM 2");
assert!(!lifted.has_phase_loss());
let text = qasm2::emit(&lifted.into_program()).expect("emit strict QASM 2");

let checked = qasm2::analyze("output.qasm", &text)
    .into_verified()
    .expect("re-analyze emitted QASM 2");
assert_eq!(checked.total_qubits(), 2);
```

推荐流程为：

```text
QASM 2 源码
  → analyze / analyze_with_options
  → VerifiedProgram
  → to_ir
  → VerifiedIr
  → 校验、内联、统计或下游消费
  → from_ir
  → FromIrOutput { program, phase_losses }
  → emit / emit_program
  → 严格 OpenQASM 2.0 源码
```

`from_ir` 产出 `Program` AST，并附带显式 `OPENQASM 2.0;` 头；它不会直接返回重新分析后的 `VerifiedProgram`。上例用 `analyze` 按默认宽松策略重新验证。若目标要求严格语义，请用 `analyze_with_options` 配合 `AnalyzeOptions::strict()`，并检查 `verified()`。详见[严格解析与重分析](./compatibility.md#4-emit_resolved-重分析时的选项对齐)。

往返比较的是量子与经典语义。寄存器广播、门定义顺序、源码拼写、注释和 `include` 布局可能被规范化。

---

## 2. `to_ir`：QASM 2 → IR

### 基本映射

| QASM 2 语义 | IR 表示 |
| :--- | :--- |
| `qreg` | 按声明顺序分配的连续 `QubitReg`，共同组成逻辑位池 |
| `creg c[n]` | 全局、可变、无显式初值的 `ClassicalType::BitReg(n)`，按零初始化 |
| 原生 `U` / `CX` | `StandardGate::U` / `StandardGate::Cx`，相位由 `UGateConvention` 决定 |
| 用户 `gate` | `GateDefKind::Composite`，保留形参、门体和调用关系 |
| `opaque` / `CustomBuiltin` | `GateDefKind::Opaque`，名称与签名保留 |
| 寄存器广播 | 展开成静态量子位上的标量操作 |
| `measure` / `reset` | 标量 `Op::Measure` / `Op::Reset` |
| `barrier` | `All`、`Prefix` 或无重复的显式目标列表 |
| `if (c == k) qop` | 一个无 `else` 的 `Op::If`，条件为 `Var(c) == UnsignedInt(k)` |

`CustomBuiltin` 与源码 `opaque` 在 IR 中统一为不透明门；IR 不保留前者由配置注入的来源身份。自定义内建门的形参会合成为 `p0...`、`q0...`。

零宽 `qreg` 仍表示为 `QubitReg { len: 0 }`，`from_ir` 会按原声明顺序输出 `qreg name[0];`，不会静默丢弃；零宽寄存器不覆盖任何量子位。

转换结束后会调用 IR 全量校验，成功才发布 `VerifiedIr`。寄存器宽度、累计位池或表句柄超出 IR 的 `u32` 表示范围时返回 `RepresentationOverflow`。资源、分配和数值失败均不会返回部分 IR。

### 广播只求值一次条件

对于：

```qasm
OPENQASM 2.0;
qreg q[2];
creg c[2];
if (c == 0) measure q -> c;
```

`to_ir` 产生一个外层 `If`，其 `then_block` 包含两条标量测量。条件在任意测量写回前判定一次，因此 `c[0]` 的写入不会影响第二个测量是否执行。

任意宽比较值直接保存为 `UnsignedInt`，不会先窄化到 `u64`。当 `k >= 2^width(c)` 时，条件保持合法的恒假语义；前端是否告警由 `SemanticOptions::impossible_if_condition` 控制。

零宽广播可以产生空操作列表或空条件块；后续导出会省略没有实际操作的零宽条件语句。

---

## 3. `U` 约定与全局相位

IR 的 `StandardGate::U` 固定为实首元矩阵：

```text
c = cos(θ/2), s = sin(θ/2), p(t) = exp(i t)
U_IR(θ,φ,λ) = [[c,       -p(λ) s],
               [p(φ) s,  p(φ+λ) c]]
```

`UGateConvention` 描述 QASM 2 原生 `U` 与上述矩阵的关系：

| 选项 | QASM 原生 `U` 的含义 | `to_ir` 的补偿 |
| :--- | :--- | :--- |
| `Qiskit`（默认） | 等于 `U_IR` | 无 |
| `SpecSu2` | `exp(-i(φ+λ)/2) · U_IR` | 添加 `GPhase(-φ/2-λ/2)` |

两个方向必须选择同一个约定：

```rust
use qasmkit::qasm2::{self, FromIrOptions, ToIrOptions, UGateConvention};

let src = "OPENQASM 2.0; qreg q[1]; U(pi/3, pi/7, -pi/5) q[0];";
let verified = qasm2::analyze("phase.qasm", src).into_verified().unwrap();

let mut lower = ToIrOptions::default();
lower.u_convention = UGateConvention::SpecSu2;
let circuit = verified.to_ir(&lower).unwrap();

// 一个原生 U 变为 U 与同作用域的相位补偿。
assert_eq!(circuit.block(circuit.entry()).unwrap().ops.len(), 2);

let mut lift = FromIrOptions::default();
lift.u_convention = UGateConvention::SpecSu2;
let output = qasm2::from_ir(&circuit, &lift).unwrap();
assert!(!output.has_phase_loss());
let text = qasm2::emit(&output.into_program()).unwrap();
assert!(qasm2::analyze("roundtrip.qasm", &text).verified().is_some());
```

门体中的符号相位补偿拆成独立的半角项，避免大参数与小参数过早相加导致较小项被浮点舍入吞掉。

### 导出时的相位抵消

QASM 2 没有独立的全局相位指令。`from_ir` 分别在以下作用域累积并抵消相位：

- 入口块；
- 每个 `If` 分支块；
- 每个用户门体。

相位不能跨条件或门定义边界抵消。常量残差按模 `2π` 检查，距零不超过 `1e-12` 弧度时视为零；符号项要求表达式结构和系数精确抵消。代数等价但求值顺序不同的表达式可能被保守拒绝。

剩余非零相位默认产生 `FromIrError::UnrepresentableGlobalPhase`。只有明确允许相差无控全局相位时，才设置：

```rust
use qasmkit::common::Span;
use qasmkit::ir::{GateTarget, IrBuilder, Param, StandardGate, VerifyOptions};
use qasmkit::qasm2::{self, FromIrError, FromIrOptions};

let s = Span::DUMMY;
let mut b = IrBuilder::new();
let q = b.add_qreg("q", 1, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
b.entry()
    .gate(GateTarget::Standard(StandardGate::Id), vec![], &[q0], s)
    .unwrap()
    .push(qasmkit::ir::Op::GateCall {
        target: GateTarget::Standard(StandardGate::GPhase),
        modifiers: vec![],
        params: vec![Param::Float(0.25)],
        targets: vec![],
        span: s,
    })
    .unwrap();
let circuit = b.build_verified(&VerifyOptions::default()).unwrap();

assert!(matches!(
    qasm2::from_ir(&circuit, &FromIrOptions::default()),
    Err(FromIrError::UnrepresentableGlobalPhase { .. })
));

let mut lossy = FromIrOptions::default();
lossy.drop_uncontrolled_gphase = true;
let output = qasm2::from_ir(&circuit, &lossy).unwrap();
assert_eq!(output.phase_losses.len(), 1);
assert_eq!(output.phase_loss_diagnostics()[0].code.as_deref(), Some("LQ2W001"));
```

`phase_losses` 按仍有残差的作用域记录，`PhaseLoss.span` 指向该作用域首个贡献相位的操作。`has_phase_loss()` 可快速检查，`phase_loss_diagnostics()` 生成 `LQ2W001` 警告。

门体相位被丢弃后，该门再次受控时可能改变相对相位。因此，这个选项适用于明确封闭的无控执行语境，不能作为通用无损转换开关。

---

## 4. `qelib1.inc` 标准门识别

`ToIrOptions::recognize_stdlib` 默认是 `StdlibRecognition::None`：

- 只把原生 `U`、`CX` 映射成标准门。
- 包括内嵌库门在内的所有用户 `gate` 声明都保留为复合门。

设为 `StdlibRecognition::VerifiedQelib1` 后，只有同时满足以下条件的门才会被替换：

1. 声明来自一站式分析实际命中的内嵌 `Qelib1::Spec` 或 `Qelib1::QiskitLegacy`。
2. 在同版本的独立参考分析结果中找到对应门。
3. 参数数量、量子形参、门体操作类型、顺序、形参位置和表达式树逐项一致。
4. 所有传递依赖也按同一库版本通过验证，调用绑定与参考定义一致。

用户 resolver 即使返回相同文本和规范 ID，或者调用方直接把库 AST 传给 `analyze_program`，也不会取得内部可信标记。`UserFirst` 下成功命中用户定义时，该定义按普通用户门保留。

```rust
use qasmkit::ir::StandardGate;
use qasmkit::qasm2::{self, StdlibRecognition, ToIrOptions};

let src = "OPENQASM 2.0; include \"qelib1.inc\"; qreg q[1]; h q[0];";
let verified = qasm2::analyze("stdlib.qasm", src).into_verified().unwrap();

let mut options = ToIrOptions::default();
options.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
let circuit = verified.to_ir(&options).unwrap();

let stats = qasmkit::ir::analyze_stats(&circuit, &Default::default()).unwrap();
assert!(stats.standard_gate_counts.contains(&(StandardGate::H, 1)));
```

识别覆盖情况：

- `Qelib1::Spec` 的 23 个门均有标准映射。
- `Qelib1::QiskitLegacy` 的 42 个门中，37 个可映射；`rccx`、`rc3x`、`c3x`、`c3sqrtx`、`c4x` 保留为复合门。
- 可信但未使用的库定义会裁剪；未识别门的必要依赖会保留，IR `GateId` 可能压缩重排。

识别以库源码的完整矩阵语义为准，并保留相位修正。例如：

- Qiskit 约定下的库 `rz(φ)` 映射为 `Rz(φ)` 加 `GPhase(φ/2)`；`SpecSu2` 下直接映射为 `Rz(φ)`。
- Spec 与 Legacy 的 `cu3` 定义不同，识别会分别处理受控相对相位。
- Legacy `rxx` 在 `SpecSu2` 下保留固定相位修正，因此识别成功后，默认无损导出仍可能因该相位而失败。

在默认 `UGateConvention::Qiskit` 且启用 `VerifiedQelib1` 时，识别产生的全局相位修正无法被 QASM 2 无损抵消，以下常见门会在 `from_ir` 返回 `UnrepresentableGlobalPhase`：Spec 库的 `rz`、`ch`，以及 QiskitLegacy 库的 `rz`、`sx`、`sxdg`、`ch`、`rxx`、`rzz`。无损导出需改用 `SpecSu2`（对适用门）、关闭识别，或明确开启 `FromIrOptions::drop_uncontrolled_gphase` 并接受记录下来的相位损失。

标准库选择、覆盖顺序和自定义 resolver 见 [Include 机制与内置标准库](./includes-and-stdlib.md)。

---

## 5. `from_ir`：IR → QASM 2

### 当前接受的静态子集

| IR 构造 | 导出要求 |
| :--- | :--- |
| 量子位 | 仅静态位；每个被引用位必须属于某个已声明 `QubitReg` |
| 经典声明 | 全局、本地 I/O、可变、无初值的 `BitReg` |
| 门调用 | 无修饰符的标准门、复合门或 opaque 调用 |
| 门体 | 无修饰符调用及合法门体屏障；依赖按声明前序排列 |
| 测量 | 写入单个静态 `Clbit` |
| 复位 | 静态单位复位 |
| 屏障 | 可映射为严格 QASM 2 非空目标列表，或作为空操作省略 |
| 条件 | 无 `else`、目标为受限量子操作的 `If`；多操作需满足第 6 节规则 |

以下输入会明确返回 `UnsupportedFeature` 或其他专用错误：

- 物理位绑定、动态量子寻址、局部/I/O/常量/带初值变量、标量 `Bit`；
- `Inv`、`Pow`、正/负控制等修饰符，包括未调用门定义中的修饰符；
- 丢弃结果的测量、整变量测量目的、条件屏障、嵌套 `if`、`else`；
- 非有限或无法合法输出的数值、非法标识符和全局名称冲突；
- 无法安全回折或拆分的多操作条件。

带修饰符的电路可先尝试 [`inline_gates`](../ir.md#8-门内联与目标基集分解) 的严格基集模式；只有成功消去全部修饰符并满足上述子集后才能导出。opaque 门没有内部分解，严格基集也只能按配置保留裸调用。

零宽 `qreg` 虽不覆盖量子位，仍属于上述声明并会被保留。导出器同时会检查零宽声明与有宽度寄存器之间的覆盖关系和全局偏移，避免重排声明造成位索引变化。

### 标准门定义合成

`synthesize_standard_gate_defs = true`（默认）时，导出器为实际引用到的标准门生成自包含定义：

- 原生 `U`、`CX` 直接输出。
- 其余 30 种有量子目标的标准门使用仅依赖 `U`、`CX` 的 `gate` 定义。
- `GPhase` 进入同作用域相位累积与抵消流程，不生成普通门定义。
- 不自动写入 `include "qelib1.inc";`。

设为 `false` 时会省略这些合成定义，也不会自动补 `include`。调用方必须让最终源码环境中的门名称、签名和相位约定与生成的裸调用匹配。

QASM 2 的 `qreg`、`creg` 和门共用单一全局命名空间。导出器检查所有声明以及被引用标准门的规范名，非法名称返回 `InvalidIdentifier`，冲突返回 `NameConflict`；不会自动重命名。

---

## 6. 多操作条件与屏障回折

### 单个与多个条件操作

- `then_block` 只有一条可表示操作时，直接生成一条 `if (c == k) qop;`。
- 多条操作优先尝试回折成单条整寄存器测量 `if (c == k) measure q -> c;`：必须覆盖同一非空量子寄存器的每一位，写入同一等长经典寄存器的对应位，无遗漏或重复。IR 中的操作顺序可以不同。
- 无法回折时，只要除最后一条外没有操作写入条件寄存器，就可以拆成多条相同条件的 QASM `if`。最后一条的写回不会影响同一块内的后续操作。
- 若较早测量会改写条件寄存器，且不能精确回折，返回 `UnsupportedMultiOpIf`，避免把一次条件求值错误改成逐条重新判断。

普通门、复位和无条件测量广播通常导出为多条标量语句；整寄存器回折专门处理上述条件测量场景。

### 屏障

导入时空 `barrier;` 只覆盖声明位置之前的量子寄存器，并用 `Prefix(0)`、`Prefix(k)` 或 `All` 紧凑表示。显式目标按首次出现顺序去重；重复目标仍计入工作预算。

导出时：

- `All` 写成覆盖全部非空寄存器的屏障。
- 与完整寄存器对齐的 `Prefix(k)` 直接复用寄存器名，未对齐尾部展开成静态下标。
- `Prefix(0)`、空列表和零位 `All` 没有实际目标，导出时省略。
- 显式列表及未对齐尾部受 `max_barrier_qubits` 限制；完整寄存器对齐部分不消耗该物化预算。

---

## 7. 参数表达式与整数精度

QASM 2 原生角度表达式按实数语义处理，所以源码门体中的 `1/2` 是 `0.5`。

IR 另外区分 `Int`、`UnsignedInt` 和实数表达式。`from_ir` 先折叠闭合整数子树，再生成 QASM 实数角度：

- `Int(1) / Int(2)` 的 IR 结果为整数 `0`，输出保持这个值。
- 要表达 `0.5`，应使用实数操作数或先完成实数提升。
- 有符号整数按受检 `i64` 运算，无符号算术按受检 `u128` 运算；溢出、除零、非法混合和超宽算术会拒绝。
- 更宽的无符号字面量可直接保留，或提升到有限实数。
- 闭合整数折叠先于表达式白名单，因此可折叠的 `%`、位运算、`abs`、`popcount` 等子树可以被替换为字面量。

剩余符号角度表达式支持一元负号、`+`、`-`、`*`、`/`、`^`、`sin/cos/tan/exp/ln/sqrt` 和门形参。其他运行期表达式返回 `UnsupportedFeature`。

`from_ir` 没有非有限输出放宽开关。即使输入 IR 使用 `VerifyOptions::allow_non_finite_const = true` 通过检查，导出仍返回 `NonFiniteConstant`。

门体内的闭合实数表达式在下沉和 IR 验证阶段可以延迟求值，因此 `to_ir` 成功不保证门体常量全部有限；真正的有限性检查会推迟到门被绑定、内联或导出时。下游消费者不能把 `VerifiedIr` 的默认验证通过等同于所有门体表达式都已是有限值。

---

## 8. 转换选项与预算

这些选项通过公开字段配置，先创建 `default()` 再修改所需字段。

### `ToIrOptions`

| 字段 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `u_convention` | `Qiskit` | 原生 `U` 的矩阵约定 |
| `recognize_stdlib` | `None` | 是否启用可信内嵌 `qelib1` 识别 |
| `max_expanded_ops` | `1_000_000` | 门体、条件保护、相位补偿等累计生成指令 |
| `max_work` | `10_000_000` | 转换访问、文本和表达式复制工作 |
| `max_barrier_qubits` | `1_000_000` | 所有显式屏障累计物化的唯一目标位数 |
| `verify` | `VerifyOptions::default()` | 输出 IR 的校验预算与数值策略 |

`ToIrOptions::max_work` 与 `ToIrOptions::verify.max_work` 分别限制转换和最终校验。`max_expanded_ops` 也与 `verify.max_ops` 独立。

### `FromIrOptions`

| 字段 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `u_convention` | `Qiskit` | 输出原生 `U` 采用的矩阵约定 |
| `drop_uncontrolled_gphase` | `false` | 是否显式允许丢弃无控全局相位并记录损失 |
| `synthesize_standard_gate_defs` | `true` | 是否为引用的非原生标准门生成自包含定义 |
| `max_statements` | `1_000_000` | 顶层与门体累计输出语句数 |
| `max_work` | `10_000_000` | 寄存器扫描、表达式与名称/整数文本复制等工作 |
| `max_barrier_qubits` | `1_000_000` | 未对齐前缀尾部和显式屏障的累计展开位数 |

`ConversionLimitKind` 进一步区分 `Work`、`ExpandedOps`、`BarrierQubits`、`Ops`、`Operands`、`Qubits`、`Blocks`、`ExprNodes`、`TableEntries` 和 `Statements`。

IR 的 `VerifyOptions`、`InlineOptions` 和 `StatsOptions` 见 [IR 文档](../ir.md)。

---

## 9. 转换错误与相位警告

`ToIrError` 和 `FromIrError` 都提供 `to_diagnostics()`。错误保留 `Span`，可与一站式分析结果中的 `SourceMap` 一起渲染。

| 错误码 | 对应变体 | 含义与处理 |
| :--- | :--- | :--- |
| `LQ2001` | `ToIrError::ResourceLimit` | 按 `kind` 与 `limit` 定位转换或校验预算 |
| `LQ2002` | `ToIrError::NonFiniteConstant` | 修正非有限角度；仅检查时可调整 `verify.allow_non_finite_const` |
| `LQ2003` | `ToIrError::AllocationFailed` | 降低程序规模并检查可用内存 |
| `LQ2004` | `ToIrError::RepresentationOverflow` | 缩小寄存器、位池或句柄到 IR 的 `u32` 边界 |
| `LQ2005` | `ToIrError::InternalInvariant` | 已验证输入或内部映射违反不变量，保留最小复现用于排查库错误 |
| 透传 `IR...` | `ToIrError::Verification` | 原样返回 IR 校验诊断，不另配 `LQ2` 错误码 |
| `LQ2101` | `FromIrError::UnsupportedFeature` | 根据 `feature` 转换为可表示的静态子集 |
| `LQ2102` | `FromIrError::UnrepresentableGlobalPhase` | 对齐 U 约定并抵消同作用域相位，或显式选择有损导出 |
| `LQ2103` | `FromIrError::UncoveredQubit` | 用不重叠的 `QubitReg` 覆盖被引用逻辑位 |
| `LQ2104` | `FromIrError::InvalidIdentifier` | 使用 `[a-z][A-Za-z0-9_]*` 且非关键字的名称 |
| `LQ2105` | `FromIrError::NameConflict` | 消除寄存器、用户门与合成标准门之间的全局重名 |
| `LQ2106` | `FromIrError::UnsupportedMultiOpIf` | 精确回折条件测量，或避免前序操作写条件寄存器 |
| `LQ2107` | `FromIrError::NonFiniteConstant` | 修正非有限值、非法整数运算或溢出 |
| `LQ2108` | `FromIrError::ResourceLimit` | 调整输出语句、工作或屏障预算 |
| `LQ2109` | `FromIrError::AllocationFailed` | 降低输出规模并检查可用内存 |
| `LQ2110` | `FromIrError::InternalInvariant` | 保留已验证 IR 和位置，用于排查库内部错误 |
| `LQ2W001` | `FromIrOutput::phase_loss_diagnostics()` | 显式有损模式记录的相位损失警告 |

`max_errors = 0` 只抑制校验器保留的错误文本，不会把失败改成成功；此时 `Verification` 中的错误列表也可能为空。

---

## 10. 建议的往返验收方式

对语义敏感的转换，建议分别验证：

1. **结构**：寄存器宽度、经典位序、门签名、条件和测量目的正确。
2. **矩阵**：小规模纯酉电路逐元素比较复数矩阵；默认保留完整矩阵，包括全局相位。
3. **受控相位**：使用叠加控制位验证 `P`/`Rz`、`Cu` 和自定义门，不能只比较测量概率。
4. **条件写回**：覆盖 `if (c == 0) measure q -> c;`，确认条件只求值一次。
5. **数值边界**：覆盖负角、极小角、极大有限角、整数除法、超宽比较值和非有限值。
6. **失败路径**：确认不可表示的修饰符、命名、相位和条件返回错误，不发布静默删节的程序。
7. **显式有损模式**：只有调用方允许全局相位差时开启，并在消费 AST 前检查 `phase_losses`。

项目现有矩阵和随机往返测试位于 `crates/qasm2/tests/lift_matrices.rs`、`qelib_matrices.rs`、`lower_semantics.rs` 与 `lift_qasm2.rs`。

## 相关文档

- [IR 数据模型、内联与统计](../ir.md)
- [读取与分析 OpenQASM 2 电路](./analyzing-circuits.md)
- [Include 机制与内置标准库](./includes-and-stdlib.md)
- [转换公开接口与内部模块入口](../../crates/qasm2/src/convert/mod.rs)
