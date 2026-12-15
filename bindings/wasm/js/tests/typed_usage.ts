import {
  init,
  detectVersion,
  analyze,
  normalize,
  qasm2ToQasm3,
  qasm3ToQasm2,
  CircuitBuilder,
  Simulator,
  Statevector,
  Statevector32,
  QasmKitWorker,
  type AnalyzeOptions,
  type CircuitStats,
  type PauliTerm,
  type QasmError,
  type ResourceEstimate,
  type SampleResult,
  type Version,
} from "../src/index.mjs";

async function checkTypes(): Promise<void> {
  await init();

  const ver: Version | undefined = detectVersion("OPENQASM 2.0; qreg q[1];");
  const opts: AnalyzeOptions = {
    version: "auto",
    filename: "bell.qasm",
    sourceId: "project/bell.qasm",
    mode: "strict",
    includes: { "helper.inc": "gate myh a { h a; }" },
    limits: { maxBytes: 1024 * 1024, maxIncludes: 16, maxDiagnostics: 64 },
  };

  const analysis = analyze('OPENQASM 2.0; include "qelib1.inc"; qreg q[2]; creg c[2]; h q[0]; cx q[0], q[1]; measure q -> c;', opts);
  const _ok: boolean = analysis.ok;
  const _rendered: string = analysis.renderDiagnostics(true);
  const program = analysis.takeProgram();
  analysis.free();
  if (!program) {
    return;
  }

  const circuit = program.toIr({ allowUninitialized: false });
  const _emitted: string = program.emit({ preserveStdlibInclude: true });
  program.free();

  const stats: CircuitStats = circuit.stats();
  const _q2: string = circuit.toQasm2({ uConvention: "qiskit" });
  const _q3: string = circuit.toQasm3({ version: "3.1", input: "reset_to_zero" });
  const inlined = circuit.inlineGates({ basis: "universal_u_cx" });

  const sim = new Simulator({ precision: "double", fusion: true }, { maxBytes: 64 * 1024 * 1024 });
  const plan = sim.compile(inlined, "samples");
  const est: ResourceEstimate = sim.estimateRunResources(plan, { shots: 100, seed: 42 });
  const sample: SampleResult = sim.run(plan, { shots: 100, seed: 18446744073709551615n, memory: true });
  const _seedStr: string = sample.metadata.seed;
  const autoSample: SampleResult = sim.sample(circuit, { shots: 64, seed: "1" }, "auto");

  const terms: PauliTerm[] = [{ coeff: 1.0, ops: [{ qubit: 0, op: "Z" }, { qubit: 1, op: "Z" }] }];
  const svPlan = sim.compile(circuit, "statevector");
  const _exp: number = sim.expectation(svPlan, terms);
  const _batch: Float64Array = sim.expectationBatch([svPlan], terms);

  const builder = new CircuitBuilder();
  const q = builder.addQreg("q", 2);
  const c = builder.addBitReg("c", 2);
  builder.gate("ry", [Math.PI / 2], [builder.qubit(q, 0)]);
  builder.gate("x", [], [builder.qubit(q, 1)], [{ kind: "ctrl", qubits: [builder.qubit(q, 0)] }]);
  builder.measure(builder.qubit(q, 0), c, 0);
  builder.barrier([builder.qubit(q, 0), builder.qubit(q, 1)]);
  const built = builder.build();
  const pplan = sim.compileParameterized(built, "statevector");
  pplan.bind([0.5]);
  const _sweep: Float64Array = sim.sweepExpectation(pplan, new Float64Array([0.0, Math.PI]), terms);

  const sv = Statevector.zero(2);
  sv.apply("h", [], [0]);
  sv.apply("cx", [], [0, 1]);
  const _amps: Float64Array = sv.amplitudes();
  const _probs: Float64Array = sv.probabilities();
  const _svExp: number = sv.expectation(terms);
  sv.free();

  const sv32 = Statevector32.zero(1);
  sv32.apply("x", [], [0]);
  const _amps32: Float32Array = sv32.amplitudes();
  sv32.free();

  const _norm: string = normalize("OPENQASM 2.0; qreg q[1];");
  const _to3: string = qasm2ToQasm3("OPENQASM 2.0; qreg q[1];");
  const _to2: string = qasm3ToQasm2("OPENQASM 3.1; qubit[1] q; reset q;");

  const worker = await QasmKitWorker.create();
  const _wRes = await worker.sample("OPENQASM 2.0; include \"qelib1.inc\"; qreg q[1]; creg c[1]; h q[0]; measure q[0] -> c[0];", { shots: 10, seed: 1 });
  await worker.terminate();

  const _errShape: QasmError | undefined = undefined;
  void [ver, _ok, _rendered, stats, _q2, _q3, est, sample, _seedStr, autoSample, _exp, _batch, _sweep, _amps, _probs, _svExp, _amps32, _norm, _to3, _to2, _wRes, _errShape];

  pplan.free();
  built.free();
  svPlan.free();
  plan.free();
  sim.free();
  inlined.free();
  circuit.free();
}

void checkTypes;
