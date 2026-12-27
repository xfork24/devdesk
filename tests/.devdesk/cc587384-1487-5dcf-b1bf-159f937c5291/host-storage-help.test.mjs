import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const sourcePath = "crates/host/src/main.rs";
const storageAnchor = "       devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH";
const newUsages = [
  "       devdesk-host storage backup --data PATH --out PATH",
  "       devdesk-host storage restore --data PATH --from PATH",
  "       devdesk-host storage admit --data PATH --reconciliation PATH",
];

// Decoded run() help template at 8acdb216cd7dbf2392de8320cf9f5a227100f376.
// UTF-8 SHA-256: 884b753a02b87bec4aad1cb04a5f7bb94fbea2729d537dba1ac21c0e25de9d7a.
const baselineTemplate = [
  "DevDesk {}",
  "Usage: devdesk-host [--data PATH | --setup] [--host IP] [--port 4317] [--public-url http(s)://HOST:PORT] [--web-dir DIR] [--bootstrap-file PATH] [--prepare-credentials]",
  "                    [--builtin-packages DIR [--enable-builtin-packages]] [--trial-web-root DIR --trial-browser FILE]",
  "       devdesk-host --data PATH --authorize-credential REFERENCE",
  "       devdesk-host sandbox-policy --print|--check|--install",
  "       devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH",
  "Default data parent: ./data. Use --setup to choose a data parent in the Web setup page.",
  "Default host: 127.0.0.1. Remote listening requires DEVDESK_ACCESS_TOKEN (32+ characters).",
  "Without --web-dir the Host serves the client protocol only.",
  "--prepare-credentials requires startup credential checks to succeed before opening the workspace.",
  "--builtin-packages compares the enabled packages with the ZIPs in DIR and reports differences. With --enable-builtin-packages newer versions are installed and enabled at start.",
  "--trial-web-root and --trial-browser select the page check of service trials (same as DEVDESK_TRIAL_WEB_ROOT and DEVDESK_TRIAL_BROWSER_BIN).",
].join("\n");

function readHelpTemplate() {
  const source = readFileSync(sourcePath, "utf8");
  const runFunctions = [...source.matchAll(/^async fn run\(\)[^\n]*\{\n([\s\S]*?)^\}/gm)];
  if (runFunctions.length !== 1) {
    throw new Error(`${sourcePath}: expected one run() function, found ${runFunctions.length}`);
  }

  const helpBranches = [...runFunctions[0][1].matchAll(
    /^    if args\.iter\(\)\.any\(\|a\| a == "--help"\) \{\n([\s\S]*?)^    \}/gm,
  )];
  if (helpBranches.length !== 1) {
    throw new Error(`${sourcePath}: expected one --help branch in run(), found ${helpBranches.length}`);
  }

  // Capture the whole quoted token, including escaped quotes and newlines.
  const printAndReturn = /^\s*println!\(\s*("(?:[^"\\]|\\.)*"),\s*env!\("CARGO_PKG_VERSION"\)\s*,?\s*\);\s*return Ok\(\(\)\);\s*$/;
  const print = helpBranches[0][1].match(printAndReturn);
  if (!print) {
    throw new Error(`${sourcePath}: expected the --help println! literal, version argument, and immediate return`);
  }

  try {
    return JSON.parse(print[1]);
  } catch (cause) {
    throw new Error(`${sourcePath}: could not decode the --help println! literal`, { cause });
  }
}

test("AC-2: --help lists backup, restore, and admit once, directly after the existing storage usage", () => {
  const lines = readHelpTemplate().split("\n");
  const anchorIndex = lines.indexOf(storageAnchor);
  if (anchorIndex < 0 || anchorIndex !== lines.lastIndexOf(storageAnchor)) {
    throw new Error(`${sourcePath}: expected one existing storage usage line in the --help template`);
  }

  const counts = newUsages.map((usage) => lines.filter((line) => line === usage).length);
  const countDetails = newUsages.map((usage, index) => `${counts[index]} × ${JSON.stringify(usage)}`);
  assert.deepEqual(counts, [1, 1, 1], `Expected one exact line for each storage usage:\n${countDetails.join("\n")}`);
  assert.deepEqual(
    lines.slice(anchorIndex + 1, anchorIndex + 4),
    newUsages,
    "The three usages must appear consecutively after the existing storage usage",
  );
  assert.match(lines[anchorIndex + 4] ?? "", /^Default data parent:/);
});

test("AC-3: --help preserves the original template around the three inserted storage usages", () => {
  const template = readHelpTemplate();
  const lines = template.split("\n");
  const anchorIndex = lines.indexOf(storageAnchor);
  if (
    anchorIndex >= 0 &&
    newUsages.every((usage, index) => lines[anchorIndex + 1 + index] === usage)
  ) {
    lines.splice(anchorIndex + 1, newUsages.length);
    assert.equal(lines.join("\n"), baselineTemplate);
  } else {
    assert.equal(template, baselineTemplate);
  }
});
