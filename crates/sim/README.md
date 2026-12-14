# qasmkit-sim

`qasmkit-sim` 是独立的 CPU 量子电路仿真库，提供态向量演化、Pauli 期望值、静态与动态采样、Clifford 稳定子采样，以及带资源预算的参数扫描。

仿真器只依赖 `qasmkit-common` 和 `qasmkit-ir`，不依赖具体语言前端，也不通过 `qasmkit` 根库重导出。

## 安装

```sh
cargo add qasmkit-sim
```

## 文档

- [CPU 仿真指南](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md)
- [Rust API 文档](https://docs.rs/qasmkit-sim)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-sim (English)

`qasmkit-sim` is a standalone CPU quantum circuit simulation library providing statevector evolution, Pauli expectation values, static and dynamic sampling, Clifford stabilizer sampling, and budgeted parameter sweeps.

It depends only on `qasmkit-common` and `qasmkit-ir`, has no dependency on specific language frontends, and is not re-exported by the root `qasmkit` crate.

## Installation

```sh
cargo add qasmkit-sim
```

## Documentation

- [CPU Simulation Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md)
- [Rust API Documentation](https://docs.rs/qasmkit-sim)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
