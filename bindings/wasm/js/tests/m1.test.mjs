import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

import { Simulator, analyze, detectVersion, init } from "../src/index.mjs";

const vectorsUrl = new URL("../../test-vectors/m1.json", import.meta.url);

test("M1 shared test vectors over JS/WASM", async () => {
  await init();
  const vectors = JSON.parse(await readFile(vectorsUrl, "utf8"));
  const sim = new Simulator();

  try {
    for (const tc of vectors.cases) {
      assert.equal(detectVersion(tc.source), tc.expectedVersion, tc.name);

      const opts = tc.includes ? { includes: tc.includes } : undefined;
      const analysis = analyze(tc.source, opts);
      try {
        assert.equal(analysis.ok, tc.expectedOk, tc.name);
        assert.equal(analysis.version, tc.expectedVersion, tc.name);

        if (!tc.expectedOk) {
          assert.ok(analysis.diagnostics.length > 0, tc.name);
          assert.equal(analysis.diagnostics[0].code, tc.expectedDiagCode, tc.name);
          assert.equal(
            analysis.diagnostics[0].labels[0].span.startUtf16.line,
            tc.expectedLineUtf16,
            tc.name
          );
          assert.ok(analysis.renderDiagnostics(true).includes(tc.expectedDiagCode), tc.name);
          continue;
        }

        const program = analysis.takeProgram();
        assert.ok(program, tc.name);
        try {
          const circuit = program.toIr();
          try {
            assert.equal(circuit.numQubits, tc.expectedNumQubits, tc.name);
            assert.equal(Number(circuit.numClbits), tc.expectedNumClbits, tc.name);
            assert.equal(circuit.profile, tc.expectedProfile, tc.name);

            const stats = circuit.stats();
            assert.equal(stats.numQubits, tc.expectedNumQubits, tc.name);
            if (tc.expectedDepthExact === null) {
              assert.equal(stats.depth.kind, "dynamic", tc.name);
            } else if (tc.expectedDepthExact !== undefined) {
              assert.deepEqual(stats.depth, { kind: "exact", value: tc.expectedDepthExact }, tc.name);
            }
            if (tc.expectedRequirements) {
              assert.deepEqual(circuit.requirements, tc.expectedRequirements, tc.name);
            }

            if (tc.sample) {
              const res = sim.sample(
                circuit,
                { shots: tc.sample.shots, seed: tc.sample.seed, memory: true },
                tc.sample.algorithm
              );
              assert.equal(res.metadata.shots, tc.sample.shots, tc.name);
              assert.equal(res.metadata.seed, String(tc.sample.seed), tc.name);
              assert.equal(res.memory.length, tc.sample.shots, tc.name);
              const total = res.counts.reduce((acc, [, n]) => acc + n, 0);
              assert.equal(total, tc.sample.shots, tc.name);
              for (const [bits] of res.counts) {
                assert.ok(
                  tc.sample.allowedBitstrings.includes(bits),
                  `${tc.name}: unexpected outcome ${bits}`
                );
              }
            }

            if (tc.expectation && tc.expectedProfile === "pure_unitary") {
              const plan = sim.compile(circuit, "statevector");
              try {
                const value = sim.expectation(plan, tc.expectation.terms);
                assert.ok(
                  Math.abs(value - tc.expectation.expected) <= tc.expectation.tolerance,
                  `${tc.name}: expected ${tc.expectation.expected}, got ${value}`
                );
              } finally {
                plan.free();
              }
            }
          } finally {
            circuit.free();
          }
        } finally {
          program.free();
        }
      } finally {
        analysis.free();
      }
    }
  } finally {
    sim.free();
  }
});

test("M1 JS structured QasmError, Symbol.dispose, and budget guardrails", async () => {
  await init();

  // Budget error on oversized source
  assert.throws(
    () => analyze("OPENQASM 2.0;\nqreg q[1];\n", { limits: { maxBytes: 8 } }),
    (err) => err && err.phase === "budget" && typeof err.rendered === "string"
  );

  // QASM 3 uninitialized qubit lowering error with structured diagnostics
  const analysis = analyze("OPENQASM 3.1;\ninclude \"stdgates.inc\";\nqubit[2] q;\nh q[0];\ncx q[0], q[1];\n");
  const program = analysis.takeProgram();
  assert.throws(
    () => program.toIr(),
    (err) =>
      err &&
      err.phase === "lower" &&
      err.diagnostics.length > 0 &&
      err.diagnostics[0].code === "Q3C002"
  );

  // allowUninitialized + statevector expectation <XX> = 1.0
  const circuit = program.toIr({ allowUninitialized: true });
  const sim = new Simulator();
  const plan = sim.compile(circuit, "statevector");
  const xx = sim.expectation(plan, [
    {
      coeff: 1.0,
      ops: [
        { qubit: 0, op: "X" },
        { qubit: 1, op: "X" },
      ],
    },
  ]);
  assert.ok(Math.abs(xx - 1.0) < 1e-12, `expected 1.0, got ${xx}`);

  // Symbol.dispose check
  if (typeof Symbol.dispose === "symbol") {
    assert.equal(typeof plan[Symbol.dispose], "function");
    plan[Symbol.dispose]();
  } else {
    plan.free();
  }
  sim.free();
  circuit.free();
  program.free();
  analysis.free();
});
