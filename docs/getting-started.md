# Rust 快速上手

这里从 Rust 程序中读取 OpenQASM 2 电路、运行 OpenQASM 3 采样，再演示如何提供包含文件和用代码构建电路。每段 Rust 示例都可以单独放进 `src/main.rs` 运行。

## 1. 添加依赖

准备 Rust 1.91 或更新版本和一份 QasmKit 源码检出。在你的 `Cargo.toml` 中把路径替换为本地仓库位置。后面的 QASM 3 采样示例需要额外依赖 `qasmkit-sim`。

```toml
[dependencies]
qasmkit = { path = "/path/to/qasmkit" }
qasmkit-sim = { path = "/path/to/qasmkit/crates/sim" }
```

门面库 `qasmkit` 提供 `common`、`ir`、`qasm2` 和 `qasm3`。如果只需要某个模块，也可以在 `Cargo.toml` 中直接依赖对应的子 crate。

## 2. 分析 OpenQASM 2 并读取电路操作

`qasm2::analyze` 会解析源码、展开内置的 `qelib1.inc` 并检查语义。这个例子把整寄存器测量展开为两条单比特操作。输入不合法时，可用同一个结果对象渲染源码诊断。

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

    let Some(verified) = out.verified() else {
        eprintln!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
        return;
    };

    println!(
        "总量子比特: {}, 总经典比特: {}",
        verified.total_qubits(),
        verified.total_clbits()
    );

    // 每次最多展开 10_000 项，超出时报告预算错误。
    for op in verified.operations() {
        let group = match verified.collect_expanded(op, 10_000) {
            Ok(group) => group,
            Err(err) => {
                eprintln!("{err}");
                return;
            }
        };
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

`verified.operations()` 保留源码里的寄存器级操作，`collect_expanded` 按设定的上限展开。在比较宽的电路里也可以边展开边消费，方法见 [QASM 2 电路分析指南](./qasm2/analyzing-circuits.md)。

## 3. 用 OpenQASM 3 运行一次采样

这个例子把 OpenQASM 3.1 的 Bell 电路转成 IR，再采样 128 次。`reset q;` 声明量子位的初始状态，`bit[2] c = measure q;` 把测量写入经典存储。

```rust
use qasmkit::common::{Diagnostic, RenderOptions, render_diagnostics_with};
use qasmkit::qasm3;
use qasmkit_sim::{RunOptions, Simulator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
OPENQASM 3.1;
include "stdgates.inc";
qubit[2] q;
reset q;
h q[0];
cx q[0], q[1];
bit[2] c = measure q;
"#;

    let analysis = qasm3::analyze("bell.qasm", source);
    let sources = &analysis.expansion().sources;
    let render = |diagnostics: &[Diagnostic]| {
        render_diagnostics_with(diagnostics, sources, &RenderOptions::rich())
    };
    let verified = analysis.verified().ok_or_else(|| render(&analysis.diagnostics))?;
    let ir = qasm3::to_ir(verified).map_err(|err| render(std::slice::from_ref(&err)))?;

    let mut run = RunOptions::default();
    run.shots = 128;
    run.seed = 42;
    let result = Simulator::default().sample(&ir, &run)?;
    assert_eq!(result.counts.iter().map(|(_, count)| count).sum::<u64>(), 128);
    for (bits, count) in result.counts {
        assert!(matches!(bits.to_string().as_str(), "00" | "11"));
        println!("{bits}: {count}");
    }
    Ok(())
}
```

前端分析通过后，`to_ir` 还会检查构造是否在转换范围内，以及初始化能否得到证明。比如去掉例子中的 `reset` 会触发 `Q3C002`。需要处理循环、时序或动态索引时，先查 [QASM 3 转换指南](./qasm3/ir-conversion.md)。采样模式与资源预算见[仿真指南](./sim.md)。

## 4. 提供内存中的包含文件

Rust 前端通过 `IncludeResolver` 向宿主请求文件。用 `MemoryIncludeResolver` 可以直接从字符串提供 `helpers.inc`，这也适合测试或编辑器里还没保存的文件。

这个 QASM 2 例子使用严格预设，同时显式选用含 `swap` 的 `Qelib1::QiskitLegacy`。预设和标准门库可以分别选择。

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

    let options = AnalyzeOptions::strict().with_qelib1(Qelib1::QiskitLegacy);
    let out = qasm2::analyze_with_options("main.qasm", main_src, &resolver, &options);

    assert!(out.verified().is_some(), "{}", out.render_diagnostics());
}
```

QASM 3 使用同一包含文件接口。库文件名、版本继承和解析策略见 [QASM 2 包含文件指南](./qasm2/includes-and-stdlib.md)及 [QASM 3 包含文件指南](./qasm3/includes-and-stdlib.md)。

## 5. 从 Rust 构建并导出 OpenQASM 2

用 `ProgramBuilder` 组装 AST，再调用 `qasm2::emit` 生成规范化源码。生成后可以重新分析，检查门和寄存器是否在选定预设下有效。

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
    let qasm = qasm2::emit(&program).expect("可生成的 OpenQASM 2.0 源码");
    let checked = qasm2::analyze_with_options(
        "generated.qasm",
        &qasm,
        &qasmkit::common::NoopIncludeResolver,
        &qasm2::AnalyzeOptions::strict(),
    );
    assert!(checked.verified().is_some(), "{}", checked.render_diagnostics());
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

生成语法与重新验证的关系见 [QASM 2 源码生成指南](./qasm2/building-and-emitting.md)。如果要构造带版本号、类型或门修饰符的 QASM 3 程序，可以使用 [QASM 3 的 ProgramBuilder](./qasm3/building-and-emitting.md)。

## 继续阅读

- [核心概念](./concepts.md)说明如何根据任务选择解析、验证、生成或执行入口。
- [IR 指南](./ir.md)说明如何构造语言无关的电路、查询能力并做分析与变换。
- [文档索引](./README.md)汇总各语言的指南、配置选项和诊断码。
