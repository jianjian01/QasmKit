#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { createRequire } from "node:module";
import { binaryName, platformPackageName } from "../lib/platform.mjs";

const require = createRequire(import.meta.url);

try {
  const packageName = platformPackageName();
  const executable = binaryName();
  let binary;
  try {
    binary = require.resolve(`${packageName}/bin/${executable}`);
  } catch (error) {
    if (error?.code === "MODULE_NOT_FOUND") {
      throw new Error(
        `Missing ${packageName}. Reinstall @qasmkit/cli with optional dependencies enabled.`,
      );
    }
    throw error;
  }

  const result = spawnSync(binary, process.argv.slice(2), { stdio: "inherit" });
  if (result.error) {
    throw result.error;
  }
  if (result.signal) {
    process.kill(process.pid, result.signal);
  } else {
    process.exitCode = result.status ?? 1;
  }
} catch (error) {
  console.error(`@qasmkit/cli: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}
