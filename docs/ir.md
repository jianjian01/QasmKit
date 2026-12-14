# IR 中间表示

`qasmkit::ir` 是面向量子 SDK、编译器和模拟器的语言无关中间表示。它提供三层使用方式：

| 类型 | 用途 | 校验状态 |
| :--- | :--- | :--- |
| `IrBuilder` / `BlockBuilder` | 增量构造寄存器、门、表达式、块和操作 | 构造时检查容量与部分句柄，完整语义在校验时检查 |
| `IrProgram` | 直接读取或编辑扁平表 | 公开字段允许调用方构造任意图，使用前需校验 |
| `VerifiedIr` | 将已校验程序交给分析、变换和后端 | 字段只读，并缓存 `IrCapabilities` 与 `IrProfile` |

直接使用子 crate 时，对应路径为 `qasmkit_ir`；`Span` 等共享类型来自 `qasmkit_common`。IR crate 仅依赖 `qasmkit-common`，不依赖任何语言前端。

> 本文描述当前公开 IR 的能力边界：量子操作数为静态位，结构化控制流为 `If`；动态量子寻址、循环、例程、一般经典赋值和计时模型留待后续阶段。

---

## 1. 从 OpenQASM 2、OpenQASM 3 或 Rust 构造 IR

两个前端都先用 `analyze` 检查源码，再从分析结果取得 `VerifiedProgram`。转换成功后，两个版本得到的 `VerifiedIr` 都可以交给 `analyze_stats`、`inline_gates` 或 [CPU 仿真器](./sim.md)。

### OpenQASM 2

```rust
use qasmkit::qasm2;

let source = "OPENQASM 2.0; qreg q[2]; CX q[0], q[1];";
let parsed = qasm2::analyze("input.qasm", source);
let verified = parsed.verified().unwrap();
let circuit = verified.to_ir(&qasm2::ToIrOptions::default()).unwrap();
assert_eq!(circuit.num_qubits(), 2);
```

完整的相位、广播和导出规则见 [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md)。

### OpenQASM 3

`qasm3::to_ir` 只接受[可执行电路子集](./qasm3/ir-conversion.md)。即使源码通过了语义分析，含循环或动态量子寻址的程序仍可能在转换时收到 `Q3C001`。

```rust
use qasmkit::qasm3;

let source = "OPENQASM 3.0; qubit q; reset q; bit c = measure q;";
let parsed = qasm3::analyze("input.qasm", source);
let verified = parsed.verified().unwrap();
let circuit = qasm3::to_ir(verified).unwrap();
assert_eq!(circuit.num_qubits(), 1);
```

默认转换要求每条路径在首次施门或测量前都已复位相应量子位，退出时所有量子位也须就绪。CLI 和 Python 的 IR 转换使用这一默认策略。若宿主保证零态输入，Rust 调用方可以将 `LowerOptions::assume_zeroed_qubits` 设为 `true` 并调用 `qasm3::to_ir_with_options`。经典位仍须初始化，详见[初始化证明与 Q3C002](./qasm3/ir-conversion.md#2-明确初始化证明q3c002)。

### 用 `IrBuilder` 构造 Bell 电路

```rust
use qasmkit::common::Span;
use qasmkit::ir::{
    ClbitRef, DepthEstimate, GateTarget, IrBuilder, IrProfile, StandardGate, VerifyOptions,
    analyze_stats,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();

// add_qreg 只登记连续区间；qubit 将寄存器相对下标解析成全局 QubitId。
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
assert_eq!(circuit.profile(), IrProfile::Static);

let stats = analyze_stats(&circuit, &Default::default()).unwrap();
assert_eq!(stats.measure_count, 2);
assert_eq!(stats.depth, DepthEstimate::Exact(3));
```

`BlockBuilder::gate` 用于无修饰符的标准门或用户门调用。测量也可以丢弃结果，或用 `measure_var` 写入标量 `Bit`。`reset`、`barrier` 和 `if_else` 分别构造复位、屏障与条件块。

合成节点可使用 `Span::DUMMY`。需要把 IR 错误渲染回源码时，应传入原始源码位置，并由调用方保留对应的 `SourceMap`。

### 构造条件块

条件表达式和分支块都归同一个 `IrProgram` 所有。先创建表达式与块，再连接入口，可避免借用冲突：

```rust
use qasmkit::common::{Span, UnsignedInt};
use qasmkit::ir::{
    BinaryOp, ExprNode, GateTarget, IrBuilder, IrCapabilities, StandardGate, VerifyOptions,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();
let q = b.add_qreg("q", 1, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let c = b.add_bit_reg("c", 2, s).unwrap();

let read_c = b.expr(ExprNode::Var(c, s)).unwrap();
let one = b
    .expr(ExprNode::UnsignedInt(UnsignedInt::from(1u64), s))
    .unwrap();
let condition = b
    .expr(ExprNode::Binary {
        op: BinaryOp::Eq,
        lhs: read_c,
        rhs: one,
        span: s,
    })
    .unwrap();

let then_block = b.add_block(s).unwrap();
b.block(then_block, s)
    .unwrap()
    .gate(GateTarget::Standard(StandardGate::X), vec![], &[q0], s)
    .unwrap();
b.entry()
    .if_else(condition, then_block, None, s)
    .unwrap();

let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
assert!(circuit.capabilities().contains(IrCapabilities::FORWARD_BRANCH));
```

`If` 的条件只求值一次，然后选择 `then_block` 或可选的 `else_block`。这使 QASM 2 的整条条件广播可以保持语句级语义。

---

## 2. 扁平表、ID 与所有权

`IrProgram` 的核心字段如下：

| 字段 | 内容与索引类型 |
| :--- | :--- |
| `num_qubits`、`qregs` | 全局逻辑量子位池及连续寄存器视图；`QubitId`、`QubitRegId` |
| `hardware_qubits` | 可选物理位绑定；空表表示没有绑定 |
| `vars` | 经典声明；`VarId` |
| `gates` | 复合门与 opaque 门定义；`GateId` |
| `blocks`、`entry` | 入口及条件分支组成的块树；`BlockId` |
| `exprs` | 扁平表达式节点池；`ExprId` |

所有 ID 都是 `u32` newtype，提供 `new(raw)`、`as_u32()` 和 `index()`。`new` 只包装数值，不做边界检查；`VerifiedIr::gate`、`block`、`expr`、`var` 和 `qreg` 等查询返回 `Option`。

ID 仅在所属程序及对应局部环境中有效：

- `GateParamId` 是当前 `GateDef.params` 的下标。
- `GateQubitId` 是当前 `GateDef.qubits` 的下标，与全局 `QubitId` 是不同类型。
- 重排、删除或合并表时，必须重映射全部引用。内联在裁剪门定义后可能重新分配 `GateId`，调用方应从新结果中读取 ID。
- ID 是内存中的表句柄，不应直接当作跨版本持久化格式。

### 校验器强制的主要不变式

- 量子寄存器区间位于逻辑位池内，非空区间互不重叠；空寄存器合法。
- 物理位表为空或长度等于 `num_qubits`，同一个物理位不能重复绑定。
- 每个块在入口树中恰有一个所有者；拒绝环、共享块和孤立块。
- 每个表达式节点在整棵程序中恰有一条入边；拒绝环、共享子树和孤立节点。重复读取同一变量也要创建独立的 `ExprNode::Var` 节点。
- 所有句柄、经典位下标、门参数数量和裸目标数量有效。
- 同一次调用的全部控制位与目标位互异；显式屏障位也互异。
- 全部门定义都会校验，包括不可达定义；直接和间接门递归都会被拒绝。
- 测量目的必须是可写的单个经典位；常量全局声明必须有合法初始化，初始化只能引用更早的声明。

这些检查采用显式栈，并受深度、节点数和工作量预算约束。`IrError` 包含稳定错误码、主 `Span`、可选次位置及英文消息，可用 `to_diagnostic()` 转成 `common::Diagnostic`。

---

## 3. 量子资源与经典存储

### 位序约定

寄存器采用小端序：`reg[0]` 是最低有效位。状态向量索引的第 `q` 位对应全局逻辑量子位 `QubitId(q)`。

标准门的局部矩阵则按操作数顺序书写，第一个操作数是局部最高位。例如 `Cx(q[0], q[2])` 在 `q[0] == 1` 时翻转 `q[2]`，把状态向量索引 `1` 映射到 `5`。

当前 `QubitOperand` 只有 `Static(QubitId)`。寄存器广播在前端转换时展开为静态标量操作；IR 的 `QubitReg` 保留寄存器名称和连续区间，供分析与导出使用。

### 经典声明

当前 `ClassicalType` 支持：

- `Bit`：单个经典位。
- `BitReg(u32)`：小端位寄存器；为兼容宽松 QASM 2，宽度可以为零。

当前变量为全局存储，`IoKind::Local` 表示内部变量。可变 `Bit` 和 `BitReg` 没有显式初值时按零初始化。`is_const` 禁止测量写入；`init` 在入口前按声明顺序求值。

`ClbitRef { var, index }` 引用标量位或位寄存器中的一位。标量 `Bit` 的唯一有效下标是 `0`。

---

## 4. 表达式与数值语义

门参数和幂指数使用 `Param`：

- `Param::Float(f64)`：静态实数快路径，默认要求有限。
- `Param::Expr(ExprId)`：引用表达式池，可表示门形参、全局经典读取和常量运算。

`ExprNode` 当前包括布尔、任意宽非负整数、`i64` 整数、`f64`、`pi`、变量/经典位/门形参读取，以及一元、二元和数学函数节点。表达式操作符的类型由操作数决定：

- 两个 `Int` 按受检 `i64` 运算，两个 `UnsignedInt` 的算术按受检 `u128` 运算。
- 有符号与无符号整数不能直接混合做算术；任意宽字面量可保留用于比较、绝对值或向实数角度提升。
- 任一算术操作数为实数时按 `f64` 求值；整数子树先完成整数运算，再传给实数门形参。
- 因此整数 `1 / 2` 得到 `0`。需要实数半角时，使用 `1.0 / 2.0` 或 `pi / 2.0`。
- 整数溢出、除零、非法移位和不受支持的超宽运算会报错，不因允许非有限浮点常量而放行。
- 左移必须得到可精确表示的 `i64`；移出有效位按溢出报错，而不是静默截断。
- `MathFunc::Mod` 的实数分支使用欧几里得余数（例如 `mod(-1.0, 3.0) == 2.0`），与 QASM 3 的实数语义一致；整数分支保持截断余数。
- `LogicalAnd` / `LogicalOr` 支持常量短路；被跳过的分支仍接受类型、作用域和所有权校验。
- 门体表达式只能读取本门的实数形参；顶层表达式可读取全局经典存储。`Popcount` 不能出现在门体内。

`VerifyOptions::allow_non_finite_const` 用于检查含 `NaN` 或无穷实数的程序；执行和通常的导出仍要求可表示的有限值。

门体内的闭合实数表达式可能在验证时保留为“延迟求值”：即使它不含门形参，默认验证也可能允许它通过，直到门被绑定、内联或导出时才报告非有限结果。因此下游消费者必须保留自己的有限性检查，不能把 `VerifiedIr` 默认验证通过等同于所有门体常量都有限。

`ExprNode::fold_numeric` 只折叠单个节点，实参是已经折叠好的直接子字面量；动态子节点用 `None` 表示。它不是独立的整棵树求值器。`inline_gates` 会在参数绑定过程中执行受预算约束的遍历和常量折叠。

---

## 5. 标准门、自定义门与修饰符

### 标准门目录

`StandardGate::ALL` 按固定枚举顺序列出 33 个标准门。每个门提供 `canonical_name()`、`num_params()` 和 `num_qubits()`；裸目标数量不包含修饰符引入的控制位。

| 分组 | 变体 |
| :--- | :--- |
| 相位与恒等 | `GPhase(γ)`、`Id` |
| 通用与固定单比特门 | `U(θ,φ,λ)`、`X`、`Y`、`Z`、`H`、`S`、`Sdg`、`T`、`Tdg`、`Sx`、`Sxdg`、`P(λ)` |
| 单比特旋转 | `Rx(θ)`、`Ry(θ)`、`Rz(λ)` |
| 两比特受控门与交换 | `Cx`、`Cy`、`Cz`、`Ch`、`Csx`、`Swap` |
| 参数化两比特门 | `Crx(θ)`、`Cry(θ)`、`Crz(λ)`、`Cp(λ)`、`Cu(θ,φ,λ,γ)` |
| 两比特相互作用 | `Rxx(θ)`、`Ryy(θ)`、`Rzz(θ)` |
| 三比特门 | `Ccx`、`Cswap` |

角度单位为弧度。`U` 使用实首元约定：

```text
c = cos(θ/2), s = sin(θ/2), p(t) = exp(i t)
U(θ,φ,λ) = [[c,         -p(λ) s],
            [p(φ) s,   p(φ+λ) c]]
```

`Rz(λ) = diag(exp(-iλ/2), exp(iλ/2))`，而 `P(λ) = diag(1, exp(iλ))`。两者相差 `exp(iλ/2)` 的全局相位；受控后该相位成为相对相位，所以不能互换 `Rz` 与 `P`。

`GPhase(γ)` 没有裸目标，表示标量 `exp(iγ)`。`Cu` 的受控分支是 `exp(iγ) U(θ,φ,λ)`，其中 `γ` 属于受控操作的矩阵。完整矩阵注释见 [`StandardGate` 定义](../crates/ir/src/gate.rs)。

`inverse_gate()` 只处理无需修改参数的固定门；参数化门由内联器通过角度变换求逆。`is_clifford()` 仅对固定无参 Clifford 门返回 `true`，不会因某个运行期角度恰好特殊而改变结果。

### 复合门与 opaque 门

`GateTarget` 区分 `Standard(StandardGate)` 和 `User(GateId)`。用户定义由 `GateDef` 表示：

- `GateDefKind::Composite { body }`：具有实数形参、量子形参和门体。
- `GateDefKind::Opaque`：只有名称和签名，矩阵或实现由下游提供。

门体使用独立的 `GateBodyOp`，只允许门调用和屏障；操作数使用 `GateQubitId`。这在类型层隔离了门内形参与全局量子位。门定义至少需要一个量子形参；标准 `GPhase` 的零目标规则不适用于用户门头。

下面的 `pauli_pair` 先对 `a` 施加 `H`，再施加 `CX(a,b)`：

```rust
use qasmkit::common::Span;
use qasmkit::ir::{
    GateBodyOp, GateQubitId, GateTarget, InlineOptions, IrBuilder, StandardGate, VerifyOptions,
    inline_gates,
};

let s = Span::DUMMY;
let mut b = IrBuilder::new();
let q = b.add_qreg("q", 2, s).unwrap();
let q0 = b.qubit(q, 0, s).unwrap();
let q1 = b.qubit(q, 1, s).unwrap();

let pair = b.define_composite(
    "pauli_pair",
    vec![],
    vec!["a".into(), "b".into()],
    vec![
        GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::H),
            modifiers: vec![],
            params: vec![],
            targets: vec![GateQubitId::new(0)],
            span: s,
        },
        GateBodyOp::GateCall {
            target: GateTarget::Standard(StandardGate::Cx),
            modifiers: vec![],
            params: vec![],
            targets: vec![GateQubitId::new(0), GateQubitId::new(1)],
            span: s,
        },
    ],
    s,
).unwrap();
b.entry().gate(GateTarget::User(pair), vec![], &[q0, q1], s).unwrap();
let circuit = b.build_verified(&VerifyOptions::default()).unwrap();

let flat = inline_gates(&circuit, &InlineOptions::default()).unwrap();
assert!(flat.gates().is_empty());
assert_eq!(flat.block(flat.entry()).unwrap().ops.len(), 2);
```

### 有序修饰符

`Modifier<Q>` 支持：

- `Inv`：共轭转置。
- `Pow(Param)`：矩阵幂。
- `Controls(Vec<Control<Q>>)`：一组正控制或负控制；`Control::positive` 在 `|1>` 上激活，`Control::negative` 在 `|0>` 上激活。

修饰符按**从外到内**存储，矩阵作用顺序为**从内到外**。控制操作数也按外层到内层、组内书写顺序绑定，全部控制与裸目标必须互异。

`Pow(k)` 使用主值分支：内层酉矩阵的每个本征值写为 `exp(iα)`，其中 `-π < α ≤ π`，幂结果为 `exp(ikα)`。因此 `pow(0.5) @ inv @ x` 与 `inv @ pow(0.5) @ x` 不能因 `X` 自逆而视为同一修饰链。

需要手动添加修饰符时，使用 `BlockBuilder::push(Op::GateCall { .. })`；`BlockBuilder::gate` 始终生成空修饰链。

---

## 6. 屏障、测量、复位与条件

| 操作 | 当前表示与语义 |
| :--- | :--- |
| `Measure` | Z 基单比特测量；目的为单个可写位，`None` 表示丢弃结果 |
| `Reset` | 将单个量子位置为 `|0>` |
| `Barrier` | 同步所选量子位的逻辑层，不增加门层数 |
| `If` | 对布尔条件求值一次，执行一个结构块或二选一分支 |

屏障有三种紧凑目标：

- `BarrierTargets::All`：所有逻辑量子位。
- `BarrierTargets::Prefix(k)`：全局 ID 前缀 `0..k`；`Prefix(0)` 是空屏障。
- `BarrierTargets::Qubits(list)`：显式无重复列表；空列表表示无作用目标。

`All`、`Prefix` 与空 `Qubits` 能在不展开大位列表的情况下保留语义。`GateBarrierTargets::AllParams` 对门体提供对应的紧凑表示。

---

## 7. 校验入口与能力分级

### 三种校验方式

| 方法 | 复制行为 | 成功结果 | 失败结果 |
| :--- | :--- | :--- | :--- |
| `IrProgram::validate` | 不复制 | `IrCapabilities`，仅对当前快照有效 | `Vec<IrError>` |
| `IrProgram::verify` | 校验后复制整个程序 | `VerifiedIr` | `Vec<IrError>` |
| `IrProgram::into_verified` | 消费原程序，避免复制 | `VerifiedIr` | `(原 IrProgram, Vec<IrError>)` |

大程序优先使用 `into_verified`。`VerifiedIr::into_program` 可取回可编辑表；每次编辑后都要重新校验，因为缓存的能力摘要只属于原快照。需要可失败深拷贝（避免分配失败直接中止进程）时，可使用 `IrProgram::try_clone` 和 `VerifiedIr::try_clone`。

`VerifyOptions` 默认值：

| 字段 | 默认值 | 限制对象 |
| :--- | :--- | ---: |
| `max_qubits` | `1_000_000` | 逻辑位池大小，与模拟器状态空间无关 |
| `max_blocks` | `65_536` | 含入口的块数 |
| `max_ops` | `1_000_000` | 块与复合门体的累计操作数 |
| `max_block_depth` | `64` | 条件块嵌套，入口深度为 0 |
| `max_expr_nodes` | `1_000_000` | 表达式池节点数 |
| `max_expr_depth` | `256` | 表达式树高，根计为 1 |
| `max_gate_depth` | `64` | 全部门定义的静态调用链，含未调用门 |
| `max_errors` | `1_024` | 保留的诊断条数 |
| `max_table_entries` | `1_000_000` | 声明与门形参总量 |
| `max_operands` | `4_000_000` | 控制、目标、参数和表达式边等操作数 |
| `max_work` | `10_000_000` | 节点、边、文本和整数位宽检查工作 |
| `allow_non_finite_const` | `false` | 是否允许非有限实数供检查 |

`max_errors` 只截断报告，不改变校验结论；设为 `0` 时非法程序仍返回 `Err`，只是错误向量可能为空。预算耗尽同样属于失败。

### `IrCapabilities`

能力位描述从入口可达的执行需求，包括传递可达的门体；未被调用的定义仍需通过结构校验，但不污染能力摘要。

| 能力位 | 含义 |
| :--- | :--- |
| `MEASURE` / `MID_CIRCUIT_MEASURE` | 含测量 / 分支内测量、重复测量或测量后再次使用该量子位 |
| `RESET` | 含复位 |
| `FORWARD_BRANCH` / `ELSE_OR_SWITCH` | 单支 `If` / 含 `else` 的 `If` |
| `CLASSICAL_COMPUTE` | 显式经典初始化，或条件不符合 `Var == UnsignedInt` 形式（左侧可为标量 `Bit` 或整个 `BitReg`） |
| `DYNAMIC_ANGLES` | 门角度或幂指数读取可变经典存储 |
| `GATE_MODIFIERS` | 可达调用带修饰符 |
| `USER_GATES` / `OPAQUE_GATES` | 可达复合门 / opaque 调用 |
| `GLOBAL_PHASE` | 可达调用或传递门体含 `GPhase` |
| `HARDWARE_QUBITS` | 至少一个逻辑位具有物理绑定 |
| `GENERAL_POWER` | 幂超出可受控展开的静态整数类别 |

`contains(flags)` 检查指定位是否全部存在。`IrProfile` 是进一步归并的粗粒度档位。若同时符合多项，以下列表中靠后的档位优先。

- `PureUnitary`：纯酉、静态角度。
- `Static`：每次测量都是该量子位的最后一次非屏障操作，其他量子位仍可继续施门。
- `DynamicFeedback`：含分支、复位或中途测量。
- `FullHybrid`：含经典计算、动态角度或一般幂。

后端仍需检查具体门、修饰符、opaque 实现和运行期数值；`profile` 只是预筛。

---

## 8. 门内联与目标基集分解

```rust
use qasmkit::ir::{InlineBasis, InlineError, InlineOptions, VerifiedIr, inline_gates};

fn flatten(circuit: &VerifiedIr) -> Result<VerifiedIr, InlineError> {
    let mut options = InlineOptions::default();
    options.basis = InlineBasis::UniversalUCx;
    inline_gates(circuit, &options)
}
```

三种模式：

| `InlineBasis` | 行为 |
| :--- | :--- |
| `AllStandard`（默认） | 展开可达复合门；标准门与 opaque 调用保留有序修饰链 |
| `UniversalUCx` | 分解为裸 `{U, Cx, GPhase}`；可另允许裸 opaque |
| `Custom(Vec<StandardGate>)` | 只保留列表中的裸标准门；可另允许裸 opaque |

内联器绑定实参、映射门内量子形参、展开门体屏障，并在取逆时反转门体顺序。控制传播到门体操作，负控制在严格基集下通过前后 `X` 共轭实现。标准门分解和逆变换保留完整酉矩阵，包括全局相位。

静态整数幂可按受控次数展开；负幂同时求逆，零次幂可消去调用。消去调用前仍会检查参数、其他指数和必要的运行期义务。非整数或动态幂不能随意分配到复合门各项。

若动态实参的代换会丢弃或重复经典读取，内联返回 `InlineError::UnsupportedArgument`。严格基集无法消除修饰符或缺少分解时，分别返回 `UnsupportedModifier` 或 `UnsupportedBasis`。任何失败都不会发布部分 `VerifiedIr`，输入因按引用传入而保持原样。

主要 `InlineOptions`：

| 字段 | 默认值 | 用途 |
| :--- | :--- | ---: |
| `basis` | `AllStandard` | 输出基集 |
| `allow_opaque` | `true` | 是否允许可达 opaque；严格模式仍只允许裸 opaque |
| `max_inlined_ops` | `1_000_000` | 输出块中的指令数 |
| `max_call_depth` | `64` | 复合门展开深度 |
| `max_pow_unroll` | `1_024` | 同一修饰链累计整数重复次数 |
| `max_generated_exprs` | `1_000_000` | 代换与分解生成的表达式节点，含中间副本 |
| `max_work` | `10_000_000` | 访问、代换、控制传播和屏障展开工作 |
| `prune_unused_gates` | `true` | 删除不再引用的复合定义，并重映射保留的 opaque ID |
| `verify` | `VerifyOptions::default()` | 输出重新校验的预算与数值策略 |

内联会改变操作数和 `GateId`。比较前后语义时应比较完整酉操作、测量和条件行为，不能直接假定表索引或源码形状不变。

`InlineError::to_diagnostics()` 将错误转换为带位置的诊断，错误码为 `IRI001`–`IRI007`；`Verification` 变体保留底层 `IrError` 列表。

---

## 9. 电路统计与逻辑深度

`analyze_stats(&VerifiedIr, &StatsOptions)` 返回 `CircuitStats`，包括：

- 声明规模：量子位、量子寄存器、经典位、变量、复合门与 opaque 定义、可达块。
- 操作规模：总操作数、各标准门/用户门调用次数、单比特/两比特/多比特门数。
- 非酉操作：测量、复位、屏障和条件操作数。
- `depth`、`capabilities` 与 `profile`。

计数规则：

1. 入口可达的每个语法块计一次；两个分支都计入，但不按运行路径求和或按循环次数外推。
2. 未内联的复合调用计作一次用户门和一层，门体不重复计入。需要展开后的门数时，先运行 `inline_gates`。
3. 门宽按所有控制位与裸目标之和分类。无控 `GPhase` 宽度为零，只计入门频次与总操作数。
4. 标准门计数按 `StandardGate::ALL` 排序，用户门计数按 `GateId` 排序，只保留非零项。
5. `total_ops` 包含 `GPhase`、屏障和 `If`；门定义总数统计整个声明表。

### `DepthEstimate`

静态直线电路可返回 `Exact(u64)`：

- 门、测量和复位把所涉量子位推进到 `1 + max(相关位当前层数)`。
- 控制位参与门的层数计算。
- 屏障把所涉及的位同步到其中的最大层，自身不增加一层；空屏障无动作。
- 无控 `GPhase` 没有量子位，不增加深度。

出现分支、动态角度或经典计算时返回 `Dynamic`。该指标是量子逻辑层数，不包含经典读写延迟、硬件门时长或路由成本。直线中的复位和中途测量仍可具有精确逻辑深度，即使其 `IrProfile` 是 `DynamicFeedback`。

`StatsOptions::max_work` 默认 `10_000_000`，覆盖声明、操作、修饰符、屏障前缀扫描以及稠密层数组的初始化/复制。超限和分配失败分别产生 `IRS001`、`IRS002` 诊断。

---

## 10. 错误处理与集成检查

推荐在工具边界统一转换诊断：

```rust
use qasmkit::common::render_diagnostics;
use qasmkit::ir::{IrProgram, VerifyOptions};

let program = IrProgram::default();
let sources = qasmkit::common::SourceMap::new();
match program.into_verified(&VerifyOptions::default()) {
    Ok(circuit) => {
        assert_eq!(circuit.num_qubits(), 0);
    }
    Err((_program, errors)) => {
        let diagnostics: Vec<_> = errors.iter().map(|e| e.to_diagnostic()).collect();
        eprintln!("{}", render_diagnostics(&diagnostics, &sources));
    }
}
```

处理真实源码时，`sources` 应包含 `Span` 指向的文件；上例使用空 `SourceMap` 是因为程序完全由合成节点组成。

常见校验码：

| 错误码 | 类别 |
| :--- | :--- |
| `IR001` | 资源预算、表容量或分配失败 |
| `IR002`–`IR004` | 寄存器布局、声明名、物理位绑定 |
| `IR005`–`IR008` | 句柄、块树、表达式树、门递归 |
| `IR009` / `IR010` | 表达式作用域 / 量子位重叠 |
| `IR011`–`IR014` | 门签名、经典位下标和类型 |
| `IR016`–`IR018` | 门头、数值常量、修饰符 |
| `IR020` / `IR022` / `IR024` | 只读写入、数学函数签名、声明初始化 |

接入下游前，建议依次确认：

1. 输入是 `VerifiedIr`，并且后续编辑已重新校验。
2. 根据 `capabilities()` 预筛后，再逐项核对后端支持的门、修饰符与 opaque 签名。
3. 全局相位策略符合消费者要求，受控场景保留相对相位。
4. 变换后重新读取 ID、声明和操作，不复用旧表句柄。
5. 为不可信输入设置合理的构造、校验、内联、统计和导出预算。

## 相关文档

- [CPU 仿真、采样与参数扫描](./sim.md)
- [QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md)
- [QASM 3 与 IR 双向转换](./qasm3/ir-conversion.md)
- [QASM 2 读取与分析](./qasm2/analyzing-circuits.md)
- [QASM 3 读取与分析](./qasm3/analyzing-circuits.md)
- [标准门、修饰符与完整矩阵约定](../crates/ir/src/gate.rs)
- [程序表与操作定义](../crates/ir/src/program.rs)
- 逐类型和方法签名：运行 `cargo doc -p qasmkit-ir --no-deps --open`
