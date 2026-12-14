# qasmkit-qasm2

`qasmkit-qasm2` 是独立的 OpenQASM 2.0 前端，提供词法与语法分析、`include` 展开、语义检查、源码生成，以及与 QasmKit 电路 IR 的双向转换。

前端内置 `qelib1.inc`，并支持由宿主注入的 `IncludeResolver`。常见 QASM 2 扩展可以通过分析选项启用，也可以切换到严格预设。

## 安装

```sh
cargo add qasmkit-qasm2
```

## 文档

- [读取与分析 OpenQASM 2](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/analyzing-circuits.md)
- [QASM 2 与 IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- [Rust API 文档](https://docs.rs/qasmkit-qasm2)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-qasm2 (English)

`qasmkit-qasm2` is a standalone OpenQASM 2.0 frontend providing lexing, parsing, `include` expansion, semantic analysis, canonical source emission, and bidirectional conversion with QasmKit's circuit IR.

It embeds `qelib1.inc` and accepts a host-injected `IncludeResolver`. Common OpenQASM 2 extensions can be enabled via analysis options or disabled with the strict preset.

## Installation

```sh
cargo add qasmkit-qasm2
```

## Documentation

- [Analyzing OpenQASM 2 Circuits](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/analyzing-circuits.md)
- [OpenQASM 2 and IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- [Rust API Documentation](https://docs.rs/qasmkit-qasm2)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
