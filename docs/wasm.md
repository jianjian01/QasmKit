# WebAssembly 指南（JS/TS 与 WASI Preview 2）

QasmKit 提供 WebAssembly 绑定（`qasmkit-wasm`），同时面向 **JavaScript / TypeScript**（浏览器、Node.js、Deno、Bun、Edge）和 **WASI Preview 2 Component**（Wasmtime 等组件模型宿主），完整暴露 OpenQASM 2.0 / 3.0 / 3.1 前端分析、方言转换、语言无关 IR、`CircuitBuilder` 以及 SIMD128 加速的 CPU 仿真器（态向量、Pauli 期望值、静态/动态采样与 Clifford 稳定子采样）。

## 安装与初始化

### 从 npm 安装

```sh
npm install qasmkit
```

预发布版本使用：

```sh
npm install qasmkit@next
```

### 初始化运行时与释放句柄

首次调用任何 API 前需执行一次 `await init()`（幂等，可安全重复调用）：

- **浏览器 / Node.js**：直接调用 `await init()`，自动加载包内附带的 `.wasm` 二进制。
- **Cloudflare Workers / Edge**：通过导出的 `qasmkit/wasm` 子路径（`import wasmModule from "qasmkit/wasm"`）或预编译的 `WebAssembly.Module`、`ArrayBuffer`、`Uint8Array` 传入 `await init(wasmModule)`。

所有 Rust 侧句柄（`AnalysisResult`、`Program`、`Circuit`、`CircuitBuilder`、`ExecutionPlan`、`ParameterizedPlan`、`Simulator`、`Statevector`、`Statevector32`）均提供显式 `.free()` 方法，并在原型上注册了 `Symbol.dispose`，可在支持 Explicit Resource Management（ES2023+ / TypeScript 5.2+）的环境中使用 `using` 自动释放线性内存。

## 1. 分析 OpenQASM、虚拟 `include` 与诊断定位

`analyze` 在不抛出异常的情况下返回 `AnalysisResult`，包含结构化诊断（含 UTF-8 字节区间和 LSP 兼容的 UTF-16 行列号）和格式化渲染文本。多文件项目可通过 `includes` 映射表注入虚拟文件，并可用 `sourceId` 指定根文件的规范路径身份。

<!-- verify-wasm-js: analyze-and-diagnostics -->
```js
import assert from "node:assert/strict";
import { init, analyze, detectVersion } from "qasmkit";

await init();

const src = [
  "OPENQASM 2.0;",
  'include "custom.inc";',
  "qreg q[2];",
  "creg c[2];",
  "bell q[0], q[1];",
  "measure q -> c;",
].join("\n");

assert.equal(detectVersion(src), "2.0");

const result = analyze(src, {
  filename: "main.qasm",
  sourceId: "project/main.qasm",
  includes: {
    "custom.inc": 'include "qelib1.inc";\ngate bell a, b { h a; cx a, b; }\n',
  },
});

assert.equal(result.ok, true);
assert.equal(result.version, "2.0");
const program = result.takeProgram();
result.free();
assert.ok(program);
program.free();

// 语法或语义错误不会抛异常，而是返回结构化诊断
const bad = analyze("OPENQASM 3.1; qubit[1] q; badgate q[0];", {
  filename: "broken.qasm",
});
assert.equal(bad.ok, false);
assert.ok(bad.diagnostics.length > 0);
assert.equal(bad.diagnostics[0].labels[0].span.filename, "broken.qasm");
assert.ok(bad.renderDiagnostics(false).includes("broken.qasm"));
bad.free();
```

## 2. 转换到 IR、统计、采样与大比特 Clifford 仿真

`program.toIr()` 生成经校验的 `Circuit`，可用于查询统计信息、执行态向量采样或计算 Pauli 期望值。对于纯 Clifford 电路，将 `algorithm` 设为 `"auto"` 或 `"stabilizer"` 会自动走稳定子后端，在浏览器和 Node.js 中也能在毫秒级完成上百比特的采样。

<!-- verify-wasm-js: bell-and-clifford -->
```js
import assert from "node:assert/strict";
import { init, analyze, Simulator } from "qasmkit";

await init();

const bell = [
  "OPENQASM 2.0;",
  'include "qelib1.inc";',
  "qreg q[2];",
  "creg c[2];",
  "h q[0];",
  "cx q[0], q[1];",
  "measure q -> c;",
].join("\n");

const res = analyze(bell);
const program = res.takeProgram();
res.free();

const circuit = program.toIr();
program.free();

const stats = circuit.stats();
assert.equal(stats.numQubits, 2);
assert.equal(stats.profile, "static");

const sim = new Simulator();

// 编译采样计划、估算资源并固定种子运行
const plan = sim.compile(circuit, "samples");
const est = sim.estimateRunResources(plan, { shots: 500, seed: 42 });
assert.equal(est.withinLimits, true);

const sampled = sim.run(plan, { shots: 500, seed: 42 });
const counts = Object.fromEntries(sampled.counts);
assert.equal((counts["00"] ?? 0) + (counts["11"] ?? 0), 500);
plan.free();

// 计算纯酉 Bell 态的 <Z_0 Z_1> 期望值（态向量编译要求不含测量）
const bellUnitary = [
  "OPENQASM 2.0;",
  'include "qelib1.inc";',
  "qreg q[2];",
  "h q[0];",
  "cx q[0], q[1];",
].join("\n");
const uRes = analyze(bellUnitary);
const uProg = uRes.takeProgram();
uRes.free();
const uCircuit = uProg.toIr();
uProg.free();

const svPlan = sim.compile(uCircuit, "statevector");
const zz = sim.expectation(svPlan, [
  { coeff: 1.0, ops: [{ qubit: 0, op: "Z" }, { qubit: 1, op: "Z" }] },
]);
assert.ok(Math.abs(zz - 1.0) < 1e-12);
svPlan.free();
uCircuit.free();
circuit.free();

// 100 比特 Clifford GHZ 稳定子采样
const lines = ["OPENQASM 2.0;", 'include "qelib1.inc";', "qreg q[100];", "creg c[100];", "h q[0];"];
for (let i = 0; i < 99; i++) {
  lines.push(`cx q[${i}], q[${i + 1}];`);
}
lines.push("measure q -> c;");

const ghzRes = analyze(lines.join("\n"));
const ghzProg = ghzRes.takeProgram();
ghzRes.free();
const ghzCircuit = ghzProg.toIr();
ghzProg.free();

const ghzSample = sim.sample(ghzCircuit, { shots: 64, seed: 7 }, "stabilizer");
assert.equal(ghzSample.metadata.algorithm, "stabilizer");
for (const [bits] of ghzSample.counts) {
  assert.ok(bits === "0".repeat(100) || bits === "1".repeat(100));
}

ghzCircuit.free();
sim.free();
```

## 3. 用 `CircuitBuilder` 构造电路、门内联与方言转换

不需要从 OpenQASM 源码起步时，可以直接使用 `CircuitBuilder` 构造 IR 电路（支持 `inv`、`pow`、`ctrl`、`negCtrl` 门修饰符），随后执行 `inlineGates` 基集分解或导出为 OpenQASM 2.0 / 3.1。顶层便捷函数 `normalize`、`qasm2ToQasm3` 和 `qasm3ToQasm2` 也支持一步完成源码规范化与跨版本转换。

<!-- verify-wasm-js: builder-inline-convert -->
```js
import assert from "node:assert/strict";
import { init, CircuitBuilder, normalize, qasm2ToQasm3, qasm3ToQasm2 } from "qasmkit";

await init();

const builder = new CircuitBuilder();
const q = builder.addQreg("q", 2);
const c = builder.addBitReg("c", 2);
builder.gate("h", [], [builder.qubit(q, 0)]);
builder.gate("x", [], [builder.qubit(q, 1)], [
  { kind: "ctrl", qubits: [builder.qubit(q, 0)] },
]);
builder.measure(builder.qubit(q, 0), c, 0);
builder.measure(builder.qubit(q, 1), c, 1);

const circuit = builder.build();
builder.free();

// 将含修饰符的门分解为通用基集 (U, CX) 后导出为 QASM 2.0
const decomposed = circuit.inlineGates({ basis: "universal_u_cx" });
const qasm2 = decomposed.toQasm2();
const qasm3 = circuit.toQasm3({ version: "3.1", input: "reset_to_zero" });
assert.ok(qasm2.includes("OPENQASM 2.0;"));
assert.ok(qasm3.includes("OPENQASM 3.1;"));

decomposed.free();
circuit.free();

// 跨版本转换与源码规范化
const converted3 = qasm2ToQasm3('OPENQASM 2.0; include "qelib1.inc"; qreg q[1]; h q[0];');
assert.ok(converted3.includes("OPENQASM 3."));
const converted2 = qasm3ToQasm2(converted3);
assert.ok(converted2.includes("OPENQASM 2.0;"));
assert.ok(normalize("OPENQASM 2.0; qreg q[1];").includes("qreg q[1];"));
```

## 4. 参数化电路扫描与交互式态向量

对于 VQE / QAOA 等参数扫描场景，`compileParameterized` 编译一次后可通过 `sweepExpectation` 传入扁平 `Float64Array` 在 WASM 内部批量求值，避免重复编译和 JS/WASM 往返开销。`Statevector`（`f64`）与 `Statevector32`（`f32`）提供逐步施加标准门、测量、重置及复用调用方缓冲的 `writeAmplitudesInto` / `writeProbabilitiesInto` 接口。

<!-- verify-wasm-js: parameterized-and-statevector -->
```js
import assert from "node:assert/strict";
import { init, CircuitBuilder, Simulator, Statevector, Statevector32 } from "qasmkit";

await init();

const builder = new CircuitBuilder();
const q = builder.addQreg("q", 1);
builder.gate("ry", [0.0], [builder.qubit(q, 0)]);
const circuit = builder.build();
builder.free();

const sim = new Simulator();
const pplan = sim.compileParameterized(circuit, "statevector");
assert.equal(pplan.numParameters, 1);

const z0 = [{ coeff: 1.0, ops: [{ qubit: 0, op: "Z" }] }];
const thetas = new Float64Array([0.0, Math.PI / 2, Math.PI]);
const values = sim.sweepExpectation(pplan, thetas, z0);

assert.ok(Math.abs(values[0] - 1.0) < 1e-12);
assert.ok(Math.abs(values[1] - 0.0) < 1e-12);
assert.ok(Math.abs(values[2] - -1.0) < 1e-12);

pplan.free();
circuit.free();
sim.free();

// 交互式态向量与零分配缓冲写入
const sv = Statevector.zero(1);
sv.apply("h", [], [0]);
const probs = new Float64Array(2);
assert.equal(sv.writeProbabilitiesInto(probs), 2);
assert.ok(Math.abs(probs[0] - 0.5) < 1e-12);
assert.ok(Math.abs(probs[1] - 0.5) < 1e-12);
sv.free();

const sv32 = Statevector32.zero(1);
sv32.apply("x", [], [0]);
assert.ok(Math.abs(sv32.probability(1) - 1.0) < 1e-6);
sv32.free();
```

## 5. 在后台 Worker 中运行仿真

浏览器主线程执行大电路仿真时，推荐使用 `QasmKitWorker`（同时兼容浏览器 Web Worker 与 Node.js `worker_threads`）。所有耗时请求均异步执行，大数组结果通过 Transferable 转移；调用 `terminate()` 会立即中止正在进行的计算并销毁 Worker 实例。

<!-- verify-wasm-js: worker-simulation -->
```js
import assert from "node:assert/strict";
import { QasmKitWorker } from "qasmkit";

const worker = await QasmKitWorker.create();
try {
  const src = [
    "OPENQASM 2.0;",
    'include "qelib1.inc";',
    "qreg q[2];",
    "creg c[2];",
    "h q[0];",
    "cx q[0], q[1];",
    "measure q -> c;",
  ].join("\n");

  const sample = await worker.sample(src, { shots: 200, seed: 99 });
  const counts = Object.fromEntries(sample.counts);
  assert.equal((counts["00"] ?? 0) + (counts["11"] ?? 0), 200);

  const unitarySrc = [
    "OPENQASM 2.0;",
    'include "qelib1.inc";',
    "qreg q[2];",
    "h q[0];",
    "cx q[0], q[1];",
  ].join("\n");
  const zz = await worker.expectation(unitarySrc, [
    { coeff: 1.0, ops: [{ qubit: 0, op: "Z" }, { qubit: 1, op: "Z" }] },
  ]);
  assert.ok(Math.abs(zz - 1.0) < 1e-12);
} finally {
  await worker.terminate();
}
```

## WASI Preview 2 组件

每个 GitHub Release 会附带预构建的 WASI Preview 2 组件 `qasmkit-wasm-v<version>-wasip2.wasm`，接口定义见 [qasmkit.wit](../bindings/wasm/wit/qasmkit.wit)（包名 `qasmkit:qasmkit@0.1.0`），与 JS/TS 绑定保持核心分析、IR 与仿真能力对等（JS/TS 绑定额外提供 `Float64Array` 缓冲写入接口与 Web Worker 封装）。

可用 `wasm-tools` 校验组件，并用 `wasmtime` 直接调用导出的函数：

```sh
wasm-tools validate --features all qasmkit-wasm-v0.1.0-alpha.0-wasip2.wasm
wasmtime run --invoke \
  'qasm2-to-qasm3("OPENQASM 2.0; include \"qelib1.inc\"; qreg q[2]; h q[0]; cx q[0], q[1];", none)' \
  qasmkit-wasm-v0.1.0-alpha.0-wasip2.wasm
```

## 资源护栏、位序与数值契约

### 默认预算（WASM32 护栏）

由于 WASM32 线性内存受宿主上限约束，`qasmkit-wasm` 为前端与仿真器设置了保守的默认值（均可通过对应选项显式调整；调高至超过宿主内存上限时可能直接触发 OOM）：

| 类别 | 字段 | 默认值 | 说明 |
| --- | --- | --- | --- |
| 输入限制 | `maxBytes` | `8 MiB` | 单文件源码上限 |
| 输入限制 | `maxTotalIncludeBytes` | `16 MiB` | 所有 `include` 文件总字节上限 |
| 输入限制 | `maxIncludes` | `256` | 最大包含文件数 |
| 输入限制 | `maxDiagnostics` | `1024` | 返回诊断条数上限（超出时 `diagnosticsTruncated = true`） |
| 仿真预算 | `maxBytes` | `256 MiB` | 态向量与工作区总内存预算（在默认 `maxOutputBytes = 64 MiB` 下，直接态向量上限为 `f64` 22 比特、`f32` 23 比特；显式调高 `maxOutputBytes` 后可达 `f64` 23 比特、`f32` 24 比特） |
| 仿真预算 | `maxOutputBytes` | `64 MiB` | 采样结果、态向量输出及 `amplitudes()` / `probabilities()` 导出缓冲上限 |
| 仿真预算 | `maxExecutionWork` | `1 << 30` | 单次仿真或参数扫描（`sweepExpectation`）累计执行工作量上限 |
| 仿真预算 | `maxThreads` | `1` | WASM 单线程模式 |

### 导出缓冲峰值与缓冲复用

`Statevector.amplitudes()` 与 `probabilities()` 会按 `maxOutputBytes` 校验输出大小并在拷贝到 JS TypedArray 时产生额外副本。处理较大比特数时，建议复用调用方预分配的缓冲并调用 `writeAmplitudesInto(dst)` / `writeProbabilitiesInto(dst)`，以避免 Rust 侧额外分配临时 `Vec`（注意 `wasm-bindgen` 边界仍会与线性内存同步写回 `dst`）。

### 大整数参数（`SafeU64`）

JavaScript `number` 仅能精确表示 `<= 2^53 - 1` 的整数。所有 `SafeU64` 输入字段（如 `seed`、`shots`、`maxBytes`、`basisIndex`）接受非负安全整数 `number`、`bigint` 或十进制字符串（例如 `"18446744073709551615"`）；传入负数、`NaN`、非整数或超范围值会返回 `phase: "invalid_input"` 的 `QasmError`。输出端的 `SampleMetadata.seed` 统一以十进制 `string` 返回，保证完整 64 位精度同时兼容 `JSON.stringify` 与 Worker `postMessage`。

### 位序与跨平台浮点一致性

- **位序**：与 Rust 核心和 Python 绑定一致，逻辑量子位 `0` 为最低位；多比特门的首操作数为局部最高位。
- **跨目标数值**：相同 `seed` 下，WASM32 与原生 CPU 的采样计数保持稳定；由于不同平台的 `sin`/`cos` 等超越函数实现可能存在末位舍入差异，振幅与期望值在跨平台比对时请使用容差（如 `1e-12` for `f64`、`1e-5` for `f32`）而非逐位相等。

## 维护者验证

准备 Rust 1.91+（含 `wasm32-unknown-unknown` 和 `wasm32-wasip2` target）、Node.js 22+、`wasm-bindgen-cli 0.2.130`、`wasm-opt`（Binaryen）、`wasm-tools` 与 `wasmtime`。在仓库根目录依次执行：

```sh
# 1. Host 侧核心单测与集成测试
cargo test --locked -p qasmkit-wasm

# 2. 双目标 Clippy 与互斥 feature 校验
cargo clippy --locked --target wasm32-unknown-unknown -p qasmkit-wasm --features js -- -D warnings
cargo clippy --locked --target wasm32-wasip2 -p qasmkit-wasm --features wasi -- -D warnings

# 3. 构建并优化 JS/TS WASM 产物（启用 SIMD128）
RUSTFLAGS="-C target-feature=+simd128" \
  cargo build --locked --target wasm32-unknown-unknown \
  -p qasmkit-wasm --features js --profile release-wasm
wasm-bindgen --target web \
  --out-dir bindings/wasm/js/pkg --out-name qasmkit_wasm \
  target/wasm32-unknown-unknown/release-wasm/qasmkit_wasm.wasm
wasm-opt -O3 --enable-simd --enable-bulk-memory \
  --enable-nontrapping-float-to-int --enable-sign-ext --strip-debug \
  bindings/wasm/js/pkg/qasmkit_wasm_bg.wasm \
  -o bindings/wasm/js/pkg/qasmkit_wasm_bg.wasm

# 4. 运行 Node.js 端到端测试与本文档示例验证
npm --prefix bindings/wasm/js test
node scripts/verify-wasm-doc-examples.mjs

# 5. 构建并校验 WASI Preview 2 组件
cargo build --locked --target wasm32-wasip2 \
  -p qasmkit-wasm --features wasi --profile release-wasm
wasm-tools validate --features all \
  target/wasm32-wasip2/release-wasm/qasmkit_wasm.wasm
```
