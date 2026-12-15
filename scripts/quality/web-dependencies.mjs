// Measure authored Web imports, catalog references and advertised package requirements.
import { execFileSync } from "node:child_process";
import { readFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import ts from "../../web/node_modules/typescript/lib/typescript.js";
import { REFERENCE_FIELDS } from "../../sdk/domain/lib/package.mjs";
import { negotiate, readJson } from "../../sdk/domain/lib/sdk.mjs";
import { usageIndex } from "../../sdk/domain/lib/usage-index.mjs";
import {
  engineeringVocabulary,
  violations,
} from "../check/check-web-boundaries.mjs";

const software = "plugins/software-development";
const onboarding = "plugins/domain-onboarding";
// The onboarding sources are generated, never copied from a cached ZIP.
const generated = mkdtempSync(path.join(tmpdir(), "quality-domain-"));
process.once("exit", () => rmSync(generated, { recursive: true, force: true }));
execFileSync(process.execPath, [`${onboarding}/model.mjs`, generated]);
const onboardUI = /^(?:web|attachments|holdout|target|team-definition)\.mjs$/;
const isOnboarding = (file) =>
  file.startsWith(onboarding + "/") &&
  onboardUI.test(file.slice(onboarding.length + 1));
const bundles = {
  "L0/kernel": "kernel/core",
  "L1/kernel": "kernel/engineering",
  "L2/software": `${software}/catalog`,
  "L2/onboarding": `${generated}/catalog`,
};
const publicWeb = {
  "@devdesk/web-sdk": "web/src/sdk",
  "/assets/devdesk-ui.mjs": "web/src/sdk",
  "/assets/devdesk-kit.mjs": "web/src/kit",
  "@devdesk/web-kit": "web/src/kit",
};
const tracked = execFileSync("git", [
  "ls-files",
  "-z",
  "--cached",
  "--others",
  "--exclude-standard",
])
  .toString()
  .split("\0");
const files = [...new Set(tracked)].filter(
  (file) =>
    (isOnboarding(file) ||
      file.startsWith("web/src/") ||
      file.startsWith(`${software}/web/`)) &&
    /\.[cm]?[jt]sx?$/.test(file) &&
    !/\.(?:test|spec|config|d)\.[cm]?[jt]sx?$/.test(file),
);
const webLayer = (file) => {
  if (file === "web/package.json") return "L0/metadata";
  if (file.startsWith("web/src/")) return `L0/${file.split("/")[2]}`;
  if (file.startsWith(`${software}/web/`)) return "L3/software";
  if (isOnboarding(file)) return "L3/onboarding";
  return null;
};
const boundary = (scope) => scope.split("/")[0];

function webImports() {
  const edges = [];
  const invalid = [];
  let external = 0;
  for (const file of files) {
    const from = webLayer(file);
    const source = readFileSync(file, "utf8");
    for (const { fileName: specifier } of ts.preProcessFile(source, true, true)
      .importedFiles) {
      const exported = Object.hasOwn(publicWeb, specifier);
      if (!exported && !specifier.startsWith(".")) {
        if (specifier.startsWith("@devdesk/"))
          invalid.push({ file, specifier });
        else external += 1;
        continue;
      }
      const target = exported
        ? publicWeb[specifier]
        : path.posix.normalize(
            path.posix.join(path.posix.dirname(file), specifier),
          );
      const to = webLayer(target);
      if (!to) {
        invalid.push({ file, specifier, target });
        continue;
      }
      const edge = {
        from,
        to,
        file,
        target,
        specifier,
        via: exported ? "public" : "relative",
      };
      edges.push(edge);
      if (
        (boundary(from) === "L0" && boundary(to) !== "L0") ||
        (boundary(from) !== "L0" && from !== to && !exported) ||
        (from === "L0/sdk" && ![from, "L0/metadata"].includes(to)) ||
        (from === "L0/kit" && to === "L0/core")
      )
        invalid.push(edge);
    }
  }
  return {
    files: files.length,
    external_imports: external,
    edges,
    violations: invalid,
  };
}

function referenceFields(source) {
  const targets = [];
  for (const container of [source, source.data]) {
    for (const key of REFERENCE_FIELDS) {
      const values = container?.[key];
      for (const target of Array.isArray(values) ? values : [values]) {
        if (typeof target === "string" && /:\d+$/.test(target))
          targets.push(target);
      }
    }
  }
  return targets;
}

function catalogReferences() {
  const owners = new Map();
  const sources = Object.entries(bundles).flatMap(([scope, directory]) =>
    Object.values(readJson(`${directory}/manifest.json`).types)
      .flat()
      .map((file) => {
        const catalog = readJson(`${directory}/${file}`);
        const id = `${catalog.identity}:${catalog.revision}`;
        if (owners.has(id))
          throw new Error(`duplicate catalog reference ${id}`);
        owners.set(id, scope);
        return catalog;
      }),
  );
  const links = Object.entries(usageIndex(sources)).flatMap(([target, rows]) =>
    rows.map((row) => [row.reference, target]),
  );
  for (const source of sources)
    for (const target of referenceFields(source))
      links.push([`${source.identity}:${source.revision}`, target]);
  const edges = [];
  const unresolved = [];
  const invalid = [];
  for (const key of new Set(links.map((link) => JSON.stringify(link)))) {
    const [source, target] = JSON.parse(key);
    const from = owners.get(source);
    const to = owners.get(target);
    if (!to) {
      unresolved.push({ source, target, from });
      continue;
    }
    const edge = { source, target, from, to };
    edges.push(edge);
    if (
      (from === "L0/kernel" && to !== from) ||
      (from === "L1/kernel" && !["L0/kernel", from].includes(to)) ||
      (from.startsWith("L2/") && to.startsWith("L2/") && to !== from)
    )
      invalid.push(edge);
  }
  return { sources: sources.length, edges, unresolved, violations: invalid };
}

const capabilities = readJson(process.argv[2]);
const requirements = Object.fromEntries(
  [
    [software, "L2/software"],
    [generated, "L2/onboarding"],
  ].map(([dir, scope]) => {
    const requires = readJson(`${dir}/domain.json`).requires;
    return [scope, { requires, violations: negotiate(capabilities, requires) }];
  }),
);
console.log(
  JSON.stringify({
    web: webImports(),
    catalog: catalogReferences(),
    requirements,
    repository_web_guard: {
      imports: await violations(process.cwd()),
      engineering_vocabulary: await engineeringVocabulary(process.cwd()),
    },
  }),
);
