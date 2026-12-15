import {
  Simulator,
  analyze,
  detectVersion,
  init,
  normalize,
  qasm2ToQasm3,
  qasm3ToQasm2,
} from "./index.mjs";

async function handleRequest(msg) {
  await init();
  const { op, payload } = msg;
  switch (op) {
    case "detectVersion":
      return { value: detectVersion(payload.source) };
    case "normalize":
      return {
        value: normalize(payload.source, payload.analyzeOptions, payload.emitOptions),
      };
    case "qasm2ToQasm3":
      return { value: qasm2ToQasm3(payload.source, payload.options) };
    case "qasm3ToQasm2":
      return { value: qasm3ToQasm2(payload.source, payload.options) };
    case "analyze": {
      const res = analyze(payload.source, payload.options);
      try {
        return {
          value: {
            ok: res.ok,
            version: res.version,
            diagnostics: res.diagnostics,
            diagnosticsTruncated: res.diagnosticsTruncated,
            rendered: res.renderDiagnostics(Boolean(payload.rich)),
          },
        };
      } finally {
        res.free();
      }
    }
    case "sample": {
      const res = analyze(payload.source, payload.analyzeOptions);
      let prog = null;
      let circuit = null;
      let sim = null;
      try {
        if (!res.ok) {
          throw {
            phase: "semantic",
            message: "analysis failed",
            diagnostics: res.diagnostics,
            diagnosticsTruncated: res.diagnosticsTruncated,
            rendered: res.renderDiagnostics(false),
          };
        }
        prog = res.takeProgram();
        circuit = prog.toIr(payload.lowerOptions);
        sim = new Simulator(payload.compileOptions, payload.limits);
        return {
          value: sim.sample(circuit, payload.runOptions, payload.algorithm),
        };
      } finally {
        if (sim) sim.free();
        if (circuit) circuit.free();
        if (prog) prog.free();
        res.free();
      }
    }
    case "expectation": {
      const res = analyze(payload.source, payload.analyzeOptions);
      let prog = null;
      let circuit = null;
      let sim = null;
      let plan = null;
      try {
        if (!res.ok) {
          throw {
            phase: "semantic",
            message: "analysis failed",
            diagnostics: res.diagnostics,
            diagnosticsTruncated: res.diagnosticsTruncated,
            rendered: res.renderDiagnostics(false),
          };
        }
        prog = res.takeProgram();
        circuit = prog.toIr(payload.lowerOptions);
        sim = new Simulator(payload.compileOptions, payload.limits);
        plan = sim.compile(circuit, "statevector");
        return { value: sim.expectation(plan, payload.terms) };
      } finally {
        if (plan) plan.free();
        if (sim) sim.free();
        if (circuit) circuit.free();
        if (prog) prog.free();
        res.free();
      }
    }
    case "sweepExpectation": {
      const res = analyze(payload.source, payload.analyzeOptions);
      let prog = null;
      let circuit = null;
      let sim = null;
      let plan = null;
      try {
        if (!res.ok) {
          throw {
            phase: "semantic",
            message: "analysis failed",
            diagnostics: res.diagnostics,
            diagnosticsTruncated: res.diagnosticsTruncated,
            rendered: res.renderDiagnostics(false),
          };
        }
        prog = res.takeProgram();
        circuit = prog.toIr(payload.lowerOptions);
        sim = new Simulator(payload.compileOptions, payload.limits);
        plan = sim.compileParameterized(circuit, "statevector");
        const values = sim.sweepExpectation(plan, payload.flatParams, payload.terms);
        return { value: values, transfer: [values.buffer] };
      } finally {
        if (plan) plan.free();
        if (sim) sim.free();
        if (circuit) circuit.free();
        if (prog) prog.free();
        res.free();
      }
    }
    default:
      throw {
        phase: "invalid_input",
        message: `unknown worker op: ${String(op)}`,
        diagnostics: [],
        diagnosticsTruncated: false,
        rendered: "",
      };
  }
}

async function attachMessageLoop() {
  if (typeof self !== "undefined" && typeof self.postMessage === "function") {
    self.onmessage = async (event) => {
      const msg = event.data;
      try {
        const { value, transfer } = await handleRequest(msg);
        self.postMessage({ id: msg.id, ok: true, value }, transfer ?? []);
      } catch (error) {
        self.postMessage({ id: msg.id, ok: false, error });
      }
    };
    return;
  }

  const { parentPort } = await import("node:worker_threads");
  if (parentPort) {
    parentPort.on("message", async (msg) => {
      try {
        const { value, transfer } = await handleRequest(msg);
        parentPort.postMessage({ id: msg.id, ok: true, value }, transfer ?? []);
      } catch (error) {
        parentPort.postMessage({ id: msg.id, ok: false, error });
      }
    });
  }
}

attachMessageLoop();
