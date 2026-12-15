import {
  analyze as rawAnalyze,
  normalize as rawNormalize,
  qasm2ToQasm3 as rawQasm2ToQasm3,
  qasm3ToQasm2 as rawQasm3ToQasm2,
} from "../pkg/qasmkit_wasm.js";

const DEFAULT_MAX_BYTES = 8n * 1024n * 1024n;
const DEFAULT_MAX_TOTAL_INCLUDE_BYTES = 16n * 1024n * 1024n;
const DEFAULT_MAX_INCLUDES = 256n;

function parseLimitU64(val, fallback) {
  if (val === undefined || val === null) {
    return fallback;
  }
  if (typeof val === "number") {
    if (Number.isInteger(val) && val >= 0 && val <= Number.MAX_SAFE_INTEGER) {
      return BigInt(val);
    }
    return null; // defer invalid_input error to Rust boundary
  }
  if (typeof val === "bigint") {
    return val >= 0n ? val : null;
  }
  if (typeof val === "string" && /^\d+$/.test(val)) {
    return BigInt(val);
  }
  return null;
}

function makeBudgetError(message) {
  return {
    phase: "budget",
    message,
    diagnostics: [{ severity: "error", message, labels: [], notes: [] }],
    diagnosticsTruncated: false,
    rendered: `error: ${message}`,
  };
}

function utf8ByteLength(str, limit) {
  const len = BigInt(str.length);
  if (len > limit) {
    return len;
  }
  let bytes = 0n;
  for (let i = 0; i < str.length; i++) {
    const code = str.charCodeAt(i);
    if (code < 0x80) {
      bytes += 1n;
    } else if (code < 0x800) {
      bytes += 2n;
    } else if (code >= 0xd800 && code <= 0xdbff) {
      if (i + 1 < str.length) {
        const next = str.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          bytes += 4n;
          i++;
        } else {
          // Lone high surrogate encodes as U+FFFD (3 UTF-8 bytes)
          bytes += 3n;
        }
      } else {
        bytes += 3n;
      }
    } else {
      // Remaining BMP characters and lone low surrogates encode as 3 UTF-8 bytes
      bytes += 3n;
    }
    if (bytes > limit) {
      return bytes;
    }
  }
  return bytes;
}

function precheckInputLimits(source, analyzeOptions, checkIncludes = true) {
  const limits = analyzeOptions?.limits;
  const maxBytes = parseLimitU64(limits?.maxBytes, DEFAULT_MAX_BYTES);
  if (typeof source === "string" && maxBytes !== null) {
    const sourceBytes = utf8ByteLength(source, maxBytes);
    if (sourceBytes > maxBytes) {
      throw makeBudgetError(
        `source size ${sourceBytes} bytes exceeds maxBytes limit of ${maxBytes} bytes`,
      );
    }
  }
  if (!checkIncludes) {
    return;
  }
  const includes = analyzeOptions?.includes;
  if (includes && typeof includes === "object" && !Array.isArray(includes)) {
    const entries = Object.entries(includes);
    const maxIncludes = parseLimitU64(limits?.maxIncludes, DEFAULT_MAX_INCLUDES);
    if (maxIncludes !== null && BigInt(entries.length) > maxIncludes) {
      throw makeBudgetError(
        `include count ${entries.length} exceeds maxIncludes limit of ${maxIncludes}`,
      );
    }
    const maxTotal = parseLimitU64(
      limits?.maxTotalIncludeBytes,
      DEFAULT_MAX_TOTAL_INCLUDE_BYTES,
    );
    if (maxTotal !== null) {
      let total = 0n;
      for (const [, content] of entries) {
        if (typeof content === "string") {
          const remaining = maxTotal - total;
          const fileBytes = utf8ByteLength(content, remaining);
          total += fileBytes;
          if (total > maxTotal) {
            throw makeBudgetError(
              `total include size exceeds maxTotalIncludeBytes limit of ${maxTotal} bytes`,
            );
          }
        }
      }
    }
  }
}

export function analyze(source, options) {
  precheckInputLimits(source, options, true);
  return rawAnalyze(source, options);
}

export function normalize(source, analyzeOptions, emitOptions) {
  precheckInputLimits(source, analyzeOptions, false);
  return rawNormalize(source, analyzeOptions, emitOptions);
}

export function qasm2ToQasm3(source, options) {
  precheckInputLimits(source, options?.analyze, true);
  return rawQasm2ToQasm3(source, options);
}

export function qasm3ToQasm2(source, options) {
  precheckInputLimits(source, options?.analyze, true);
  return rawQasm3ToQasm2(source, options);
}

export { init } from "./init.mjs";
export { QasmKitWorker } from "./worker-client.mjs";
export {
  AnalysisResult,
  Circuit,
  CircuitBuilder,
  ExecutionPlan,
  ParameterizedPlan,
  Program,
  Simulator,
  Statevector,
  Statevector32,
  detectVersion,
} from "../pkg/qasmkit_wasm.js";
