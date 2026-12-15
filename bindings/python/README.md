# QasmKit for Python

QasmKit 为 OpenQASM 2.0、3.0 和 3.1 提供纯原生扩展的 Python 绑定（无需 NumPy 或其他量子 SDK），支持词法与语法分析、语义检查、源码编辑、IR 转换，以及 CPU 仿真（采样、态向量、Pauli 期望值和 Clifford 稳定子采样）。包内附带完整类型标注（`.pyi`）与离线指南。

## 安装

需要启用 GIL 的 CPython 3.11 或更新版本：

```sh
python -m pip install qasmkit
```

预发布版本：

```sh
python -m pip install --pre qasmkit
```

## 常用入口速览

| 场景 | 调用 | 说明 |
| :--- | :--- | :--- |
| 分词 / 语法高亮 | `q.lex(text)` | 返回完整保留空白与注释的 `TokenStream` 及 UTF-16 坐标 |
| 语法分析 / 自定义导入 | `q.parse(text)` | 返回带错误恢复的语法树与 token |
| 语义分析与诊断收集 | `q.analyze(text)` | 不抛异常，返回含 `ok`、`diagnostics`、`program` 的 `Analysis` |
| 字符串快速加载 | `q.loads(text)` / `q.loads_circuit(text)` | 直接返回 `Program` 或 `Circuit`，失败抛出 `QasmError` |
| 磁盘文件加载 | `q.load(path)` / `q.load_circuit(path)` | 读取 UTF-8 根文件并按安全路径规则解析 `include` |

## 基础用法

### 1. 解析、转换为 IR 并运行采样

```python
import qasmkit as q

circuit = q.loads_circuit("""
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
""")

counts = circuit.sample(shots=1024, seed=42)
assert sum(counts.values()) == 1024
print(counts)
```

### 2. 批量收集结构化诊断与虚拟 `include`

```python
import qasmkit as q

analysis = q.analyze(
    'OPENQASM 2.0;\ninclude "custom.inc";\nqreg q[1];\nflip q[0];\n',
    includes={"custom.inc": "gate flip a { U(pi, 0, pi) a; }\n"},
)
assert analysis.ok
program = analysis.program
assert program is not None

ir = program.to_ir()
print(ir.stats())
```

## 文档

- [Python 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)
- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [语言规范兼容性](https://github.com/jianjian01/QasmKit#支持范围与边界)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# QasmKit for Python (English)

QasmKit provides native Python bindings for OpenQASM 2.0, 3.0, and 3.1 (no NumPy or external quantum SDK required), supporting lexing, parsing, semantic checking, source editing, IR lowering, and CPU simulation (sampling, statevector, Pauli expectation values, and Clifford stabilizer sampling). The package ships with complete `.pyi` type stubs and offline guides.

## Installation

Requires GIL-enabled CPython 3.11 or newer:

```sh
python -m pip install qasmkit
```

Pre-release version:

```sh
python -m pip install --pre qasmkit
```

## Common Entry Points

| Use Case | Call | Description |
| :--- | :--- | :--- |
| Lexing / highlighting | `q.lex(text)` | Returns lossless `TokenStream` with UTF-16 coordinates |
| Parsing / custom import | `q.parse(text)` | Returns error-recovering syntax tree and tokens |
| Semantic analysis & diagnostics | `q.analyze(text)` | Non-throwing `Analysis` with `ok`, `diagnostics`, and `program` |
| Load from string | `q.loads(text)` / `q.loads_circuit(text)` | Returns `Program` or `Circuit`; raises `QasmError` on failure |
| Load from disk | `q.load(path)` / `q.load_circuit(path)` | Reads UTF-8 root file and resolves local `include` paths safely |

## Basic Usage

### 1. Parse, Lower to IR, and Sample

```python
import qasmkit as q

circuit = q.loads_circuit("""
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
""")

counts = circuit.sample(shots=1024, seed=42)
assert sum(counts.values()) == 1024
print(counts)
```

### 2. Analyze with Virtual `include` Files and Inspect Stats

```python
import qasmkit as q

analysis = q.analyze(
    'OPENQASM 2.0;\ninclude "custom.inc";\nqreg q[1];\nflip q[0];\n',
    includes={"custom.inc": "gate flip a { U(pi, 0, pi) a; }\n"},
)
assert analysis.ok
program = analysis.program
assert program is not None

ir = program.to_ir()
print(ir.stats())
```

## Documentation

- [Python Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)
- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [Language Compatibility](https://github.com/jianjian01/QasmKit/blob/main/README.en.md#scope--boundaries)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
