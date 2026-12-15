# qasmkit-wasm

`qasmkit-wasm` 是 QasmKit 的 WebAssembly 绑定 crate，通过同一套 `#![forbid(unsafe_code)]` 核心层同时构建两个目标：

- **JS / TS（npm 包 `qasmkit`）**：基于 `wasm32-unknown-unknown` 与 `wasm-bindgen`，面向浏览器、Node.js、Deno、Bun 和 Edge 运行时，附带 TypeScript 类型声明与 Web Worker / Node Worker 客户端。
- **WASI Preview 2 Component**：基于 `wasm32-wasip2` 与 `wit-bindgen`（WIT 接口定义见 [`wit/qasmkit.wit`](./wit/qasmkit.wit)），可被 Wasmtime 等组件模型宿主及多语言绑定调用。

`js` 与 `wasi` 两个 Cargo feature 互斥，不能同时启用。

## 本地构建与测试

### 1. 构建 JS/TS 产物并运行测试

```sh
cargo build --locked --profile release-wasm --target wasm32-unknown-unknown -p qasmkit-wasm --features js
wasm-bindgen target/wasm32-unknown-unknown/release-wasm/qasmkit_wasm.wasm \
  --target web --out-dir bindings/wasm/js/pkg
npm --prefix bindings/wasm/js test
```

### 2. 构建并校验 WASI Preview 2 Component

```sh
cargo build --locked --profile release-wasm --target wasm32-wasip2 -p qasmkit-wasm --features wasi
wasm-tools validate --features all target/wasm32-wasip2/release-wasm/qasmkit_wasm.wasm
```

### 3. 运行 Rust 侧核心测试

```sh
cargo test --locked -p qasmkit-wasm
```

## 目录结构

- `src/core/`：JS 与 WASI 共享的无 `unsafe` 核心封装（前端、IR、仿真器、诊断快照与资源护栏）。
- `src/js/`：`wasm-bindgen` 导出层与边界数值校验。
- `src/wasi/`：`wit-bindgen` Component 导出实现。
- `wit/qasmkit.wit`：WASI Preview 2 WIT 接口定义（`qasmkit:qasmkit@0.1.0`）。
- `js/`：npm 包 `qasmkit` 的 ESM 包装、Worker 客户端、TypeScript 声明与测试，详见 [`js/README.md`](./js/README.md)。

## 文档

- [WebAssembly 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md)
- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-wasm (English)

`qasmkit-wasm` is the WebAssembly binding crate for QasmKit. It shares a `#![forbid(unsafe_code)]` core layer across two compilation targets:

- **JS / TS (npm package `qasmkit`)**: Built for `wasm32-unknown-unknown` with `wasm-bindgen` for browsers, Node.js, Deno, Bun, and Edge runtimes, including TypeScript declarations and a Worker client.
- **WASI Preview 2 Component**: Built for `wasm32-wasip2` with `wit-bindgen` (see [`wit/qasmkit.wit`](./wit/qasmkit.wit)) for Wasmtime and other Component Model hosts.

The `js` and `wasi` Cargo features are mutually exclusive.

## Local Build & Testing

### 1. Build JS/TS Artifacts and Run Tests

```sh
cargo build --locked --profile release-wasm --target wasm32-unknown-unknown -p qasmkit-wasm --features js
wasm-bindgen target/wasm32-unknown-unknown/release-wasm/qasmkit_wasm.wasm \
  --target web --out-dir bindings/wasm/js/pkg
npm --prefix bindings/wasm/js test
```

### 2. Build and Validate the WASI Preview 2 Component

```sh
cargo build --locked --profile release-wasm --target wasm32-wasip2 -p qasmkit-wasm --features wasi
wasm-tools validate --features all target/wasm32-wasip2/release-wasm/qasmkit_wasm.wasm
```

### 3. Run Rust Core Tests

```sh
cargo test --locked -p qasmkit-wasm
```

## Layout

- `src/core/`: Shared `#![forbid(unsafe_code)]` core bindings (frontend, IR, simulator, diagnostic snapshots, and resource guardrails).
- `src/js/`: `wasm-bindgen` glue and JS boundary validation.
- `src/wasi/`: `wit-bindgen` Component Model exports.
- `wit/qasmkit.wit`: WASI Preview 2 WIT interface (`qasmkit:qasmkit@0.1.0`).
- `js/`: The `qasmkit` npm package (ESM wrapper, Worker client, TypeScript definitions, and tests). See [`js/README.md`](./js/README.md).

## Documentation

- [WebAssembly Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md)
- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
