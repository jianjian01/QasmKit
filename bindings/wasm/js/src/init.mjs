import initWasm, {
  AnalysisResult,
  Circuit,
  CircuitBuilder,
  ExecutionPlan,
  ParameterizedPlan,
  Program,
  Simulator,
  Statevector,
  Statevector32,
} from "../pkg/qasmkit_wasm.js";

let initPromise = null;

function installExtensions() {
  if (typeof Symbol !== "undefined" && typeof Symbol.dispose === "symbol") {
    for (const cls of [
      AnalysisResult,
      Program,
      Circuit,
      CircuitBuilder,
      ExecutionPlan,
      ParameterizedPlan,
      Simulator,
      Statevector,
      Statevector32,
    ]) {
      if (cls && cls.prototype && !(Symbol.dispose in cls.prototype)) {
        Object.defineProperty(cls.prototype, Symbol.dispose, {
          value() {
            this.free();
          },
          configurable: true,
          writable: true,
        });
      }
    }
  }

  if (Simulator && Simulator.prototype && !("expectationBatch" in Simulator.prototype)) {
    Object.defineProperty(Simulator.prototype, "expectationBatch", {
      value(plans, terms) {
        if (!Array.isArray(plans)) {
          throw {
            phase: "invalid_input",
            message: "plans must be an array of ExecutionPlan handles",
            diagnostics: [],
            diagnosticsTruncated: false,
            rendered: "",
          };
        }
        const clones = plans.map((plan) => {
          if (!plan || typeof plan._cloneHandle !== "function") {
            throw {
              phase: "invalid_input",
              message: "each element of plans must be a live ExecutionPlan handle",
              diagnostics: [],
              diagnosticsTruncated: false,
              rendered: "",
            };
          }
          return plan._cloneHandle();
        });
        return this._expectationBatch(clones, terms);
      },
      configurable: true,
      writable: true,
    });
  }
}

/**
 * Idempotently initializes the QasmKit WASM module across browsers, Node.js,
 * Deno, Bun, and Edge runtimes.
 *
 * @param {WebAssembly.Module | ArrayBuffer | Uint8Array | URL | Response | string} [input]
 */
export async function init(input) {
  if (!initPromise) {
    initPromise = (async () => {
      if (input !== undefined) {
        await initWasm({ module_or_path: input });
      } else {
        const wasmUrl = new URL("../pkg/qasmkit_wasm_bg.wasm", import.meta.url);
        if (wasmUrl.protocol === "file:") {
          const { readFile } = await import("node:fs/promises");
          const bytes = await readFile(wasmUrl);
          await initWasm({ module_or_path: bytes });
        } else {
          await initWasm({ module_or_path: wasmUrl });
        }
      }
      installExtensions();
    })().catch((err) => {
      initPromise = null;
      throw err;
    });
  }
  return initPromise;
}
