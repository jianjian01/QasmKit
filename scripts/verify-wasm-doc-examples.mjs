#!/usr/bin/env node
/**
 * Extract and execute marked JavaScript examples from docs/wasm.md
 * against the locally built bindings/wasm/js package.
 */

import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(scriptDir, "..");
const docPath = join(repoRoot, "docs", "wasm.md");
const localEntryUrl = pathToFileURL(
  join(repoRoot, "bindings", "wasm", "js", "src", "index.mjs"),
).href;

const markdown = readFileSync(docPath, "utf8");
const markerRe = /^<!-- verify-wasm-js: ([\w-]+) -->\r?\n```js\r?\n([\s\S]*?)^```[ \t]*$/gm;

const examples = [];
for (const match of markdown.matchAll(markerRe)) {
  examples.push({ name: match[1], code: match[2] });
}

if (examples.length === 0) {
  console.error(`No verify-wasm-js examples found in ${docPath}`);
  process.exit(1);
}

const workDir = mkdtempSync(join(tmpdir(), "qasmkit-wasm-docs-"));
try {
  for (const { name, code } of examples) {
    const rewritten = code.replaceAll('from "qasmkit"', `from "${localEntryUrl}"`);
    const file = join(workDir, `${name}.mjs`);
    writeFileSync(file, rewritten, "utf8");
    console.log(`Running docs/wasm.md example: ${name}`);
    const res = spawnSync(process.execPath, [file], { stdio: "inherit" });
    if (res.status !== 0) {
      console.error(`Example ${name} failed with exit code ${res.status}`);
      process.exit(res.status ?? 1);
    }
  }
  console.log(`Verified ${examples.length} docs/wasm.md examples.`);
} finally {
  rmSync(workDir, { recursive: true, force: true });
}
