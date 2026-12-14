# qasmkit-qasm3

`qasmkit-qasm3` 是独立的 OpenQASM 3.0/3.1 前端，提供无损词法分析、带错误恢复的解析器、`include` 展开、类型与控制流检查、源码生成，以及可执行电路子集与 IR 之间的转换。

分析阶段覆盖子程序、时序、数组和校准边界；转换为 IR 的范围限于可执行电路子集。内置的 `stdgates.inc` 随库提供，自定义 `include` 通过 `IncludeResolver` 注入。

## 安装

```sh
cargo add qasmkit-qasm3
```

## 文档

- [读取与分析 OpenQASM 3](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/analyzing-circuits.md)
- [QASM 3 与 IR 双向转换](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)
- [Rust API 文档](https://docs.rs/qasmkit-qasm3)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-qasm3 (English)

`qasmkit-qasm3` is a standalone OpenQASM 3.0/3.1 frontend providing lossless lexing, an error-recovering parser, `include` expansion, type and control-flow checking, source emission, and IR conversion for the executable circuit subset.

Semantic analysis covers subroutines, timing, arrays, and calibration boundaries, while IR lowering targets the executable circuit subset. `stdgates.inc` is embedded, and custom `include` files are supplied via `IncludeResolver`.

## Installation

```sh
cargo add qasmkit-qasm3
```

## Documentation

- [Analyzing OpenQASM 3 Circuits](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/analyzing-circuits.md)
- [OpenQASM 3 and IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)
- [Rust API Documentation](https://docs.rs/qasmkit-qasm3)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
