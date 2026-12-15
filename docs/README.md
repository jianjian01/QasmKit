# QasmKit 文档

QasmKit 可以帮你从源码拿到语法树、符号和诊断，也能把可转换的电路交给 IR 或 CPU 仿真器。先选日常使用的接口，再按需要查对应方言的规则。

## 先跑起来

| 你要做什么 | 推荐入口 |
| --- | --- |
| 在终端或 CI 里检查文件、生成源码、采样或读取 JSON 结果 | [命令行指南](./cli.md) |
| 在 Rust 中分析 QASM 2 或 QASM 3，构建或采样一个电路 | [Rust 快速上手](./getting-started.md) |
| 在 Python 中处理源码、查询符号或运行电路 | [Python 教程](./python.md) |
| 在浏览器、Node.js 或 WASI 中分析、转换或仿真电路 | [WebAssembly 指南](./wasm.md) |
| 在 C11 或 C++17 项目中分析、遍历 IR 或运行仿真器 | [C / C++ 指南](./c-cpp.md) |
| 为 IDE 或 Linter 选择入口，理解分析通过后还能做什么 | [核心概念](./concepts.md) |

## Rust 前端指南

| 任务 | OpenQASM 2.0 | OpenQASM 3.0 / 3.1 |
| --- | --- | --- |
| 解析、分析和遍历程序 | [读电路与展开广播](./qasm2/analyzing-circuits.md) | [读程序与查询语义信息](./qasm3/analyzing-circuits.md) |
| 配置包含文件和内置标准库 | [`include` 与 `qelib1.inc`](./qasm2/includes-and-stdlib.md) | [`include` 与 `stdgates.inc`](./qasm3/includes-and-stdlib.md) |
| 用 Builder 构造程序或输出规范源码 | [构造与生成 QASM 2](./qasm2/building-and-emitting.md) | [构造与生成 QASM 3](./qasm3/building-and-emitting.md) |
| 处理诊断、错误恢复和 LSP 位置 | [QASM 2 工具集成](./qasm2/diagnostics-and-tooling.md) | [QASM 3 工具集成](./qasm3/diagnostics-and-tooling.md) |
| 将电路导入 IR，或者从 IR 导出源码 | [QASM 2 转换指南](./qasm2/ir-conversion.md) | [QASM 3 转换指南](./qasm3/ir-conversion.md) |
| 查询兼容性与实现边界 | [QASM 2 兼容性](./qasm2/compatibility.md) | [QASM 3 兼容性](./qasm3/compatibility.md) |
| 查询配置与预算 | [QASM 2 配置参考](./qasm2/options-reference.md) | [QASM 3 配置参考](./qasm3/options-reference.md) |
| 按诊断码或错误类型查原因 | [QASM 2 诊断参考](./qasm2/diagnostics-reference.md) | [QASM 3 诊断参考](./qasm3/diagnostics-reference.md) |

需要核对 Rust 类型、方法签名或 trait 时，在仓库中运行 `cargo doc --workspace --no-deps --open`。

## 电路 IR 和仿真

- [IR 指南](./ir.md)介绍如何构造和校验电路、查询能力、做门内联和基集分解，以及如何解读统计结果。
- [仿真指南](./sim.md)说明如何从已验证的 IR 编译执行计划、选择采样方式、计算期望值和检查资源预算。

## Python 进阶

- [语法结构](./python-syntax.md)介绍 token、AST 和节点字段。
- [遍历与改写](./python-editing.md)介绍访问器、转换器与批量源码编辑。
- [扩展前端](./python-extensions.md)介绍门库和项目检查规则。
- [编辑器集成](./python-editor.md)介绍 UTF-16 坐标、增量解析和完整解析回退。
