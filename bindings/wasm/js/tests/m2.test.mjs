import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import {
  CircuitBuilder,
  QasmKitWorker,
  Simulator,
  Statevector,
  Statevector32,
  analyze,
  init,
  normalize,
  qasm2ToQasm3,
  qasm3ToQasm2,
} from "../src/index.mjs";

const vectorsUrl = new URL("../../test-vectors/m2.json", import.meta.url);
const vectors = JSON.parse(await readFile(vectorsUrl, "utf8"));

await init();

test("M2 frontend emit, normalize, and cross-dialect conversion", () => {
  const norm = normalize(vectors.normalize_qasm2.input);
  for (const snippet of vectors.normalize_qasm2.mustContain) {
    assert.ok(norm.includes(snippet), `expected normalized output to contain: ${snippet}`);
  }

  const res = analyze(vectors.normalize_qasm2.input);
  try {
    assert.equal(res.ok, true);
    const prog = res.takeProgram();
    try {
      const emitted = prog.emit();
      assert.ok(emitted.startsWith("OPENQASM 2.0;"));
    } finally {
      prog.free();
    }
  } finally {
    res.free();
  }

  const q3 = qasm2ToQasm3(vectors.qasm2_to_qasm3.input);
  for (const snippet of vectors.qasm2_to_qasm3.mustContain) {
    assert.ok(q3.includes(snippet), `expected QASM3 output to contain: ${snippet}`);
  }

  const q2 = qasm3ToQasm2(vectors.qasm3_to_qasm2.input);
  for (const snippet of vectors.qasm3_to_qasm2.mustContain) {
    assert.ok(q2.includes(snippet), `expected QASM2 output to contain: ${snippet}`);
  }
});

test("M2 IR inlineGates, lifting, and CircuitBuilder with modifiers", () => {
  const res = analyze(vectors.inline_user_gate.input);
  const prog = res.takeProgram();
  const circuit = prog.toIr();
  try {
    assert.equal(
      circuit.stats().numGateDefs,
      vectors.inline_user_gate.expectBeforeUserGateDefs,
    );
    const inlined = circuit.inlineGates({ basis: "universal_u_cx" });
    try {
      assert.equal(
        inlined.stats().numGateDefs,
        vectors.inline_user_gate.expectAfterUserGateDefs,
      );
      assert.ok(inlined.toQasm2().startsWith("OPENQASM 2.0;"));
      assert.ok(
        inlined.toQasm3({ version: "3.1", input: "reset_to_zero" }).startsWith("OPENQASM 3.1;"),
      );
    } finally {
      inlined.free();
    }
  } finally {
    circuit.free();
    prog.free();
    res.free();
  }

  const builder = new CircuitBuilder();
  const qreg = builder.addQreg("q", 2);
  const q0 = builder.qubit(qreg, 0);
  const q1 = builder.qubit(qreg, 1);
  const c = builder.addBitReg("c", 2);
  builder.gate("h", [], [q0]);
  builder.gate("x", [], [q1], [{ kind: "ctrl", qubits: [q0] }]);
  builder.barrier([q0, q1]);
  builder.measure(q0, c, 0);
  builder.measure(q1, c, 1);
  const built = builder.build();
  try {
    assert.equal(built.numQubits, 2);
    assert.equal(built.numClbits, 2n);
    const sim = new Simulator();
    try {
      const sample = sim.sample(built, { shots: 128, seed: 9 }, "auto");
      for (const [bits] of sample.counts) {
        assert.ok(bits === "00" || bits === "11", `unexpected Bell bitstring: ${bits}`);
      }
    } finally {
      sim.free();
    }
  } finally {
    built.free();
    builder.free();
  }
});

test("M2 Simulator estimates, expectationBatch, and ParameterizedPlan sweep", () => {
  const res = analyze(vectors.parameterized_sweep.input);
  const prog = res.takeProgram();
  const circuit = prog.toIr({ allowUninitialized: true });
  const sim = new Simulator();

  const b1 = new CircuitBuilder();
  const r1 = b1.addQreg("q", 1);
  b1.gate("x", [], [b1.qubit(r1, 0)]);
  const oneCircuit = b1.build();
  b1.free();

  const plan0 = sim.compile(circuit, "statevector");
  const plan1 = sim.compile(oneCircuit, "statevector");
  const pplan = sim.compileParameterized(circuit, "statevector");

  try {
    const est = sim.estimateResources(plan0);
    assert.equal(est.withinLimits, true);
    assert.equal(est.stateBytes, 32);

    const z0 = [{ coeff: 1.0, ops: [{ qubit: 0, op: "Z" }] }];
    const batch = sim.expectationBatch([plan0, plan1], z0);
    assert.ok(batch instanceof Float64Array);
    assert.equal(batch.length, 2);
    assert.ok(Math.abs(batch[0] - 1.0) < 1e-12);
    assert.ok(Math.abs(batch[1] + 1.0) < 1e-12);

    // Ensure original ExecutionPlan handles remain live after expectationBatch!
    assert.ok(Math.abs(sim.expectation(plan0, z0) - 1.0) < 1e-12);
    assert.ok(Math.abs(sim.expectation(plan1, z0) + 1.0) < 1e-12);

    // Parameterized sweep
    assert.equal(pplan.numParameters, 1);
    const angles = Float64Array.from(vectors.parameterized_sweep.angles);
    const swept = sim.sweepExpectation(pplan, angles, z0);
    assert.ok(swept instanceof Float64Array);
    assert.equal(swept.length, vectors.parameterized_sweep.expectedZ.length);
    for (let i = 0; i < swept.length; i++) {
      assert.ok(
        Math.abs(swept[i] - vectors.parameterized_sweep.expectedZ[i]) <
          vectors.parameterized_sweep.tolerance,
      );
    }
  } finally {
    pplan.free();
    plan1.free();
    plan0.free();
    oneCircuit.free();
    sim.free();
    circuit.free();
    prog.free();
    res.free();
  }
});

test("M2 Statevector and Statevector32 TypedArray & zero-alloc buffer writes", () => {
  const sv = Statevector.zero(2);
  try {
    sv.apply("h", [], [0]);
    sv.apply("cx", [], [0, 1]);
    const zz = [
      {
        coeff: 1.0,
        ops: [
          { qubit: 0, op: "Z" },
          { qubit: 1, op: "Z" },
        ],
      },
    ];
    assert.ok(Math.abs(sv.expectation(zz) - 1.0) < 1e-12);

    const amps = sv.amplitudes();
    assert.ok(amps instanceof Float64Array);
    assert.equal(amps.length, 8);

    const dstAmps = new Float64Array(8);
    assert.equal(sv.writeAmplitudesInto(dstAmps), 8);
    assert.deepEqual(Array.from(dstAmps), Array.from(amps));

    const dstProbs = new Float64Array(4);
    assert.equal(sv.writeProbabilitiesInto(dstProbs), 4);
    assert.ok(Math.abs(dstProbs[0] - 0.5) < 1e-12);
    assert.ok(Math.abs(dstProbs[3] - 0.5) < 1e-12);

    const samples = sv.sample([0, 1], { shots: 64, seed: 42, memory: true });
    assert.equal(samples.memory.length, 64);

    assert.throws(
      () => sv.measure(0, 1.0),
      (err) => err && err.phase === "invalid_input",
    );

    const outcome = sv.measure(0, 0.0);
    assert.equal(outcome, false);
    assert.ok(Math.abs(sv.probability(0) - 1.0) < 1e-12);
  } finally {
    sv.free();
  }

  const sv32 = Statevector32.zero(2);
  try {
    sv32.apply("h", [], [0]);
    sv32.apply("cx", [], [0, 1]);
    const amps32 = sv32.amplitudes();
    assert.ok(amps32 instanceof Float32Array);
    assert.equal(amps32.length, 8);
    const dst32 = new Float32Array(8);
    assert.equal(sv32.writeAmplitudesInto(dst32), 8);
    assert.deepEqual(Array.from(dst32), Array.from(amps32));
  } finally {
    sv32.free();
  }
});

test("M2 100-qubit Clifford GHZ stabilizer sampling in WASM", () => {
  const n = 100;
  const builder = new CircuitBuilder();
  const qreg = builder.addQreg("q", n);
  const c = builder.addBitReg("c", n);
  builder.gate("h", [], [builder.qubit(qreg, 0)]);
  for (let i = 0; i < n - 1; i++) {
    builder.gate("cx", [], [builder.qubit(qreg, i), builder.qubit(qreg, i + 1)]);
  }
  for (let i = 0; i < n; i++) {
    builder.measure(builder.qubit(qreg, i), c, i);
  }
  const circuit = builder.build();
  builder.free();

  const sim = new Simulator();
  try {
    const res = sim.sample(circuit, { shots: 64, seed: 2026 }, "stabilizer");
    assert.equal(res.metadata.algorithm, "stabilizer");
    const allZero = "0".repeat(n);
    const allOne = "1".repeat(n);
    for (const [bits] of res.counts) {
      assert.ok(bits === allZero || bits === allOne, `unexpected GHZ outcome: ${bits}`);
    }
  } finally {
    sim.free();
    circuit.free();
  }
});

test("M2 QasmKitWorker RPC and terminate semantics", async () => {
  const worker = await QasmKitWorker.create();
  try {
    assert.equal(await worker.detectVersion("OPENQASM 3.1;\nqubit q;"), "3.1");
    const q3 = await worker.qasm2ToQasm3(vectors.qasm2_to_qasm3.input);
    assert.ok(q3.startsWith("OPENQASM 3.0;"));

    const swept = await worker.sweepExpectation(
      vectors.parameterized_sweep.input,
      vectors.parameterized_sweep.angles,
      [{ coeff: 1.0, ops: [{ qubit: 0, op: "Z" }] }],
      { lowerOptions: { allowUninitialized: true } },
    );
    assert.ok(swept instanceof Float64Array);
    assert.equal(swept.length, 3);
    assert.ok(Math.abs(swept[0] - 1.0) < 1e-12);
    assert.ok(Math.abs(swept[2] + 1.0) < 1e-12);
  } finally {
    await worker.terminate();
  }

  await assert.rejects(
    () => worker.detectVersion("OPENQASM 2.0;"),
    (err) => err && err.phase === "invalid_input",
  );
});

test("Review regressions: u32 wrap rejection, SafeU64 BigInt/string seed, version conflict, diag cap, budgets", () => {
  // P0-1: Direct u32 scalar & array arguments must reject out-of-range / negative / float values
  assert.throws(
    () => Statevector.zero(4294967296),
    (err) => err && err.phase === "invalid_input",
  );
  assert.throws(
    () => Statevector.zero(-1),
    (err) => err && err.phase === "invalid_input",
  );
  assert.throws(
    () => Statevector.zero(1.5),
    (err) => err && err.phase === "invalid_input",
  );

  const sv = Statevector.zero(2);
  try {
    assert.throws(
      () => sv.apply("x", [], [4294967296]),
      (err) => err && err.phase === "invalid_input",
    );
    assert.throws(
      () => sv.apply("x", [], [-1]),
      (err) => err && err.phase === "invalid_input",
    );
    assert.throws(
      () => sv.measure(4294967296, 0.0),
      (err) => err && err.phase === "invalid_input",
    );
    assert.throws(
      () => sv.reset(4294967296, 0.0),
      (err) => err && err.phase === "invalid_input",
    );
    // Uint32Array fast path still works
    sv.apply("x", [], new Uint32Array([0]));
    assert.equal(sv.measure(0, 0.0), true);
  } finally {
    sv.free();
  }

  const builder = new CircuitBuilder();
  try {
    assert.throws(
      () => builder.addQreg("q", 4294967296),
      (err) => err && err.phase === "invalid_input",
    );
    const q = builder.addQreg("q", 1);
    assert.throws(
      () => builder.gate("h", [], [4294967296]),
      (err) => err && err.phase === "invalid_input",
    );
    assert.throws(
      () => builder.reset(4294967296),
      (err) => err && err.phase === "invalid_input",
    );
    assert.equal(builder.qubit(q, 0), 0);
  } finally {
    builder.free();
  }

  // P0-2: SafeU64 full u64 range via string & BigInt, with decimal string seed output
  const res = analyze('OPENQASM 2.0;\ninclude "qelib1.inc";\nqreg q[1];\ncreg c[1];\nh q[0];\nmeasure q[0] -> c[0];\n');
  const prog = res.takeProgram();
  const circuit = prog.toIr();
  const sim = new Simulator();
  try {
    for (const [seedIn, seedOut] of [
      [9007199254740991, "9007199254740991"],
      ["9007199254740992", "9007199254740992"],
      ["18446744073709551615", "18446744073709551615"],
      [18446744073709551615n, "18446744073709551615"],
    ]) {
      const out = sim.sample(circuit, { shots: 2, seed: seedIn });
      assert.equal(out.metadata.seed, seedOut);
      // Must be JSON-serializable without BigInt TypeError
      assert.equal(JSON.parse(JSON.stringify(out)).metadata.seed, seedOut);
    }
    assert.throws(
      () => sim.sample(circuit, { shots: 2, seed: 9007199254740992 }),
      (err) => err && err.phase === "invalid_input",
    );
    assert.throws(
      () => sim.sample(circuit, { shots: 2, seed: -1n }),
      (err) => err && err.phase === "invalid_input",
    );
  } finally {
    sim.free();
    circuit.free();
    prog.free();
    res.free();
  }

  // P0-3 & P0-4 & P1-10: version conflict, QASM3 diag cap > 100, and JS precheck budget error
  assert.throws(
    () => analyze("OPENQASM 3.1;\nqubit[1] q;\n", { version: "3.0" }),
    (err) => err && err.phase === "invalid_input",
  );
  const bogus = "OPENQASM 3.1;\nqubit[1] q;\n" + "bogus_gate q[0];\n".repeat(150);
  const capRes = analyze(bogus, { limits: { maxDiagnostics: 200 } });
  try {
    assert.equal(capRes.diagnostics.length, 150);
    assert.equal(capRes.diagnosticsTruncated, false);
  } finally {
    capRes.free();
  }

  assert.throws(
    () => analyze("x".repeat(64), { limits: { maxBytes: 16 } }),
    (err) => err && err.phase === "budget" && typeof err.rendered === "string",
  );

  // UTF-8 byte-length precheck: 10 Chinese chars = 10 UTF-16 units but 30 UTF-8 bytes
  assert.throws(
    () => analyze("// " + "量".repeat(10), { limits: { maxBytes: 20 } }),
    (err) => err && err.phase === "budget",
  );

  // JS include precheck parity with Rust/WASI: single include may exceed maxBytes if within maxTotalIncludeBytes
  const bigInc = "// " + "a".repeat(80) + "\ngate myg q { U(0, 0, 0) q; }\n";
  const incRes = analyze('OPENQASM 2.0;\ninclude "big.inc";\nqreg q[1];\nmyg q[0];\n', {
    includes: { "big.inc": bigInc },
    limits: { maxBytes: 70, maxTotalIncludeBytes: 512 },
  });
  try {
    assert.equal(incRes.ok, true);
  } finally {
    incRes.free();
  }

  // normalize() is syntax-only and does not inspect includes
  const normWithIgnoredInc = normalize(
    "OPENQASM 3.0;\nqubit[1] q;\nh q[0];\n",
    {
      includes: { "unused.inc": "x".repeat(512) },
      limits: { maxBytes: 128, maxTotalIncludeBytes: 16 },
    },
  );
  assert.ok(normWithIgnoredInc.includes("OPENQASM 3.0;"));
});

test("QasmKitWorker failure state rejects subsequent calls and handles postMessage throw", async () => {
  // Missing worker script: first call rejects, and subsequent calls after exit reject immediately
  const broken = await QasmKitWorker.create({
    workerUrl: new URL("./nonexistent-worker-script.mjs", import.meta.url),
  });
  await assert.rejects(() => broken.detectVersion("OPENQASM 2.0;"));

  // Wait briefly so the Node worker has definitely exited, then verify subsequent call does not hang
  await new Promise((resolve) => setTimeout(resolve, 50));
  const secondResult = await Promise.race([
    broken.detectVersion("OPENQASM 2.0;").then(
      () => "unexpected_resolve",
      () => "rejected",
    ),
    new Promise((resolve) => setTimeout(() => resolve("timeout"), 500)),
  ]);
  assert.equal(secondResult, "rejected");

  // Synchronous postMessage throw (uncloneable payload) cleans up pending map without breaking worker
  const worker = await QasmKitWorker.create();
  try {
    await assert.rejects(() => worker.detectVersion(() => {}));
    assert.equal(await worker.detectVersion("OPENQASM 3.1;\nqubit q;"), "3.1");
  } finally {
    await worker.terminate();
  }
});
