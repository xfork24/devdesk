import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  readFileSync,
  readdirSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve, basename } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));
const require = createRequire(join(root, "web/package.json"));
const { TraceMap, decodedMappings } = require("@jridgewell/trace-mapping");
const ts = require("typescript");

function walk(path, suffix) {
  return readdirSync(path, { recursive: true, withFileTypes: true })
    .filter((file) => file.isFile() && file.name.endsWith(suffix))
    .map((file) => join(file.parentPath, file.name))
    .sort();
}

function lineStarts(source) {
  const starts = [0];
  for (const match of source.matchAll(/\n/g)) starts.push(match.index + 1);
  return starts;
}

// V8's inner ranges override the count of their containing function/block.
export function hitsAt(functions, orderedOffsets) {
  const ranges = functions
    .flatMap((fn) => fn.ranges)
    .sort((a, b) => a.startOffset - b.startOffset || b.endOffset - a.endOffset);
  const nested = [];
  let index = 0;
  return orderedOffsets.map((offset) => {
    while (index < ranges.length && ranges[index].startOffset <= offset) {
      const range = ranges[index++];
      while (nested.at(-1)?.endOffset <= range.startOffset) nested.pop();
      nested.push(range);
    }
    while (nested.at(-1)?.endOffset <= offset) nested.pop();
    return (nested.at(-1)?.count ?? 0) > 0;
  });
}

// Chromium can reuse script IDs after cross-site navigation. Within a
// document an ID has one URL. Across loads the ID + URL must agree on bytes.
export function* matchingScripts({ entries, documents }, chunks) {
  const parsed = new Map();
  for (const scripts of documents) {
    const urls = new Map();
    for (const { scriptId, url, hash } of scripts) {
      const sources = parsed.get(scriptId) ?? new Map();
      if (
        (urls.has(scriptId) && urls.get(scriptId) !== url) ||
        (sources.has(url) && sources.get(url) !== hash)
      )
        throw new Error(`Conflicting coverage script ID ${scriptId}`);
      urls.set(scriptId, url);
      sources.set(url, hash);
      parsed.set(scriptId, sources);
    }
  }
  for (const entry of entries) {
    const pathname = new URL(entry.url).pathname;
    const owner = /\/domain-assets\//.test(pathname) ? "software" : "core";
    const chunk = chunks.get(`${owner}/${basename(pathname)}`);
    if (!chunk) continue;
    if (
      typeof entry.scriptId !== "string" ||
      !entry.scriptId ||
      parsed.get(entry.scriptId)?.get(entry.url) !== chunk.hash ||
      (entry.source !== undefined && entry.source !== chunk.text)
    )
      throw new Error(`Coverage source does not match built chunk ${pathname}`);
    yield { owner, chunk, entry };
  }
}

function transpiledLines(path, source) {
  const lowered = ts.transpileModule(source, {
    fileName: path,
    compilerOptions: {
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ESNext,
      jsx: ts.JsxEmit.ReactJSX,
      removeComments: true,
      sourceMap: true,
    },
  });
  return new Set(
    decodedMappings(new TraceMap(lowered.sourceMapText)).flatMap((row) =>
      row.filter((segment) => segment.length > 1).map((segment) => segment[2]),
    ),
  );
}

function collect(out) {
  const scopes = [
    "web/src",
    "plugins/software-development/web/src",
    "plugins/software-development/web/entry.tsx",
    "plugins/software-development/runtime",
  ];
  const tracked = execFileSync("git", ["ls-files", "-z", "--", ...scopes], {
    cwd: root,
    encoding: "utf8",
  });
  const files = new Map(
    tracked
      .split("\0")
      .filter(
        (name) => /\.(?:[cm]?[jt]sx?)$/.test(name) && !name.endsWith(".d.ts"),
      )
      .map((name) => [name, { mapped: new Set(), hit: new Set() }]),
  );
  const artifact = join(out, "artifacts/coverage");
  const chunks = new Map();
  for (const owner of ["core", "software"]) {
    for (const path of walk(join(artifact, owner), ".map")) {
      const text = readFileSync(path.slice(0, -4), "utf8");
      const map = new TraceMap(
        readFileSync(path, "utf8"),
        pathToFileURL(realpathSync(path)).href,
      );
      const lineOffsets = lineStarts(text);
      const sources = map.resolvedSources.map((source) =>
        source.startsWith("file:")
          ? relative(root, fileURLToPath(source))
          : null,
      );
      const points = [];
      for (const [line, segments] of decodedMappings(map).entries()) {
        for (const [column, source, original] of segments) {
          const file = files.get(sources[source]);
          if (!file) continue;
          file.mapped.add(original);
          points.push({
            offset: lineOffsets[line] + column,
            file,
            line: original,
          });
        }
      }
      const key = `${owner}/${basename(path, ".map")}`;
      if (chunks.has(key)) throw new Error(`Ambiguous coverage chunk ${key}`);
      const hash = createHash("sha256").update(text).digest("hex");
      chunks.set(key, { text, hash, points });
    }
  }

  const profiles = walk(join(out, "browser"), "v8-coverage.json");
  let browserScripts = 0;
  const seenOwners = new Set();
  for (const profile of profiles) {
    const data = JSON.parse(readFileSync(profile, "utf8"));
    for (const { owner, chunk, entry } of matchingScripts(data, chunks)) {
      seenOwners.add(owner);
      browserScripts++;
      const hits = hitsAt(
        entry.functions,
        chunk.points.map(({ offset }) => offset),
      );
      chunk.points.forEach(({ file, line }, index) => {
        if (hits[index]) file.hit.add(line);
      });
    }
  }
  if (seenOwners.size !== 2)
    throw new Error(
      `Expected browser coverage for both workbenches: ${[...seenOwners]}`,
    );

  let nodeScripts = 0;
  for (const profile of walk(join(out, "node-v8"), ".json")) {
    for (const entry of JSON.parse(readFileSync(profile, "utf8")).result) {
      if (!entry.url.startsWith("file:")) continue;
      const path = fileURLToPath(entry.url);
      const name = relative(root, path);
      const file = files.get(name);
      if (!file || !name.startsWith("plugins/software-development/runtime/"))
        continue;
      nodeScripts++;
      const source = readFileSync(path, "utf8");
      for (const line of transpiledLines(path, source)) file.mapped.add(line);
      const starts = lineStarts(source);
      const text = source.split("\n");
      const lines = [...file.mapped].sort((a, b) => a - b);
      const hits = hitsAt(
        entry.functions,
        lines.map(
          (line) => starts[line] + Math.max(0, text[line].search(/\S/)),
        ),
      );
      lines.forEach((line, index) => {
        if (hits[index]) file.hit.add(line);
      });
    }
  }
  if (!nodeScripts)
    throw new Error("No software domain runtime coverage was collected");

  const groups = {};
  const rows = {};
  for (const [path, file] of files) {
    const mapped = file.mapped.size > 0;
    if (!mapped)
      file.mapped = transpiledLines(
        path,
        readFileSync(join(root, path), "utf8"),
      );
    rows[path] = { lines: file.mapped.size, covered: file.hit.size, mapped };
    const scope = path.startsWith("web/src")
      ? "L0-Web"
      : path.includes("/runtime/")
        ? "L2-Worker"
        : "L2-Web";
    const group = (groups[scope] ??= {
      lines: 0,
      covered: 0,
      files: 0,
      zeroOrUnmappedFiles: 0,
    });
    group.lines += file.mapped.size;
    group.covered += file.hit.size;
    group.files++;
    if (!file.hit.size) group.zeroOrUnmappedFiles++;
  }
  for (const name of ["L0-Web", "L2-Web", "L2-Worker"])
    if (!groups[name]?.covered)
      throw new Error(`No mapped execution for ${name}`);
  return {
    groups,
    files: rows,
    profiles: profiles.length,
    browserScripts,
    nodeScripts,
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = resolve(process.argv[2]);
  const result = collect(out);
  writeFileSync(
    join(out, "web-coverage.json"),
    JSON.stringify(result, null, 2) + "\n",
  );
  console.log(JSON.stringify(result.groups));
}
