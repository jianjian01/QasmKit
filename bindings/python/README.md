# QasmKit for Python

QasmKit 为 OpenQASM 2.0、3.0 和 3.1 提供 Python 绑定，可以完成词法与语法分析、语义检查、源码编辑、转换到 IR，以及采样、态向量和期望值计算。包内包含类型标注和编辑器指南。

## 安装

需要启用 GIL 的 CPython 3.11 或更新版本：

```sh
python -m pip install qasmkit
```

预发布版本可以使用：

```sh
python -m pip install --pre qasmkit
```

## 快速示例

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

## 文档

- [Python 教程](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)
- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [语言规范兼容性](https://github.com/jianjian01/QasmKit#支持范围与边界)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# QasmKit for Python (English)

QasmKit provides Python bindings for OpenQASM 2.0, 3.0, and 3.1, supporting lexing, parsing, semantic checking, source editing, IR lowering, and simulation (sampling, statevector, and Pauli expectation values). The package includes type annotations and offline editor guides.

## Installation

Requires GIL-enabled CPython 3.11 or newer:

```sh
python -m pip install qasmkit
```

To install a pre-release version:

```sh
python -m pip install --pre qasmkit
```

## Quick Example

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

## Documentation

- [Python Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md)
- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)
- [Language Compatibility](https://github.com/jianjian01/QasmKit/blob/main/README.en.md#scope--boundaries)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
