// The outer catalog pages read every enabled package and say where each entry comes from.
// Run: node --test tests/entrypoints/catalog_sources.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { readCatalogPages } from "../../web/src/sdk/catalog-pages.ts";
import {
  catalogRoute,
  createCatalogRequest,
} from "../../web/src/core/catalog-request.ts";
import {
  abbreviations,
  matchesSource,
  packageDefaults,
  sourceOf,
} from "../../web/src/kit/catalog-source.ts";
import { agentGroups } from "../../web/src/kit/agent-groups.ts";
import {
  sharedDestination,
  sharedDiscussionPage,
  sharedLink,
} from "../../web/src/sdk/shared-pages.ts";

const domains = [
  { id: "alpha", epoch: 3 },
  { id: "beta", epoch: 4 },
];
const row = (id) => ({ id, type: "role" });

/** A Host that answers each read from the records of the domain it names. */
function host(catalogs, { failures = {} } = {}) {
  const calls = [];
  const writes = [];
  const base = async (method, params = {}) => {
    calls.push({ method, params });
    const failure = failures[params.domain_id ?? ""]?.(params);
    if (failure) throw failure;
    const visible = catalogs[params.domain_id ?? ""] ?? [];
    if (method === "query.configuration_index") {
      const offset = params.offset ?? 0;
      return {
        records: visible.slice(offset, offset + 2),
        total: visible.length,
        index_version: `v-${params.domain_id ?? ""}`,
      };
    }
    if (method === "query.integrations")
      return {
        records: visible,
        total: visible.length,
        catalog_generation: 1,
        template_sources: Object.fromEntries(
          visible.map((r) => [r.id, { origin: params.domain_id ?? "none" }]),
        ),
      };
    if (method === "query.configuration_records") {
      // As the Host: one unknown revision fails the whole read.
      if (params.refs.some((id) => !visible.some((r) => r.id === id)))
        throw Object.assign(new Error("missing"), { code: "not_found" });
      return {
        records: params.refs.map((id) => ({ id, data: { from: params.domain_id ?? "" } })),
      };
    }
    writes.push({ method, params });
    return { id: params.created ?? "made:1" };
  };
  return { base, calls, writes };
}

const make = (fake, options = {}) =>
  createCatalogRequest({
    base: fake.base,
    domains: () => domains,
    readPages: readCatalogPages,
    ...options,
  });

const catalogs = {
  "": [row("builtin-core:1"), row("custom-global:1")],
  alpha: [
    row("builtin-core:1"),
    row("custom-global:1"),
    row("alpha.role:1"),
    row("custom-alpha:1"),
    row("engineering-tool-x:1"),
  ],
  beta: [row("custom-global:1"), row("beta.role:1")],
};
const ids = (result) => result.records.map((r) => r.id);

test("an index without a project merges every package once, following each read's pages", async () => {
  const fake = host(catalogs);
  const { request } = make(fake);
  const result = await request("query.configuration_index", { kind: "role" });
  assert.deepEqual(ids(result), [
    "builtin-core:1",
    "custom-global:1",
    "alpha.role:1",
    "custom-alpha:1",
    "engineering-tool-x:1",
    "beta.role:1",
  ]);
  assert.equal(result.total, 6);
  const scopes = new Set(
    fake.calls.map((c) => `${c.params.domain_id}@${c.params.domain_epoch}`),
  );
  assert.deepEqual(
    [...scopes].sort(),
    ["alpha@3", "beta@4", "undefined@undefined"],
  );
  // The second page of a read carries the version of its first.
  const second = fake.calls.find(
    (c) => c.params.domain_id === "alpha" && c.params.offset === 2,
  );
  assert.equal(second.params.index_version, "v-alpha");
});

test("ownership comes from the identity or from the only read that lists a record", async () => {
  const { request, ownerOf } = make(host(catalogs));
  await request("query.configuration_index", {});
  assert.equal(ownerOf("alpha.role:1"), "alpha");
  assert.equal(ownerOf("beta.role:9"), "beta");
  assert.equal(ownerOf("custom-alpha:1"), "alpha");
  assert.equal(ownerOf("custom-global:1"), undefined);
  assert.equal(ownerOf("builtin-core:1"), undefined);
  assert.equal(ownerOf("engineering-tool-x:1"), undefined);
});

test("a failing package leaves the others listed and is reported", async () => {
  const failures = [];
  const fake = host(catalogs, {
    failures: { beta: () => new Error("offline") },
  });
  const { request } = make(fake, { onFailures: (f) => failures.push(...f) });
  const result = await request("query.configuration_index", {});
  assert.ok(ids(result).includes("alpha.role:1"));
  assert.ok(!ids(result).includes("beta.role:1"));
  assert.deepEqual(
    failures.map((f) => f.domain),
    ["beta"],
  );
});

test("a stale package epoch is read again after the directory is refreshed", async () => {
  let epoch = 3;
  const fake = host(catalogs, {
    failures: {
      alpha: (params) =>
        params.domain_epoch === 3
          ? Object.assign(new Error("stale"), { code: "domain_epoch_conflict" })
          : undefined,
    },
  });
  const { request } = make(fake, {
    domains: () => [{ id: "alpha", epoch }, domains[1]],
    refreshDomains: async () => {
      epoch = 7;
    },
  });
  const result = await request("query.configuration_index", {});
  assert.ok(ids(result).includes("alpha.role:1"));
});

test("integrations merge with their origins", async () => {
  const { request } = make(host(catalogs));
  const result = await request("query.integrations", { offset: 0, limit: 100 });
  assert.equal(result.total, 6);
  assert.equal(result.template_sources["alpha.role:1"].origin, "alpha");
});

test("records are read from the package that holds them", async () => {
  const fake = host(catalogs);
  const { request } = make(fake);
  await request("query.configuration_index", {});
  const result = await request("query.configuration_records", {
    refs: ["beta.role:1", "custom-global:1", "custom-alpha:1"],
  });
  assert.deepEqual(
    result.records.map((r) => [r.id, r.data.from]),
    [
      ["beta.role:1", "beta"],
      ["custom-global:1", ""],
      ["custom-alpha:1", "alpha"],
    ],
  );
});

test("a record no list has shown yet is looked for in every package", async () => {
  // A reloaded page asks for the linked entry before its lists have arrived.
  const fake = host(catalogs);
  const { request, ownerOf } = make(fake);
  const result = await request("query.configuration_records", {
    refs: ["custom-global:1", "custom-alpha:1", "beta.role:1", "engineering-tool-x:1"],
  });
  assert.deepEqual(
    result.records.map(({ id, data }) => [id, data.from]),
    [
      ["custom-global:1", ""],
      ["custom-alpha:1", "alpha"],
      ["beta.role:1", "beta"],
      // A platform entry only a package lists.
      ["engineering-tool-x:1", "alpha"],
    ],
  );
  assert.equal(ownerOf("custom-alpha:1"), "alpha");
  // Later reads go straight to the package.
  fake.calls.length = 0;
  await request("query.configuration_records", { refs: ["custom-alpha:1"] });
  assert.deepEqual(fake.calls.map(({ params }) => params.domain_id), ["alpha"]);
});

test("a record is missing only when every package answered so", async () => {
  await assert.rejects(
    make(host(catalogs)).request("query.configuration_records", { refs: ["custom-gone:1"] }),
    { code: "not_found" },
  );
  // A package that could not be read may hold it: "missing" would drop an unsaved draft.
  const down = host(catalogs, { failures: { beta: () => new Error("beta offline") } });
  await assert.rejects(
    make(down).request("query.configuration_records", { refs: ["custom-gone:1"] }),
    /beta offline/,
  );
  // An entry another package does hold is still found.
  const found = await make(down).request("query.configuration_records", {
    refs: ["custom-alpha:1"],
  });
  assert.equal(found.records[0].data.from, "alpha");
});

test("a write goes to the package of what it names", async () => {
  const fake = host(catalogs);
  const { request, ownerOf } = make(fake);
  await request("query.configuration_index", {});
  const domainOf = () => fake.writes.at(-1).params.domain_id;

  await request("role.revise", { target: "alpha.role:1", payload: {} });
  assert.equal(domainOf(), "alpha");
  await request("agent.create", {
    created: "custom-agent:1",
    payload: { role_ref: "beta.role:1", name: "alpha.not-a-reference" },
  });
  assert.equal(domainOf(), "beta");
  // The created record stays with the package it was made from.
  assert.equal(ownerOf("custom-agent:1"), "beta");
  await request("role.create", { payload: { name: "Mine", data: {} } });
  assert.equal(domainOf(), undefined);
  // A platform tool only some packages provide follows the package the write is about.
  await request("capability.create", {
    payload: { role_refs: ["alpha.role:1"], tools: ["engineering-tool-x:1"] },
  });
  assert.equal(domainOf(), "alpha");
  await request("capability.create", {
    payload: { tools: ["engineering-tool-x:1"] },
  });
  assert.equal(domainOf(), "alpha");
});

test("a definition over two packages is refused before it is sent", async () => {
  const fake = host(catalogs);
  const { request } = make(fake);
  await assert.rejects(
    request("capability.create", {
      payload: { role_refs: ["alpha.role:1", "beta.role:1"] },
    }),
    { code: "cross_domain_reference" },
  );
  assert.equal(fake.writes.length, 0);
});

test("a write is not repeated after a stale epoch", async () => {
  let refreshed = 0;
  const fake = host(catalogs, {
    failures: {
      alpha: () =>
        Object.assign(new Error("stale"), { code: "domain_epoch_conflict" }),
    },
  });
  const { request } = make(fake, { refreshDomains: async () => refreshed++ });
  await assert.rejects(
    request("role.revise", { target: "alpha.role:1", payload: {} }),
    { code: "domain_epoch_conflict" },
  );
  assert.equal(fake.calls.length, 1);
  assert.equal(refreshed, 0);
});

test("a selected project sends everything to its package without merging", async () => {
  const fake = host(catalogs);
  const { request } = make(fake, { project: { id: "p1", domain: "beta" } });
  await request("query.configuration_index", { project_id: "p1" });
  await request("role.revise", { project_id: "p1", target: "custom-global:1" });
  assert.deepEqual(
    fake.calls.map((c) => c.params.domain_id),
    ["beta", "beta"],
  );
});

const packages = [
  { id: "domain-onboarding", title: "领域接入" },
  { id: "software-development", title: "软件开发" },
];

test("package labels are initials, lengthened only when two packages collide", () => {
  assert.deepEqual(
    abbreviations([
      "domain-onboarding",
      "software-development",
      "pile-driving-report",
      "inventory",
    ]),
    {
      "domain-onboarding": "DO",
      "software-development": "SD",
      "pile-driving-report": "PDR",
      inventory: "IN",
    },
  );
  assert.deepEqual(
    abbreviations(["domain-onboarding", "data-operations", "software-development"]),
    {
      "domain-onboarding": "DON",
      "data-operations": "DOP",
      "software-development": "SD",
    },
  );
  assert.deepEqual(abbreviations(["data-op", "data-ops"]), {
    "data-op": "DOP",
    "data-ops": "DOPS",
  });
});

test("every entry says whether a package, the platform or a person made it", () => {
  const owners = { "c-1:1": "domain-onboarding" };
  const context = {
    packages,
    ownerOf: (id) => owners[id],
    projectTitle: (id) => ({ p1: "arch-utilities" })[id],
  };
  const tag = (record) => sourceOf(record, context);
  assert.deepEqual(
    tag({ id: "domain-onboarding.role.architect:1", scope: "global" }),
    {
      key: "domain-onboarding",
      label: "DO",
      title: "领域接入（domain-onboarding）",
    },
  );
  // A revised package definition keeps its package, however it is addressed.
  assert.equal(
    tag({
      id: "3f0c:2",
      definition_id: "software-development.role-tester",
    }).label,
    "SD",
  );
  assert.equal(tag({ id: "builtin-model-glm-5-3:1" }).label, "Core");
  assert.equal(tag({ id: "engineering-tool-tests-run:3" }).label, "Core");
  assert.deepEqual(tag({ id: "9a1e:1", scope: "global" }), {
    key: "custom",
    label: "Custom",
    title: "自建",
  });
  assert.deepEqual(tag({ id: "c-1:1", scope: "global" }), {
    key: "custom",
    label: "Custom",
    title: "自建 · 依赖 领域接入",
    depends: "domain-onboarding",
  });
  assert.equal(
    tag({ id: "7b2d:1", scope: "project:p1" }).title,
    "项目私有 · arch-utilities",
  );
});

test("filtering by a package keeps the custom entries that depend on it", () => {
  const custom = { key: "custom", depends: "domain-onboarding" };
  const own = { key: "domain-onboarding" };
  const core = { key: "core" };
  const kept = (filter) =>
    [own, custom, core].filter((tag) => matchesSource(tag, filter));
  assert.deepEqual(kept(""), [own, custom, core]);
  assert.deepEqual(kept("domain-onboarding"), [own, custom]);
  assert.deepEqual(kept("custom"), [custom]);
  assert.deepEqual(kept("core"), [core]);
});

const record = (type, id, name, extra = {}) => ({
  type,
  id,
  definition_id: id.replace(/:\d+$/, ""),
  name,
  version: Number(id.split(":").at(-1)),
  ...extra,
});
const capability = (id, harness, model) =>
  record("capability", id, id, { harness_ref: harness, model_ref: model });
const agent = (id, name, role, cap) =>
  record("agent", id, name, { role_ref: role, capability_ref: cap });

test("agents group by role and are named by their harness and model", () => {
  const records = [
    record("harness", "builtin-harness-pi:2", "Pi Harness", {
      data: { provider: "pi" },
    }),
    record("harness", "builtin-harness-dsh:3", "DeepSeek Harness", {
      data: { provider: "dsh" },
    }),
    record("model", "builtin-model-glm:1", "GLM 5.3"),
    record("model", "builtin-model-pro:1", "DeepSeek Pro"),
    record("role", "alpha.role-arch:1", "Architect"),
    record("role", "beta.role-arch:2", "Architect"),
    capability("cap-a:4", "builtin-harness-pi:2", "builtin-model-glm:1"),
    capability("cap-b:4", "builtin-harness-dsh:3", "builtin-model-pro:1"),
    agent("a1:1", "Architect · Pi · GLM 5.3", "alpha.role-arch:1", "cap-a:4"),
    // Pins an older revision of its capability.
    agent("a2:1", "Architect · DSH · DeepSeek Pro", "alpha.role-arch:1", "cap-b:2"),
    agent("a3:1", "Mine", "alpha.role-arch:1", "cap-a:4"),
    agent("a4:1", "Architect · Pi · GLM 5.3", "beta.role-arch:2", "cap-a:4"),
    agent("a5:1", "Orphan", "gone.role:1", "cap-a:4"),
  ];
  const groups = agentGroups(records);
  assert.deepEqual(
    groups.map((group) => [group.key, group.name, group.agents.length]),
    [
      ["alpha.role-arch", "Architect", 3],
      ["beta.role-arch", "Architect", 1],
      ["", "未关联角色", 1],
    ],
  );
  assert.equal(groups[0].role.id, "alpha.role-arch:1");
  assert.deepEqual(
    groups[0].agents.map((entry) => [entry.record.id, entry.label]),
    [
      ["a2:1", "DSH · DeepSeek Pro"],
      // Two agents share a combination, and one has its own name.
      ["a1:1", "Pi · GLM 5.3 · Architect · Pi · GLM 5.3"],
      ["a3:1", "Pi · GLM 5.3 · Mine"],
    ],
  );
  assert.equal(groups[1].agents[0].label, "Pi · GLM 5.3");
  assert.equal(groups[2].agents[0].label, "Orphan");
});

test("a package page's moved tabs lead to the shared pages with their object and project", () => {
  assert.deepEqual(
    sharedDestination(
      { tab: "actors", config_tab: "agent", config_object: "a:1", root: "r" },
      "p1",
    ),
    {
      view: "core",
      params: {
        tab: "actors",
        config_tab: "agent",
        config_object: "a:1",
        catalog_project: "p1",
      },
    },
  );
  assert.deepEqual(sharedDestination({ tab: "definitions" }), {
    view: "core",
    params: { tab: "actors" },
  });
  assert.deepEqual(sharedDestination({ tab: "components", tool_ref: "t:1" }), {
    view: "core",
    params: { tab: "components", tool_ref: "t:1" },
  });
  assert.deepEqual(sharedDestination({ tab: "history" }, "p1"), {
    view: "history",
    params: { history_project: "p1" },
  });
  // An older link to the global history keeps showing the global one.
  assert.deepEqual(
    sharedDestination({ tab: "history", history_scope: "global" }, "p1"),
    { view: "history", params: {} },
  );
  for (const tab of ["execution", "discussion", "settings", undefined])
    assert.equal(sharedDestination({ tab }, "p1"), undefined, tab);
});

/** A Host whose drafts are listed by every read, and whose projects and usages by package. */
function sharedHost() {
  const writes = [];
  const drafts = { "draft-1": { document: { steps: [{ agent: "alpha.agent:1" }] } } };
  const projects = { "": ["free"], alpha: ["a1"], beta: ["b1"] };
  const users = { "": ["core-user:1"], alpha: ["alpha.cap:1"], beta: ["beta.cap:1", "core-user:1"] };
  const base = async (method, params = {}) => {
    const domain = params.domain_id ?? "";
    if (method === "query.configuration_index") {
      const records = [row("draft-1"), row("custom-global:1")];
      return { records, total: records.length, index_version: "v" };
    }
    if (method === "query.configuration_records")
      return {
        records: params.refs.map((id) => ({ id, refs: {}, data: drafts[id] ?? {} })),
      };
    if (method === "query.project_directory")
      return {
        projects: projects[domain].map((id) => ({ id })),
        total_projects: projects[domain].length,
      };
    if (method === "query.configuration_usage")
      return {
        id: params.id,
        users: users[domain].map((reference) => ({ reference, path: "/p" })),
        total: users[domain].length,
        index_version: `u-${domain}`,
      };
    writes.push({ method, params });
    return { id: params.target ?? "new-draft" };
  };
  return { base, writes, calls: [] };
}

test("a draft is published in the package its document names", async () => {
  const fake = sharedHost();
  const { request } = make(fake);
  await request("query.configuration_index", {});
  await request("query.configuration_records", { refs: ["draft-1"] });
  await request("workflow.publish", { target: "draft-1", payload: {} });
  assert.equal(fake.writes.at(-1).params.domain_id, "alpha");
  // A draft saved by this page is published where its saved document belongs.
  await request("workflow.draft.update", {
    target: "draft-2",
    payload: { document: { steps: [{ agent: "beta.agent:1" }] } },
  });
  await request("workflow.publish", { target: "draft-2", payload: {} });
  assert.equal(fake.writes.at(-1).params.domain_id, "beta");
});

test("a definition rebound to another package follows what it now names", async () => {
  const fake = sharedHost();
  const { request } = make(fake);
  await request("query.configuration_records", { refs: ["draft-1"] });
  await request("workflow.draft.update", {
    target: "draft-1",
    payload: { document: { steps: [{ agent: "beta.agent:1" }] } },
  });
  assert.equal(fake.writes.at(-1).params.domain_id, "beta");
  // A package's own definition still cannot name another package.
  await assert.rejects(
    request("agent.revise", {
      target: "alpha.agent:1",
      payload: { role_ref: "beta.role:1" },
    }),
    { code: "cross_domain_reference" },
  );
});

test("the project list of a shared page holds every package's projects", async () => {
  const { request } = make(sharedHost());
  const page = await request("query.project_directory", {
    project_offset: 0,
    limit: 100,
  });
  assert.deepEqual(
    page.projects.map((p) => p.id),
    ["free", "a1", "b1"],
  );
  assert.equal(page.total_projects, 3);
});

test("who uses a shared entry is read from every package", async () => {
  const { request } = make(sharedHost());
  const usage = await request("query.configuration_usage", {
    id: "builtin-model:1",
    limit: 100,
  });
  assert.deepEqual(
    usage.users.map((u) => u.reference),
    ["core-user:1", "alpha.cap:1", "beta.cap:1"],
  );
  assert.equal(usage.total, 3);
});

/** A Host where each scope answers a usage query with its users or an error code. */
function usageHost(scopes) {
  const base = async (_method, params = {}) => {
    const answer = scopes[params.domain_id ?? ""];
    if (typeof answer === "string")
      throw Object.assign(new Error(answer), { code: answer });
    return {
      id: params.id,
      users: answer.map((reference) => ({ reference, path: "/p" })),
      total: answer.length,
      index_version: "u",
    };
  };
  return { base, calls: [] };
}

const usageOf = (scopes) =>
  make(usageHost(scopes)).request("query.configuration_usage", {
    id: "builtin-agent:3",
  });

test("a source without that revision has no users of it", async () => {
  const inPackage = await usageOf({
    "": ["core-user:1"],
    alpha: "not_found",
    beta: ["beta.cap:1"],
  });
  assert.deepEqual(
    inPackage.users.map((u) => u.reference),
    ["core-user:1", "beta.cap:1"],
  );
  assert.equal(inPackage.total, 2);
  // A revision that only packages hold is unknown to the platform.
  const onPlatform = await usageOf({
    "": "not_found",
    alpha: ["alpha.cap:1"],
    beta: "not_found",
  });
  assert.equal(onPlatform.id, "builtin-agent:3");
  assert.deepEqual(
    onPlatform.users.map((u) => u.reference),
    ["alpha.cap:1"],
  );
});

test("usage of a revision no source holds, or behind a failed read, is an error", async () => {
  await assert.rejects(
    usageOf({ "": "not_found", alpha: "not_found", beta: "not_found" }),
    { code: "not_found" },
  );
  await assert.rejects(
    usageOf({ "": ["core-user:1"], alpha: "storage", beta: [] }),
    { code: "storage" },
  );
});

test("a reference link stays on the shared pages with its project", () => {
  const changes = catalogRoute(
    "?view=core&tab=actors&config_tab=capability&config_object=c%3A1&project_id=p1",
  );
  assert.equal(changes.tab, "actors");
  assert.equal(changes.config_object, "c:1");
  assert.equal(changes.catalog_project, "p1");
  assert.equal(changes.workflow_id, null);
  assert.equal(changes.source, null);
  assert.ok(!("view" in changes) && !("project_id" in changes));
  assert.equal(catalogRoute("?view=operations&tab=settings"), undefined);
});

test("a platform capability is Core whatever its identifier looks like", () => {
  const context = { packages, ownerOf: () => undefined };
  assert.equal(
    sourceOf({ id: "engineering.git/1", platform: true }, context).label,
    "Core",
  );
});

test("a package that failed one list stays reported until that list reads it", async () => {
  let broken = true;
  const reported = [];
  const fake = host(catalogs, {
    failures: {
      beta: () => (broken ? new Error("offline") : undefined),
    },
  });
  const { request } = make(fake, {
    onFailures: (failed) => reported.push(failed.map((f) => f.domain)),
  });
  await request("query.configuration_index", {});
  broken = false;
  // Another list succeeding says nothing about the index that failed.
  await request("query.integrations", { offset: 0, limit: 100 });
  assert.deepEqual(reported.at(-1), ["beta"]);
  await request("query.configuration_index", {});
  assert.deepEqual(reported.at(-1), []);
});

test("an older link that names no view opens the shared page it means", () => {
  const link = (query) => sharedLink(new URLSearchParams(query));
  assert.deepEqual(link("tab=components&config_tab=http&project_id=p1"), {
    view: "core",
    params: { tab: "components", config_tab: "http", catalog_project: "p1" },
  });
  assert.equal(link("tab=actors&view=core"), undefined);
  assert.equal(link("tab=actors&domain=alpha"), undefined);
  assert.equal(link("tab=settings"), undefined);
});

test("a session located inside the shared discussion keeps it shared", () => {
  const page = (held, params) => sharedDiscussionPage(held, params, "alpha.home");
  assert.equal(page(undefined, { tab: "discussion" }), "alpha.home");
  assert.equal(page("alpha.home", { tab: "discussion", session_id: "s" }), "alpha.home");
  // Opened on one session from elsewhere, it belongs to the package.
  assert.equal(page(undefined, { tab: "discussion", session_id: "s" }), undefined);
  assert.equal(page("beta.home", { tab: "discussion", session_id: "s" }), undefined);
  assert.equal(page("alpha.home", { tab: "execution" }), undefined);
  assert.equal(page("alpha.home", { tab: "discussion", root: "r" }), undefined);
});

test("a shared workflow page knows every package's entry and limits", async () => {
  const base = async (method, params = {}) => ({
    view: method,
    workflow_ref: `${params.domain_id ?? "platform"}.entry:1`,
    authoring: { from: params.domain_id ?? "platform" },
  });
  const { request } = make({ base });
  const defaults = await request("query.configuration_defaults", {
    view: "selection",
  });
  assert.equal(defaults.workflow_ref, "platform.entry:1");
  assert.deepEqual(packageDefaults(defaults, "beta"), {
    entries: ["platform.entry:1", "alpha.entry:1", "beta.entry:1"],
    authoring: { from: "beta" },
  });
  assert.deepEqual(packageDefaults(defaults, undefined).authoring, {
    from: "platform",
  });
  // A package page reads one package's defaults and keeps them as they are.
  assert.deepEqual(packageDefaults({ workflow_ref: "a:1" }, "alpha"), {
    entries: ["a:1"],
    authoring: undefined,
  });
});
