# 读取与分析 OpenQASM 2 电路

本指南面向**量子模拟器、编译器和电路分析工具开发者**，介绍如何通过 `qasmkit::qasm2` 读取源码、校验正确性、查询符号表、展开寄存器广播与门定义。

---

## 1. 一站式分析：`analyze` 与 `analyze_with_options`

绝大多数场景推荐直接使用一站式入口：

```rust
use qasmkit::common::RenderOptions;
use qasmkit::qasm2;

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

// 失败时打印带上下文的诊断信息
let Some(verified) = out.verified() else {
    eprintln!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
    return;
};

// `verified` 通过 Deref 直接暴露 ResolvedProgram 的只读方法
assert_eq!(verified.total_qubits(), 2);
assert_eq!(verified.total_clbits(), 2);
```

### 无损拆包：`into_parts()`

`out.into_verified()` 会返回 `Result<VerifiedProgram, Vec<Diagnostic>>`，在出错时会释放 `SourceMap`。如果你希望在消费所有权的同时**保留 `SourceMap`、警告（warnings）、注释与 `include` 边**，使用 `into_parts()`：

```rust
use qasmkit::common::render_diagnostics;
use qasmkit::qasm2;

let out = qasm2::analyze("demo.qasm", "qreg q[1]; creg c[1]; if (c == 5) U(0, 0, 0) q[0];");
let parts = out.into_parts();

match parts.program {
    Ok(verified) => {
        // 即使通过验证，也可能存在警告（如 Q2S018）
        if !parts.diagnostics.is_empty() {
            eprintln!("{}", render_diagnostics(&parts.diagnostics, &parts.sources));
        }
        println!("操作数: {}", verified.operations().len());
    }
    Err(_partial) => {
        eprintln!(
            "分析失败:\n{}",
            render_diagnostics(&parts.diagnostics, &parts.sources)
        );
    }
}
```

---

## 2. 查询寄存器、门定义与操作

`ResolvedProgram` 用紧凑的 `u32` 句柄（`QRegId`、`CRegId`、`GateId`、`ParamId`、`GateQubitId`）替代重复字符串查找，同时也提供按名称查找：

```rust
use qasmkit::qasm2::{self, GateKind, ResolvedOp};

let src = r#"
OPENQASM 2.0;
qreg q[2];
creg c[2];
gate my_rx(theta) a { U(theta, -pi/2, pi/2) a; }
my_rx(pi / 4) q[0];
"#;

let out = qasm2::analyze("query.qasm", src);
let prog = out.verified().unwrap();

// 1) 按名称或句柄查寄存器
let q = prog.qreg_by_name("q").unwrap();
assert_eq!(q.size(), 2);
assert_eq!(prog.qreg(q.id()).unwrap().name(), "q");

// 2) 检查门定义类型（支持穷尽 match）
let gate = prog.gate_by_name("my_rx").unwrap();
assert!(gate.is_user());
match gate.kind() {
    GateKind::User { params, qubits, body } => {
        println!(
            "gate {}({}) {:?}: {} 条门体操作",
            gate.name(),
            params.len(),
            qubits.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            body.len()
        );
    }
    GateKind::Opaque { .. } => println!("opaque gate"),
    GateKind::CustomBuiltin => println!("custom built-in gate"),
}

// 3) 遍历顶层操作并读取常量角度求值结果
for op in prog.operations() {
    match op {
        ResolvedOp::GateCall { gate, params, qubits, .. } => {
            let sym = prog.gate(*gate).unwrap();
            let angles: Vec<Option<f64>> = params.iter().map(|a| a.value).collect();
            println!("call {}({angles:?}) on {qubits:?}", sym.name());
        }
        ResolvedOp::UGate { theta, phi, lambda, target, .. } => {
            println!("U({:?}, {:?}, {:?}) {target:?}", theta.value, phi.value, lambda.value);
        }
        ResolvedOp::CxGate { control, target, .. } => println!("CX {control:?}, {target:?}"),
        ResolvedOp::Measure { qubit, clbit, .. } => println!("measure {qubit:?} -> {clbit:?}"),
        ResolvedOp::Reset { target, .. } => println!("reset {target:?}"),
        ResolvedOp::Barrier { targets, .. } => println!("barrier ({} targets)", targets.len()),
        ResolvedOp::If { condition, op, .. } => {
            let creg = prog.creg(condition.register).unwrap().name();
            println!("if ({creg} == {}) {op:?}", condition.value);
        }
    }
}
```

### 对门体表达式求值（`GateExpr::evaluate`）

顶层操作的角度已经预求值为 `ConstAngle { expr, value, span }`。用户自定义门体内的角度表达式保留为符号形式 `GateExpr`（避免未调用门里的 `1/0` 或参量表达式过早求值），你在展开门体时传入实参即可求值：

```rust
use qasmkit::qasm2::{self, GateKind, ResolvedGateOp};

let out = qasm2::analyze(
    "g.qasm",
    "gate rz2(theta) a { U(0, 0, theta * 2) a; } qreg q[1];",
);
let prog = out.verified().unwrap();
let gate = prog.gate_by_name("rz2").unwrap();

if let GateKind::User { body, .. } = gate.kind() {
    if let ResolvedGateOp::UGate { lambda, .. } = &body[0] {
        // 按 ParamId::index() 顺序传入实参
        let evaluated = lambda.evaluate(&[0.5]);
        assert_eq!(evaluated, Some(1.0));
    }
}
```

---

## 3. 寄存器广播与条件执行展开

OpenQASM 2 允许把操作作用在整个寄存器上（例如 `h q;`、`cx a, b;`、`measure q -> c;`）。QasmKit 保留紧凑的寄存器级 `ResolvedOp`，并提供两种展开方式：

### 推荐：带上限的 `collect_expanded(op, max_ops)`

面对不可信输入（例如恶意声明 `qreg q[1000000000]; h q;`），用 `collect_expanded` 限制单次展开规模。`max_ops` 对普通广播限制操作数，对屏障限制要收集的目标比特数。超限时返回 `Err(BroadcastLimitExceeded)`。

```rust
use qasmkit::qasm2::{self, ExpandedOp};

let src = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[3];
creg c[3];
if (c == 0) measure q -> c;
"#;

let out = qasm2::analyze("cond.qasm", src);
let prog = out.verified().unwrap();
let op = &prog.operations()[0];

let group = prog.collect_expanded(op, 1_000).expect("within limit");

// 重要：外层 if 条件保留在整组操作之外（而非拆成 3 次独立条件判断）
assert!(group.condition.is_some());
assert_eq!(group.ops.len(), 3);
for item in &group.ops {
    if let ExpandedOp::Measure { qubit, clbit, .. } = item {
        println!("q[{}] -> c[{}]", qubit.index, clbit.index);
    }
}
```

> **语义说明**：对 `if (c == 0) measure q -> c;`，QasmKit 严格遵循 OpenQASM 2 论文的语句级 `if` 语义——`condition` 挂在整组 `ExpandedGroup` / `MaterializedGroup` 外层，避免首比特测量改写 `c` 后错误跳过后续比特。详见 [规范兼容性与差异](./compatibility.md)。

### 惰性流式遍历：`iter_expanded` 与 `iter_barrier_qubits`

- 对非 `Barrier` 操作，`prog.iter_expanded(op)` 逐个产出 `ExpandedOp`，无需一次收集整个广播结果。
- 对 `ResolvedOp::Barrier`，直接调用 `iter_expanded(op).ops.next()` 会一次性把目标比特展平到 `Vec<Qubit>`。处理不可信宽度时，可改用 `ops.try_next(max_barrier_qubits)`，超限时返回 `Err(BroadcastLimitExceeded)` 且不推进迭代器。只需要逐位访问时，使用 `iter_barrier_qubits`。

```rust
use qasmkit::qasm2::{self, ResolvedOp};

let out = qasm2::analyze("barrier.qasm", "qreg a[2]; qreg b[1]; barrier;");
let prog = out.verified().unwrap();

if let ResolvedOp::Barrier { targets, .. } = &prog.operations()[0] {
    for qubit in prog.iter_barrier_qubits(targets) {
        let reg_name = prog.qreg(qubit.reg).unwrap().name();
        println!("barrier qubit {reg_name}[{}]", qubit.index);
    }
}
```

---

## 4. 注入目标硬件的自定义内建门（`CustomGateSig`）

如果你的后端原生支持某些未在 `qelib1.inc` 中声明的门（如 `iswap`、`ecr`、`syc`），可以通过 `SemanticOptions::custom_gates` 预先注入签名，调用方无需在源码中写 `opaque` 或 `gate`：

```rust
use qasmkit::common::NoopIncludeResolver;
use qasmkit::qasm2::{self, AnalyzeOptions, CustomGateSig, SemanticOptions};

let sem = SemanticOptions::strict()
    .with_custom_gates(vec![CustomGateSig::new("iswap", 0, 2)]);
let opts = AnalyzeOptions::strict().with_semantic(sem);

let src = "OPENQASM 2.0;\nqreg q[2];\niswap q[0], q[1];\n";
let out = qasm2::analyze_with_options("hw.qasm", src, &NoopIncludeResolver, &opts);

let prog = out.verified().unwrap();
let sym = prog.gate_by_name("iswap").unwrap();
assert!(sym.is_custom_builtin());
```

关于导出包含自定义内建门的电路，见 [程序构造与规范代码生成](./building-and-emitting.md#4-导出自定义内建门custombuiltinemit)。

---

## 5. 超宽经典寄存器与 `UnsignedInt`

寄存器宽度受宿主 `usize` 限制，但可以超过 64 位（例如 `creg c[256];`）。`Condition.value` 使用 `UnsignedInt` 存储规范十进制无符号整数，支持：

- `to_u64()` / `to_u128()`（安全转换，溢出返回 `None`）
- `exceeds_bit_width(bits)`（精确判断 `value >= 2^bits`）
- `as_str()`、`is_zero()`、精确数值顺序比较（`Ord` / `PartialOrd`）以及 `From<u64>` / `FromStr`

---

## 6. 手动分阶段调用时的注意事项

如果你不走 `analyze*`，而是手动组合 `parse` → `expand` → `analyze_program`，请务必**在每个阶段检查 `has_errors()`**：

- `analyze_program` 只能看到展开后的 `statements` 切片，无法得知 `parse` 阶段是否丢弃过语法错误或 `expand` 阶段是否跳过了缺失的 `include`。
- `expand` 只使用传入的解析器。若要自动加载内置 `qelib1.inc`，并让根文件和引入文件[共享 token 预算](./includes-and-stdlib.md#5-循环检测重复引入去重与展开预算)，请使用 `analyze_with_options`。

---

## 7. 在 QASM 2 与 IR 之间转换

只依赖 `qasmkit-qasm2` 即可完成下面的往返。使用根库时，将第一行换成 `use qasmkit::qasm2;` 即可。

```rust
use qasmkit_qasm2 as qasm2;

let src = "OPENQASM 2.0; qreg q[2]; creg c[2]; CX q[0],q[1]; measure q -> c;";
let input = qasm2::analyze("input.qasm", src).into_verified().unwrap();
let ir = input.to_ir(&qasm2::ToIrOptions::default()).unwrap();
let output = qasm2::from_ir(&ir, &qasm2::FromIrOptions::default()).unwrap();
assert!(!output.has_phase_loss());
let text = qasm2::emit(&output.into_program()).unwrap();
let checked = qasm2::analyze("output.qasm", &text).into_verified().unwrap();
assert_eq!(checked.total_qubits(), 2);
```

`input.to_ir(&options)` 等价于 `qasm2::to_ir(&input, &options)`。转换会展开寄存器广播，往返后源码的拼写、注释和 `include` 布局可能改变。

完整的 U 相位约定、可信标准库识别、条件回折、可表示子集、转换预算与错误码见 [QASM 2 与 IR 双向转换](./ir-conversion.md)；构造、内联和统计见 [IR 中间表示](../ir.md)。

---

## 相关文档

- 双向转换的完整规则：[QASM 2 与 IR 双向转换](./ir-conversion.md)
- IR 构造、校验、内联与统计：[IR 中间表示](../ir.md)
- 配置自定义文件与 `qelib1.inc`：[Include 机制与标准库](./includes-and-stdlib.md)
- 查看全部语义检查开关：[配置项速查表](./options-reference.md)
- 查看全部语义诊断码（`Q2S001`–`Q2S021`）：[诊断码与错误速查表](./diagnostics-reference.md)
