# qasmkit-ir

`qasmkit-ir` 是 QasmKit 的语言无关电路 IR，提供 `IrBuilder`、`VerifiedIr`、完整校验、门内联、基集分解、执行能力查询和电路统计。

该 crate 不依赖具体语言前端，可以被 SDK、编译器或其他工具直接使用。

## 安装

```sh
cargo add qasmkit-ir
```

## 文档

- [IR 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md)
- [Rust API 文档](https://docs.rs/qasmkit-ir)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-ir (English)

`qasmkit-ir` is QasmKit's language-independent circuit IR, providing `IrBuilder`, `VerifiedIr`, full structural and semantic verification, gate inlining, basis decomposition, capability queries, and circuit statistics.

This crate has no dependency on specific language frontends and can be embedded directly into SDKs, compilers, or tooling.

## Installation

```sh
cargo add qasmkit-ir
```

## Documentation

- [IR Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md)
- [Rust API Documentation](https://docs.rs/qasmkit-ir)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
