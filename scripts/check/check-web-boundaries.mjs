#!/usr/bin/env node
// L0 and domain packages communicate through public APIs. A bundled L3 page and
// the L2 worker must also be independently loadable, even when shipped together.
import { existsSync } from "node:fs";
import { readdir, readFile, stat } from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const require = createRequire(path.join(root, "web", "package.json"));
// [name, source file or directory, forbidden paths]. A wildcard matches one directory level.
export const boundaries = [
  ["core-to-domain", "web/src", ["plugins"]],
  ["domain-to-core", "plugins/*", ["web/src", "web/dist"]],
  ["L2-to-L3", "plugins/*/runtime", ["plugins/*/web", "plugins/*/ui", "plugins/*/web.mjs"]],
  ["L3-to-L2", "plugins/*/web", ["plugins/*/runtime"]],
  ["L3-to-L2", "plugins/*/ui", ["plugins/*/runtime"]],
  ["L3-to-L2", "plugins/*/web.mjs", ["plugins/*/runtime"]],
];

async function expand(directory, parts) {
  if (!parts.length) return existsSync(directory) ? [directory] : [];
  const [part, ...rest] = parts;
  if (part !== "*") return expand(path.join(directory, part), rest);
  if (!existsSync(directory)) return [];
  const found = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (entry.isDirectory() && !entry.name.startsWith(".")) {
      found.push(...await expand(path.join(directory, entry.name), rest));
    }
  }
  return found;
}

async function sourceFiles(directory, extensions = /\.[cm]?[jt]sx?$/) {
  const found = [];
  if (!existsSync(directory)) return found;
  if (extensions.test(directory) && (await stat(directory)).isFile()) return [directory];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (["node_modules", "dist"].includes(entry.name)) continue;
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) found.push(...await sourceFiles(full, extensions));
    else if (extensions.test(entry.name)) found.push(full);
  }
  return found.sort();
}

// Static imports, re-exports, require and dynamic import(): every path a module reaches.
function importedPaths(text) {
  return require("typescript").preProcessFile(text, true, true).importedFiles.map(
    (reference) => reference.fileName);
}

export async function violations(root, definitions = boundaries) {
  const found = {};
  for (const [name, source, forbidden] of definitions) {
    found[name] ??= [];
    const targets = (await Promise.all(forbidden.map((item) =>
      item.includes("*") ? expand(root, item.split("/")) : [path.join(root, item)]))).flat();
    for (const directory of await expand(root, source.split("/"))) {
      for (const file of await sourceFiles(directory)) {
        for (const specifier of importedPaths(await readFile(file, "utf8"))) {
          if (!specifier.startsWith(".")) continue;
          const target = path.resolve(path.dirname(file), specifier);
          if (!targets.some((base) => target === base || target.startsWith(base + path.sep))) continue;
          found[name].push(`${path.relative(root, file)} -> ${path.relative(root, target)}`);
        }
      }
    }
    found[name].sort();
  }
  return found;
}

export async function engineeringVocabulary(root) {
  const found = [];
  const vocabulary = /github|query\.core\.git|worktree|pull_request|linkGithubRevisions/i;
  for (const segment of ["core", "kit", "sdk"]) {
    for (const file of await sourceFiles(path.join(root, "web", "src", segment), /\.(?:[cm]?[jt]sx?|css|html)$/i)) {
      const lines = (await readFile(file, "utf8")).split("\n");
      for (const [index, line] of lines.entries()) {
        if (vocabulary.test(line)) found.push(`${path.relative(root, file)}:${index + 1}`);
      }
    }
  }
  return found.sort();
}

export function differences(recorded, current) {
  return Object.fromEntries(Object.keys(current).map((name) => [name, {
    added: current[name].filter((violation) => !recorded[name]?.includes(violation)),
    removed: (recorded[name] ?? []).filter((violation) => !current[name].includes(violation)),
  }]));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const recorded = JSON.parse(await readFile(new URL("./web-boundaries.json", import.meta.url), "utf8"));
  const vocabulary = await engineeringVocabulary(root);
  if (vocabulary.length) {
    for (const location of vocabulary) console.error(`web-boundaries: engineering vocabulary at ${location}`);
    process.exit(1);
  }
  const current = await violations(root);
  const changes = differences(recorded, current);
  const changed = Object.values(changes).some(({ added, removed }) => added.length || removed.length);
  if (changed) {
    for (const [name, { added, removed }] of Object.entries(changes)) {
      for (const violation of added) console.error(`web-boundaries: new ${name} import: ${violation}`);
      for (const violation of removed) {
        console.error(`web-boundaries: recorded ${name} import is gone: ${violation}`);
      }
    }
    console.error("web-boundaries: update scripts/check/web-boundaries.json to the current imports");
    process.exit(1);
  }
  const summary = Object.entries(current).map(([name, list]) => `${name} ${list.length}`);
  console.log(`web-boundaries: OK — ${summary.join(", ")}, engineering vocabulary 0 hits`);
}
