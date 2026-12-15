# qasmkit (WebAssembly / JS & TS)

QasmKit 的 WebAssembly（JS/TS）包，在浏览器、Node.js、Deno、Bun 和 Edge 运行时中提供完整的 OpenQASM 2.0 / 3.0 / 3.1 前端分析、方言转换、语言无关 IR、`CircuitBuilder` 以及 CPU 量子电路仿真器（态向量、Pauli 期望值、静态/动态采样与 Clifford 稳定子采样）。

## 安装

```sh
npm install qasmkit
# 预发布版本
npm install qasmkit@next
```

## 基础用法

### 1. 初始化、分析源码与运行采样

```js
import { init, analyze, Simulator } from "qasmkit";

await init();

const src = `
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
`;

const res = analyze(src, { filename: "bell.qasm" });
if (!res.ok) {
  console.error(res.renderDiagnostics(false));
  res.free();
  throw new Error("analysis failed");
}

const program = res.takeProgram();
res.free();

const circuit = program.toIr();
program.free();

const sim = new Simulator();
const plan = sim.compile(circuit, "samples");
const sampled = sim.run(plan, { shots: 1024, seed: 42 });
console.log(Object.fromEntries(sampled.counts));

plan.free();
sim.free();
circuit.free();
```

> 所有 WASM 句柄均实现了 `.free()` 与 `Symbol.dispose`（在支持 `using` 的环境中可自动释放线性内存）。

### 2. 在 Worker 中后台运行（不阻塞主线程）

```js
import { QasmKitWorker } from "qasmkit";

const worker = await QasmKitWorker.create();
try {
  const result = await worker.sample(
    'OPENQASM 2.0; include "qelib1.inc"; qreg q[2]; creg c[2]; h q[0]; cx q[0], q[1]; measure q -> c;',
    { shots: 1024, seed: 42 },
  );
  console.log(result.counts);
} finally {
  worker.terminate();
}
```

### 3. Edge / Cloudflare Workers 显式初始化

```js
import { init } from "qasmkit";
import wasmModule from "qasmkit/wasm";

await init(wasmModule);
```

## 文档

- [WebAssembly 指南](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md)
- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit (WebAssembly / JS & TS — English)

WebAssembly (JS/TS) bindings for QasmKit. Provides OpenQASM 2.0 / 3.0 / 3.1 frontend analysis, dialect conversion, language-independent IR, `CircuitBuilder`, and a CPU quantum circuit simulator (statevector, Pauli expectation values, static/dynamic sampling, and Clifford stabilizer sampling) across browsers, Node.js, Deno, Bun, and Edge runtimes.

## Installation

```sh
npm install qasmkit
# Pre-release
npm install qasmkit@next
```

## Basic Usage

### 1. Initialize, Analyze, and Sample

```js
import { init, analyze, Simulator } from "qasmkit";

await init();

const src = `
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
`;

const res = analyze(src, { filename: "bell.qasm" });
if (!res.ok) {
  console.error(res.renderDiagnostics(false));
  res.free();
  throw new Error("analysis failed");
}

const program = res.takeProgram();
res.free();

const circuit = program.toIr();
program.free();

const sim = new Simulator();
const plan = sim.compile(circuit, "samples");
const sampled = sim.run(plan, { shots: 1024, seed: 42 });
console.log(Object.fromEntries(sampled.counts));

plan.free();
sim.free();
circuit.free();
```

> All WASM handles expose `.free()` and `Symbol.dispose` for automatic cleanup with `using` in supported runtimes.

### 2. Run Off the Main Thread with `QasmKitWorker`

```js
import { QasmKitWorker } from "qasmkit";

const worker = await QasmKitWorker.create();
try {
  const result = await worker.sample(
    'OPENQASM 2.0; include "qelib1.inc"; qreg q[2]; creg c[2]; h q[0]; cx q[0], q[1]; measure q -> c;',
    { shots: 1024, seed: 42 },
  );
  console.log(result.counts);
} finally {
  worker.terminate();
}
```

### 3. Explicit Initialization for Edge / Cloudflare Workers

```js
import { init } from "qasmkit";
import wasmModule from "qasmkit/wasm";

await init(wasmModule);
```

## Documentation

- [WebAssembly Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md)
- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
