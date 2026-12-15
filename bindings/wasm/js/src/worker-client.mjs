/**
 * Cross-runtime Worker client (Web Worker in browsers, `node:worker_threads` in Node.js).
 *
 * Handles are not shared across worker boundaries; every RPC transfers plain data or
 * Transferable TypedArrays. Calling `terminate()` cancels all pending calls and destroys
 * the underlying worker instance.
 */
export class QasmKitWorker {
  #worker = null;
  #isNode = false;
  #nextId = 1;
  #pending = new Map();
  #terminated = false;
  #fatalError = null;

  static async create(options = {}) {
    const instance = new QasmKitWorker();
    await instance.#start(options.workerUrl);
    return instance;
  }

  async #start(customWorkerUrl) {
    const workerUrl =
      customWorkerUrl instanceof URL
        ? customWorkerUrl
        : typeof customWorkerUrl === "string"
          ? new URL(customWorkerUrl, import.meta.url)
          : new URL("./worker.mjs", import.meta.url);
    if (typeof Worker === "function" && workerUrl.protocol !== "file:") {
      this.#isNode = false;
      this.#worker = new Worker(workerUrl, { type: "module" });
      this.#worker.onmessage = (event) => this.#onMessage(event.data);
      this.#worker.onerror = (event) =>
        this.#markFailed(event.error ?? new Error(event.message || "QasmKitWorker error"));
    } else {
      const { Worker: NodeWorker } = await import("node:worker_threads");
      this.#isNode = true;
      // Avoid inheriting parent-only flags (e.g. `--input-type=module` from `node -e`)
      // that Node rejects for file-backed workers.
      this.#worker = new NodeWorker(workerUrl, { execArgv: [] });
      this.#worker.on("message", (data) => this.#onMessage(data));
      this.#worker.on("error", (err) => this.#markFailed(err));
      this.#worker.on("exit", (code) => {
        if (!this.#terminated) {
          this.#markFailed(new Error(`QasmKitWorker exited unexpectedly with code ${code}`));
        }
      });
    }
  }

  #onMessage(msg) {
    const entry = this.#pending.get(msg.id);
    if (!entry) return;
    this.#pending.delete(msg.id);
    if (msg.ok) {
      entry.resolve(msg.value);
    } else {
      entry.reject(msg.error);
    }
  }

  #markFailed(err) {
    if (!this.#fatalError) {
      this.#fatalError = err instanceof Error ? err : new Error(String(err));
    }
    this.#terminated = true;
    this.#worker = null;
    this.#failAll(this.#fatalError);
  }

  #failAll(err) {
    for (const entry of this.#pending.values()) {
      entry.reject(err);
    }
    this.#pending.clear();
  }

  #call(op, payload, transfer = []) {
    if (this.#fatalError) {
      return Promise.reject(this.#fatalError);
    }
    if (this.#terminated || !this.#worker) {
      return Promise.reject({
        phase: "invalid_input",
        message: "QasmKitWorker has been terminated",
        diagnostics: [],
        diagnosticsTruncated: false,
        rendered: "",
      });
    }
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      try {
        this.#worker.postMessage({ id, op, payload }, transfer);
      } catch (err) {
        this.#pending.delete(id);
        reject(err);
      }
    });
  }

  detectVersion(source) {
    return this.#call("detectVersion", { source });
  }

  normalize(source, analyzeOptions, emitOptions) {
    return this.#call("normalize", { source, analyzeOptions, emitOptions });
  }

  qasm2ToQasm3(source, options) {
    return this.#call("qasm2ToQasm3", { source, options });
  }

  qasm3ToQasm2(source, options) {
    return this.#call("qasm3ToQasm2", { source, options });
  }

  analyze(source, options, rich = false) {
    return this.#call("analyze", { source, options, rich });
  }

  sample(source, runOptions, options = {}) {
    return this.#call("sample", {
      source,
      runOptions,
      analyzeOptions: options.analyzeOptions,
      lowerOptions: options.lowerOptions,
      compileOptions: options.compileOptions,
      limits: options.limits,
      algorithm: options.algorithm,
    });
  }

  expectation(source, terms, options = {}) {
    return this.#call("expectation", {
      source,
      terms,
      analyzeOptions: options.analyzeOptions,
      lowerOptions: options.lowerOptions,
      compileOptions: options.compileOptions,
      limits: options.limits,
    });
  }

  sweepExpectation(source, flatParams, terms, options = {}) {
    const arr = flatParams instanceof Float64Array ? flatParams : Float64Array.from(flatParams);
    return this.#call("sweepExpectation", {
      source,
      flatParams: arr,
      terms,
      analyzeOptions: options.analyzeOptions,
      lowerOptions: options.lowerOptions,
      compileOptions: options.compileOptions,
      limits: options.limits,
    });
  }

  async terminate() {
    if (this.#terminated) return;
    this.#terminated = true;
    this.#failAll({
      phase: "invalid_input",
      message: "QasmKitWorker terminated",
      diagnostics: [],
      diagnosticsTruncated: false,
      rendered: "",
    });
    if (this.#worker) {
      if (this.#isNode) {
        await this.#worker.terminate();
      } else {
        this.#worker.terminate();
      }
      this.#worker = null;
    }
  }
}
