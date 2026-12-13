# 快速上手

本页带你在 5 分钟内跑通 QasmKit 最常用的 3 个场景：**读取并校验 OpenQASM 2 电路**、**处理自定义 `include`**、以及**用 Rust 代码构造电路并导出标准 OpenQASM 2.0**。

---

## 1. 添加依赖

QasmKit 使用 **Rust Edition 2024**（纯 `std`，无第三方依赖）。在你的 `Cargo.toml` 中引入根门面库 `qasmkit`：

```toml
[dependencies]
qasmkit = { path = "/path/to/qasmkit" }
# 或通过 Git 仓库引入：
# qasmkit = { git = "https://github.com/jianjian01/qasmkit" }
```

如果只需要部分能力，也可以直接按需依赖子 crate（`qasmkit-common`、`qasmkit-ir`、`qasmkit-qasm2`）。QASM 2 前端已经包含 IR 双向转换入口。要对转换后的电路进行采样或计算期望值，请另行添加 [qasmkit-sim](sim.md)。

---

## 2. 场景一：解析、校验并遍历电路操作

最常见的入口是 `qasmkit::qasm2::analyze`：一步完成**词法 → 语法 → 内置 `qelib1.inc` 展开 → 语义分析**。

```rust
use qasmkit::common::RenderOptions;
use qasmkit::qasm2::{self, ExpandedOp};

fn main() {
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

    // 1) 若存在任何错误，直接渲染类 rustc 风格的诊断信息
    let Some(verified) = out.verified() else {
        eprintln!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
        return;
    };

    // 2) VerifiedProgram 实现了 Deref<Target = ResolvedProgram>，可直接读取符号表
    println!(
        "总量子比特: {}, 总经典比特: {}",
        verified.total_qubits(),
        verified.total_clbits()
    );

    // 3) 将整寄存器广播操作（如 `measure q -> c;`）安全展开为单比特指令
    for op in verified.operations() {
        let group = verified.collect_expanded(op, 10_000).expect("within op limit");
        for item in group.ops {
            match item {
                ExpandedOp::GateCall { gate, qubits, .. } => {
                    let name = verified.gate(gate).unwrap().name();
                    println!("gate {name} -> {qubits:?}");
                }
                ExpandedOp::Measure { qubit, clbit, .. } => {
                    println!("measure {qubit:?} -> {clbit:?}");
                }
                _ => {}
            }
        }
    }
}
```

> **提示**：标准头文件 `qelib1.inc` 已经内嵌在库中，默认使用论文原版 23 门（`Qelib1::Spec`）。如果输入依赖 Qiskit 扩展门（如 `swap`、`p`、`sx`、`rzz`），见下一节或 [Include 机制与标准库](./qasm2/includes-and-stdlib.md)。

---

## 3. 场景二：自定义 `include` 与严格模式

QasmKit **不直接访问文件系统**，因此可以无缝运行在 WASM、浏览器或沙箱环境中。自定义子文件通过 `MemoryIncludeResolver`（或你自己实现的 `IncludeResolver`）传入：

```rust
use qasmkit::common::MemoryIncludeResolver;
use qasmkit::qasm2::{self, AnalyzeOptions, Qelib1};

fn main() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("helpers.inc", "gate bell a, b { h a; cx a, b; }");

    let main_src = r#"
OPENQASM 2.0;
include "qelib1.inc";
include "helpers.inc";
qreg q[2];
bell q[0], q[1];
swap q[0], q[1];
"#;

    // 使用严格模式 + 内置 42 门 Qiskit Legacy 标准库（包含 swap）
    let options = AnalyzeOptions::strict().with_qelib1(Qelib1::QiskitLegacy);
    let out = qasm2::analyze_with_options("main.qasm", main_src, &resolver, &options);

    assert!(out.verified().is_some(), "{}", out.render_diagnostics());
}
```

---

## 4. 场景三：用代码构建电路并导出严格 OpenQASM 2.0

使用 `ProgramBuilder` 以流式 API 组装 AST，再调用 `qasm2::emit` 生成规范化的严格 OpenQASM 2.0 文本：

```rust
use qasmkit::qasm2::{self, Argument, Expr, ProgramBuilder};

fn main() {
    let mut b = ProgramBuilder::new();
    b.include("qelib1.inc")
        .qreg("q", 2)
        .creg("c", 2)
        .call("h", vec![], vec![Argument::indexed("q", 0)])
        .call(
            "rz",
            vec![Expr::div(Expr::pi_lit(), Expr::int(2))],
            vec![Argument::indexed("q", 0)],
        )
        .call(
            "cx",
            vec![],
            vec![Argument::indexed("q", 0), Argument::indexed("q", 1)],
        )
        .measure(Argument::reg("q"), Argument::reg("c"));

    let program = b.build();
    let qasm = qasm2::emit(&program).expect("valid OpenQASM 2.0");
    println!("{qasm}");
}
```

输出为：

```qasm
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
rz(pi / 2) q[0];
cx q[0], q[1];
measure q -> c;
```

---

## 5. 下一步

- 了解流水线与 `strict` / `relaxed` 设计：[核心概念](./concepts.md)
- 深入消费语义模型与条件广播：[读取与分析电路](./qasm2/analyzing-circuits.md)
- 了解如何将不规范 QASM 清洗为严格 2.0：[程序构造与规范代码生成](./qasm2/building-and-emitting.md)
- 构造、校验、内联和统计 IR：[IR 中间表示](./ir.md)
- 转换 QASM 2 与 IR 并处理相位：[QASM 2 与 IR 双向转换](./qasm2/ir-conversion.md)
- 运行态向量仿真、采样、期望值计算与参数扫描：[仿真指南](./sim.md)
- 浏览本地完整 Rustdoc：运行 `cargo doc --workspace --no-deps --open`
