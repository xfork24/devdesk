// Derive the pilot from the real software-development Team Manager source closure.
// Intentional exclusions follow from the dependency closure: nothing supplies a Workflow.
import { mkdirSync, writeFileSync, copyFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readCatalog } from "../../../sdk/domain/lib/package.mjs";

const here = fileURLToPath(new URL(".", import.meta.url));
const root = path.resolve(here, "../../..");
const destination = path.resolve(process.argv[2]);
const software = path.join(root, "plugins/software-development");
const types = [
  "role",
  "spec",
  "standard",
  "skill",
  "workflow",
  "delivery_type",
  "capability",
  "agent",
  "tool",
];
const manifest = JSON.parse(
  await (
    await import("node:fs/promises")
  ).readFile(path.join(software, "catalog/manifest.json"), "utf8"),
);
const byRef = new Map(
  readCatalog(software, [
    ...new Set([...types, ...Object.keys(manifest.types)]),
  ]).sources.map((source) => [`${source.identity}:${source.revision}`, source]),
);
const selected = new Map();
function adopt(reference) {
  if (!reference.startsWith("software-development.") || selected.has(reference))
    return;
  const source = byRef.get(reference);
  if (!source || source.type === "workflow" || source.type === "standard")
    throw new Error(
      `Pilot closure must not require preset workflow or standard: ${reference}`,
    );
  selected.set(reference, source);
  for (const dependency of [
    source.role_ref,
    source.capability_ref,
    ...(source.skills ?? []),
    ...(source.spec_refs ?? []),
  ].filter(Boolean))
    adopt(dependency);
}
adopt("software-development.agent-gpt-6-2-sol-team-manager:11");

const id = "software-development";
const ns = `${id}.p5a.`;
function define(type, key, name, data, refs = {}) {
  const identity = ns + key;
  const source = {
    type,
    identity,
    revision: 1,
    scope: "global",
    name,
    ...refs,
    data,
  };
  selected.set(`${identity}:1`, source);
  return `${identity}:1`;
}
const evidence = {
  type: "object",
  required: ["candidate_ref", "tested_ref", "passed"],
  properties: {
    candidate_ref: { type: "string" },
    tested_ref: { type: "string" },
    passed: { type: "boolean" },
  },
  additionalProperties: false,
};
const verified = {
  type: "object",
  required: ["candidate_ref", "verified"],
  properties: { candidate_ref: { type: "string" }, verified: { const: true } },
  additionalProperties: false,
};
const wrapper = {
  type: "object",
  required: ["evidence"],
  properties: { evidence },
  additionalProperties: false,
};
const specification = define("spec", "spec", "Release evidence standard", {
  schema_version: 3,
  body: "Release readiness requires a passing test receipt for the exact candidate revision. A cached receipt is checked before reuse. An observed stale receipt stops that run; only a successor can refresh it. Preserve both runs and their receipts.",
  checks: [
    {
      key: "exact_revision",
      name: "Exact revision evidence",
      instructions:
        "Compare candidate_ref with tested_ref and require passing verification from the configured gate.",
    },
  ],
});
const operations = [
  [
    "read-evidence",
    "Read cached release evidence",
    { type: "object", additionalProperties: false },
    evidence,
  ],
  [
    "refresh-evidence",
    "Re-run the release check for the current candidate after stale evidence",
    wrapper,
    evidence,
  ],
  [
    "verify-evidence",
    "Verify evidence against the exact release candidate",
    wrapper,
    verified,
  ],
];
const handlers = {};
for (const [key, name, input_schema, output_schema] of operations) {
  const qualified_name = ns + key;
  handlers[qualified_name] = { input_schema, output_schema };
  define("tool", key, name, {
    qualified_name,
    implementation: "domain",
    handler: qualified_name,
    input_schema,
    output_schema,
  });
}
define(
  "delivery_type",
  "evidence",
  "Release test evidence",
  {
    format: "json",
    content_schema: evidence,
    producer: {
      kind: "platform",
      tools: [ns + "read-evidence", ns + "refresh-evidence"],
    },
  },
  { spec_refs: [specification] },
);
define(
  "delivery_type",
  "verified",
  "Release evidence acceptance",
  {
    format: "json",
    content_schema: verified,
    producer: { kind: "platform", tools: [ns + "verify-evidence"] },
  },
  { spec_refs: [specification] },
);

function write(file, value) {
  const out = path.join(destination, file);
  mkdirSync(path.dirname(out), { recursive: true });
  writeFileSync(out, JSON.stringify(value, null, 2) + "\n");
}
const catalogTypes = {};
for (const [reference, source] of selected) {
  const file = `${source.type}/${reference.replace(":", "-v")}.json`;
  (catalogTypes[source.type] ??= []).push(file);
  write(`catalog/${file}`, source);
}
write("catalog/manifest.json", {
  schema_version: 1,
  bundle_version: "software-development-p5a",
  types: catalogTypes,
  defaults: "defaults.json",
});
write("catalog/defaults.json", {
  orchestrator_role_ref: "software-development.role-team-manager:2",
  role_agent_bindings: {
    "software-development.role-team-manager:2":
      "software-development.agent-gpt-6-2-sol-team-manager:11",
  },
  model_ref: "builtin-model-gpt-6-2-sol-high:1",
  harness_ref: "builtin-harness-codex-managed:2",
  harness_permission_ref: "builtin-permission-harness-full-access:2",
});
write("domain.json", {
  id,
  version: "0.6.51-p5a",
  entity_types: "configurations/entity-types/p5a.json",
  runtime: { entry: "runtime/worker.mjs", handlers },
});
write("configurations/entity-types/p5a.json", {
  [ns + "release:1"]: {
    name: "Release evidence task",
    schema: {
      type: "object",
      required: ["title"],
      properties: { title: { type: "string" } },
      additionalProperties: false,
    },
  },
});
mkdirSync(path.join(destination, "runtime"), { recursive: true });
copyFileSync(
  path.join(here, "worker.mjs"),
  path.join(destination, "runtime/worker.mjs"),
);
