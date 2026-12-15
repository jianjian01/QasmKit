import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { binaryName, platformPackageName } from "../lib/platform.mjs";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

test("maps every published native target", () => {
  assert.equal(platformPackageName("darwin", "arm64"), "@qasmkit/cli-darwin-arm64");
  assert.equal(platformPackageName("darwin", "x64"), "@qasmkit/cli-darwin-x64");
  assert.equal(platformPackageName("linux", "arm64", "2.39"), "@qasmkit/cli-linux-arm64");
  assert.equal(platformPackageName("linux", "x64", "2.35"), "@qasmkit/cli-linux-x64");
  assert.equal(platformPackageName("win32", "x64"), "@qasmkit/cli-win32-x64");
  assert.equal(binaryName("win32"), "qasmkit.exe");
  assert.equal(binaryName("linux"), "qasmkit");
});

test("rejects unsupported platforms and Linux without glibc 2.35+", () => {
  assert.throws(() => platformPackageName("linux", "x64", undefined), /require glibc 2\.35/);
  assert.throws(() => platformPackageName("linux", "x64", "2.31"), /require glibc 2\.35.*2\.31/);
  assert.throws(() => platformPackageName("linux", "arm64", "2.34"), /require glibc 2\.35.*2\.34/);
  assert.throws(() => platformPackageName("freebsd", "x64"), /Unsupported platform/);
  assert.throws(() => platformPackageName("darwin", "ppc64"), /Unsupported platform/);
});

test("skips process.report.getReport on non-Linux platforms", () => {
  const original = process.report?.getReport;
  if (!original) {
    return;
  }
  let calls = 0;
  process.report.getReport = () => {
    calls += 1;
    return original.call(process.report);
  };
  try {
    assert.equal(platformPackageName("darwin", "arm64"), "@qasmkit/cli-darwin-arm64");
    assert.equal(platformPackageName("win32", "x64"), "@qasmkit/cli-win32-x64");
    assert.equal(calls, 0);
  } finally {
    process.report.getReport = original;
  }
});

test("reports a missing platform package without a stack trace", () => {
  const work = mkdtempSync(join(tmpdir(), "qasmkit-node-launcher-"));
  try {
    const cli = join(work, "cli");
    cpSync(join(packageRoot, "bin"), join(cli, "bin"), { recursive: true });
    cpSync(join(packageRoot, "lib"), join(cli, "lib"), { recursive: true });
    const result = spawnSync(process.execPath, [join(cli, "bin", "qasmkit.js"), "--version"], {
      encoding: "utf8",
      cwd: work,
      env: { ...process.env, NODE_PATH: "" },
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /^@qasmkit\/cli: Missing @qasmkit\/cli-/);
    assert.doesNotMatch(result.stderr, /\n\s+at /);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
