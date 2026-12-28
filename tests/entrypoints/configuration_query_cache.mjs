import { test } from "node:test";
import assert from "node:assert/strict";
import { QueryCache } from "../../web/src/sdk/query-cache.ts";
import { readCatalogPages } from "../../web/src/sdk/catalog-pages.ts";
const tick = () => new Promise((r) => setTimeout(r, 0));
test("catalog publication between pages restarts the read and returns one complete generation", async () => {
  let updated = false;
  const offsets = [];
  const records = await readCatalogPages(async (offset, version) => {
    offsets.push(offset);
    if (offset && !updated) {
      updated = true;
      throw Object.assign(new Error("publication"), { code: "catalog_changed" });
    }
    const current = updated ? "new" : "old";
    if (offset) assert.equal(version, current);
    return { records: [`${current}-${offset}`], total: 2, version: current };
  });
  assert.deepEqual(records, ["new-0", "new-1"]);
  assert.deepEqual(offsets, [0, 1, 0, 1]);
  await assert.rejects(readCatalogPages(async () => { throw Error("offline"); }), /offline/);
});
test("consumers coalesce; one abort leaves the other alive; last abort cancels transport", async () => {
  const cache = new QueryCache();
  let calls = 0,
    transport,
    finish;
  const load = (signal) => {
    calls++;
    transport = signal;
    return new Promise((r) => (finish = r));
  };
  const a = new AbortController(),
    b = new AbortController();
  const first = cache.read("k", load, a.signal);
  const second = cache.read("k", load, b.signal);
  await tick();
  a.abort();
  await assert.rejects(first, { name: "AbortError" });
  assert.equal(transport.aborted, false);
  finish({ n: 1 });
  assert.deepEqual(await second, { n: 1 });
  assert.equal(calls, 1);
  await cache.read("k", load);
  assert.equal(calls, 1);
  const c = new AbortController();
  const pending = cache.read("other", load, c.signal);
  await tick();
  c.abort();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(transport.aborted, true);
  finish({ n: 2 });
  await tick();
  assert.equal(cache.peek("other"), undefined);
});
test("failure retry, TTL, invalidation and byte/entry eviction", async () => {
  const cache = new QueryCache(2, 100);
  let calls = 0;
  await assert.rejects(
    cache.read("bad", async () => {
      throw Error("offline");
    }),
  );
  assert.equal(await cache.read("bad", async () => 42), 42);
  await cache.read("a", async () => ++calls, undefined, 1);
  await new Promise((r) => setTimeout(r, 5));
  await cache.read("a", async () => ++calls);
  assert.equal(calls, 2);
  await cache.read("b", async () => 3);
  assert.equal(cache.peek("bad"), undefined);
  await cache.read("large", async () => "x".repeat(200));
  assert.equal(cache.peek("large"), undefined);
  cache.clear();
  assert.equal(cache.peek("b"), undefined);
});
test("a cleared response cannot repopulate a new identity", async () => {
  const cache = new QueryCache();
  let finish;
  const pending = cache.read("same", () => new Promise((r) => (finish = r)));
  await tick();
  cache.clear();
  const next = cache.read("same", async () => "new");
  finish("old");
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(await next, "new");
  assert.equal(cache.peek("same"), "new");
});
test("bounded background catalogs survive a detached page without restarting discovery", async () => {
  const cache = new QueryCache(1, 100, true);
  let finish,
    calls = 0,
    transport;
  const controller = new AbortController();
  const load = (signal) => {
    calls++;
    transport = signal;
    return new Promise((r) => (finish = r));
  };
  const first = cache.read("account", load, controller.signal);
  await tick();
  controller.abort();
  await assert.rejects(first, { name: "AbortError" });
  assert.equal(transport.aborted, false);
  await assert.rejects(cache.read("other-account", load), /繁忙/);
  const second = cache.read("account", load);
  finish({ models: ["one"] });
  assert.deepEqual(await second, { models: ["one"] });
  assert.equal(calls, 1);
});

// Exercise the browser-independent version protocol with Node's pinned TypeScript stripper.
const { readFileSync } = await import("node:fs");
const { stripTypeScriptTypes } = await import("node:module");
const clientSource = stripTypeScriptTypes(
  readFileSync(
    new URL("../../web/src/sdk/configuration-client.ts", import.meta.url),
    "utf8",
  ),
).replace(
  '"./query-cache"',
  JSON.stringify(
    new URL("../../web/src/sdk/query-cache.ts", import.meta.url).href,
  ),
);
const client = await import(
  "data:text/javascript," + encodeURIComponent(clientSource)
);
test("refreshing a provider keeps other providers' pending reads and cached models", async () => {
  client.invalidateModelCatalogs();
  let finishCodex;
  let dshCalls = 0;
  const request = (method) =>
    method === "codex.auth.models"
      ? new Promise((resolve) => (finishCodex = resolve))
      : Promise.resolve({ models: [{ model: `dsh-${++dshCalls}` }] });
  const codex = () =>
    client.readModelCatalog(request, "openai", undefined, "codex", undefined);
  const dsh = () =>
    client.readModelCatalog(
      request,
      "minimax-cn",
      undefined,
      "dsh",
      undefined,
      {
        fresh: true,
      },
    );
  const pending = codex();
  await dsh();
  finishCodex({ models: [{ model: "codex" }] });
  assert.equal((await pending).models[0].id, "codex");
  assert.equal((await dsh()).models[0].id, "dsh-2");
  assert.equal((await codex()).models[0].id, "codex");
});

test("configuration keys isolate projects/datasets/hosts and reject late older source clocks", async () => {
  const version = {
    host: "one",
    global: 10,
    project: 4,
    project_sources: "sources-4",
    source_epochs: { p: 4 },
  };
  client.observeConfigurationResponse(
    { data_root: "dataset-one", catalog_version: version },
    { project_id: "p" },
  );
  let calls = 0;
  const load = async () => ++calls;
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "p", kind: "role" },
      load,
    ),
    1,
  );
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { kind: "role", project_id: "p" },
      load,
    ),
    1,
  );
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "q", kind: "role" },
      load,
    ),
    2,
  );
  assert.equal(
    client.configurationResponseOutdated(
      { catalog_version: { ...version, global: 9 } },
      {},
    ),
    true,
  );
  assert.equal(
    client.configurationResponseOutdated(
      { catalog_version: { ...version, project: 3 } },
      { project_id: "p" },
    ),
    true,
  );
  assert.equal(
    client.configurationResponseOutdated(
      { catalog_version: { ...version, source_epochs: { p: 3 } } },
      {},
    ),
    true,
  );
  client.observeConfigurationVersion(
    {
      ...version,
      global: 11,
      project: 5,
      project_sources: "sources-5",
      source_epochs: { p: 5 },
    },
    "p",
  );
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "p", kind: "role" },
      load,
    ),
    3,
  );
  client.observeConfigurationVersion(version, "p");
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "p", kind: "role" },
      load,
    ),
    3,
  );
  client.observeConfigurationResponse(
    {
      data_root: "dataset-two",
      catalog_version: {
        host: "two",
        global: 1,
        project: 1,
        project_sources: "other",
        source_epochs: { p: 1 },
      },
    },
    { project_id: "p" },
  );
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "p", kind: "role" },
      load,
    ),
    4,
  );
  client.invalidateConfigurationQueries();
  assert.equal(
    await client.readConfiguration(
      "query.configuration_index",
      { project_id: "p", kind: "role" },
      load,
    ),
    5,
  );
  assert.equal(
    client.configurationMutation("configuration.change.apply"),
    true,
  );
  assert.equal(client.configurationMutation("model_provider.revise"), true);
  // A package command changes what the pages list; its queries do not.
  assert.equal(client.configurationMutation("domain.project.create"), true);
  assert.equal(client.configurationMutation("domain.project.remove"), true);
  assert.equal(client.configurationMutation("query.domain.entities"), false);
});
test("model TTL, failed-discovery backoff and account/runtime isolation cache metadata only", async () => {
  client.invalidateModelCatalogs();
  let calls = 0,
    fail = false,
    clock = 100000;
  const original = Date.now;
  Date.now = () => clock;
  const request = async () => {
    calls++;
    if (fail) throw Error("offline");
    return {
      models: [{ model: "private", unneeded: "drop" }],
      source: "fixture",
      unneeded: "drop",
    };
  };
  try {
    const first = await client.readModelCatalog(
      request,
      "openai",
      undefined,
      "account-a",
      "runtime-a",
    );
    assert.deepEqual(first.models, [
      {
        id: "private",
        displayName: undefined,
        context_window: undefined,
        max_output_tokens: undefined,
      },
    ]);
    assert.equal(first.unneeded, undefined);
    await client.readModelCatalog(
      request,
      "openai",
      undefined,
      "account-a",
      "runtime-a",
    );
    assert.equal(calls, 1);
    clock += 300001;
    await client.readModelCatalog(
      request,
      "openai",
      undefined,
      "account-a",
      "runtime-a",
    );
    assert.equal(calls, 2);
    await client.readModelCatalog(
      request,
      "openai",
      undefined,
      "account-b-runtime-b",
      "runtime-b",
    );
    assert.equal(calls, 3);
    client.invalidateModelCatalogs();
    fail = true;
    await assert.rejects(
      client.readModelCatalog(
        request,
        "openai",
        undefined,
        "account-b-runtime-b",
        "runtime-b",
      ),
      /offline/,
    );
    await assert.rejects(
      client.readModelCatalog(
        request,
        "openai",
        undefined,
        "account-b-runtime-b",
        "runtime-b",
      ),
      /offline/,
    );
    assert.equal(calls, 4);
    clock += 15001;
    fail = false;
    await client.readModelCatalog(
      request,
      "openai",
      undefined,
      "account-b-runtime-b",
      "runtime-b",
    );
    assert.equal(calls, 5);
  } finally {
    Date.now = original;
    client.invalidateModelCatalogs();
  }
});
test("read-only permission browsing and runtime status polls do not invalidate catalogs", () => {
  for (const method of [
    "permission.source.browse",
    "permission.binding.preflight",
    "configuration.change.preview",
    "skill.export",
  ])
    assert.equal(client.configurationMutation(method), false, method);
  assert.equal(client.modelMutation("runtime.preparation_status"), false);
  assert.equal(client.modelMutation("runtime.prepare"), true);
  assert.equal(client.configurationMutation("permission.source.select"), true);
});
test("bursts of committed versions retry reads within a bounded budget", async () => {
  client.invalidateConfigurationQueries();
  let attempts = 0;
  const result = await client.readConfiguration(
    "query.configuration_index",
    { kind: "role" },
    async () => {
      attempts++;
      if (attempts < 4) {
        client.invalidateConfigurationQueries();
        throw new DOMException("changed", "AbortError");
      }
      return "fresh";
    },
  );
  assert.equal(result, "fresh");
  assert.equal(attempts, 4);
});
test("project previews reuse exact inputs and invalidate on the next committed version", async () => {
  client.invalidateConfigurationQueries();
  let calls = 0;
  const load = async () => ({ preview_hash: String(++calls) });
  const params = {
    project_id: "p",
    standard_ref: "s:1",
    standard_overrides: [],
    view: "summary",
  };
  assert.deepEqual(
    await client.readConfiguration(
      "query.project_standard_preview",
      params,
      load,
    ),
    { preview_hash: "1" },
  );
  assert.deepEqual(
    await client.readConfiguration(
      "query.project_standard_preview",
      params,
      load,
    ),
    { preview_hash: "1" },
  );
  client.invalidateConfigurationQueries();
  assert.deepEqual(
    await client.readConfiguration(
      "query.project_standard_preview",
      params,
      load,
    ),
    { preview_hash: "2" },
  );
  assert.deepEqual(
    await client.readConfiguration(
      "query.project_standard_preview",
      { ...params, view: "full" },
      load,
    ),
    { preview_hash: "3" },
  );
});

test("domain storage paths do not replace the workspace dataset identity", () => {
  client.observeConfigurationResponse({ data_root: "workspace-dataset" }, {}, "query.ui_bootstrap");
  const session = client.getConfigurationSession();
  let changed = 0;
  const unsubscribe = client.subscribeConfigurationSession(() => changed++);
  try {
    client.observeConfigurationResponse({ data_root: "domain-storage" }, {}, "query.domain.storage");
    assert.equal(client.getConfigurationSession(), session);
    assert.equal(changed, 0);
    client.observeConfigurationResponse({ data_root: "next-dataset" }, {}, "query.ui_bootstrap");
    assert.notEqual(client.getConfigurationSession(), session);
    assert.equal(changed, 1);
  } finally { unsubscribe(); }
});

// The outer catalog pages read one domain at a time, and each domain has its own source clock.
const domainVersion = (host, global, sources) => ({
  host,
  global,
  project: 0,
  project_sources: sources,
  source_epochs: {},
});
const observeDomain = (domain, version) =>
  client.observeConfigurationResponse(
    { catalog_version: version },
    domain ? { domain_id: domain } : {},
  );
function domainReader(prefix) {
  const calls = new Map();
  const read = (domain) =>
    client.readConfiguration(
      "query.configuration_index",
      { domain_id: domain, kind: `${prefix}` },
      async () => {
        calls.set(domain, (calls.get(domain) ?? 0) + 1);
        return calls.get(domain);
      },
    );
  return { calls, read };
}

test("domains with different source clocks keep their own cached reads", async () => {
  const observe = () => {
    observeDomain("", domainVersion("domains-1", 1, "all"));
    observeDomain("alpha", domainVersion("domains-1", 1, "alpha-1"));
    observeDomain("beta", domainVersion("domains-1", 1, "beta-1"));
  };
  observe();
  const { calls, read } = domainReader("kept");
  await read("alpha");
  await read("beta");
  observe();
  await read("alpha");
  await read("beta");
  assert.deepEqual([calls.get("alpha"), calls.get("beta")], [1, 1]);
});

test("a change in one domain's sources leaves the other domains cached", async () => {
  observeDomain("", domainVersion("domains-2", 1, "all"));
  observeDomain("alpha", domainVersion("domains-2", 1, "alpha-1"));
  observeDomain("beta", domainVersion("domains-2", 1, "beta-1"));
  const { calls, read } = domainReader("changed");
  await read("alpha");
  await read("beta");
  let notified = 0;
  const unsubscribe = client.subscribeConfigurationQueries(() => notified++);
  observeDomain("alpha", domainVersion("domains-2", 1, "alpha-2"));
  unsubscribe();
  await read("alpha");
  await read("beta");
  assert.deepEqual([calls.get("alpha"), calls.get("beta")], [2, 1]);
  assert.equal(notified, 1);
});

test("the read that first shows a domain's source version is reused afterwards", async () => {
  observeDomain("", domainVersion("domains-5", 1, "all"));
  const { calls, read } = domainReader("first-seen");
  await read("alpha");
  // The answer to that read is what makes the version known.
  observeDomain("alpha", domainVersion("domains-5", 1, "alpha-1"));
  await read("alpha");
  assert.equal(calls.get("alpha"), 1);
  observeDomain("alpha", domainVersion("domains-5", 1, "alpha-2"));
  await read("alpha");
  assert.equal(calls.get("alpha"), 2);
});

test("the read that first shows a project's version is reused, an older late one is not kept", async () => {
  const at = (project) => ({ ...domainVersion("projects-1", 1, "all"), project });
  const observe = (project) =>
    client.observeConfigurationResponse({ catalog_version: at(project) }, { project_id: "p1" });
  observeDomain("", domainVersion("projects-1", 1, "all"));
  let calls = 0;
  const read = () =>
    client.readConfiguration("query.configuration_index", { project_id: "p1" }, async () => ++calls);
  await read();
  observe(4);
  await read();
  assert.equal(calls, 1);
  observe(5);
  await read();
  assert.equal(calls, 2);
  // The request layer reads again when an answer is older than what is already known.
  assert.equal(
    client.configurationResponseOutdated({ catalog_version: at(4) }, { project_id: "p1" }),
    true,
  );
});

test("a first read of another domain does not restart a read in flight", async () => {
  observeDomain("", domainVersion("domains-3", 1, "all"));
  observeDomain("alpha", domainVersion("domains-3", 1, "alpha-1"));
  const finishers = [];
  const pending = client.readConfiguration(
    "query.configuration_index",
    { domain_id: "alpha", kind: "flight" },
    () => new Promise((resolve) => finishers.push(resolve)),
  );
  await tick();
  observeDomain("beta", domainVersion("domains-3", 1, "beta-1"));
  await tick();
  // A restarted read would add a second loader; resolve every loader so it cannot hang.
  finishers.forEach((finish) => finish("done"));
  assert.equal(await pending, "done");
  assert.equal(finishers.length, 1);
});

test("global revisions and domain-less source changes still drop every domain", async () => {
  observeDomain("", domainVersion("domains-4", 1, "all-1"));
  observeDomain("alpha", domainVersion("domains-4", 1, "alpha-1"));
  const { calls, read } = domainReader("dropped");
  await read("alpha");
  observeDomain("alpha", domainVersion("domains-4", 2, "alpha-1"));
  await read("alpha");
  assert.equal(calls.get("alpha"), 2);
  client.observeConfigurationVersion(domainVersion("domains-4", 2, "all-2"));
  await read("alpha");
  assert.equal(calls.get("alpha"), 3);
});

test("a full foreground cache queues and coalesces readers until a slot opens", async () => {
  const cache = new QueryCache(1);
  let finish, loads = 0;
  const first = cache.read("full", () => new Promise((resolve) => { finish = resolve; }));
  const load = async () => ++loads;
  const a = new AbortController();
  const dropped = cache.read("b", load, a.signal);
  const second = cache.read("b", load);
  const duplicate = cache.read("b", load);
  const third = cache.read("c", load);
  await tick();
  assert.equal(loads, 0);
  a.abort();
  await assert.rejects(dropped, {name:"AbortError"});
  finish(0);
  assert.deepEqual(await Promise.all([first,second,duplicate,third]),[0,1,1,2]);
});

test("clear cancels queued work and an active rejection admits the next key", async () => {
  const cache = new QueryCache(1);
  const failed = cache.read("k", async () => {throw Error("offline");});
  const retry = cache.read("other", async () => 2);
  await assert.rejects(failed, /offline/);
  assert.equal(await retry,2);
  let finish, called=false;
  const held = cache.read("held", () => new Promise((resolve)=>{finish=resolve;}));
  const waiting = cache.read("old", async () => {called=true;});
  await tick();
  cache.clear();
  finish(0);
  await Promise.all([held,waiting].map((p)=>assert.rejects(p,{name:"AbortError"})));
  assert.equal(called,false);
});

test("empty responses release slots and a cancelled last waiter never starts", async () => {
  const cache = new QueryCache(1);
  const first = cache.read("empty", async () => undefined);
  const cancel = new AbortController();
  let called = false;
  const skipped = cache.read("cancelled", async () => { called = true; }, cancel.signal);
  const next = cache.read("new", async () => 1);
  cancel.abort();
  await assert.rejects(skipped, { name: "AbortError" });
  assert.deepEqual(await Promise.all([first, next]), [undefined, 1]);
  assert.equal(called, false);
});

test("service state projection accepts frozen terminal outcomes and denies unknown actions", async () => {
  const {serviceState} = await import("../../web/src/sdk/service-state.ts");
  for (const [status,outcome] of [["completed","success"],["failed","failure"],["cancelled","cancelled"]]) {
    assert.deepEqual(serviceState(status),{ known:true, finished:true, outcome, canCancel:false, canReply:false });
  }
  assert.equal(serviceState("waiting_interaction").canReply,true);
  assert.equal(serviceState("blocked").canCancel,true);
  assert.equal(serviceState("cancelling").canCancel,false);
  for (const status of [undefined, "future_state", "constructor", "__proto__"]) {
    assert.deepEqual(serviceState(status), {known:false,finished:false,outcome:null,canCancel:false,canReply:false});
  }
});

test("clear releases coalesced readers even if the transport ignores cancellation", async () => {
  const cache = new QueryCache(1);
  let queued = false;
  const ignoresAbort = () => new Promise(() => {});
  const a = cache.read("a", ignoresAbort);
  const b = cache.read("a", ignoresAbort);
  const c = cache.read("c", async () => { queued = true; });
  await tick();
  cache.clear();
  await Promise.all([a,b,c].map((read) => assert.rejects(read, {name:"AbortError"})));
  assert.equal(queued, false);
  assert.equal(await cache.read("a", async () => 42),42);
});

test("aborting before admission never starts cancelled work, including the next microtask", async () => {
  const cache = new QueryCache(1);
  const called = [];
  const controller = new AbortController();
  const aborted = cache.read("a", async () => called.push("old"), controller.signal);
  const live = cache.read("b", async () => called.push("new"));
  controller.abort();
  await assert.rejects(aborted, {name:"AbortError"});
  await live;
  assert.deepEqual(called, ["new"]);
});

test("an abort handler can start a replacement while the previous generation clears", async () => {
  const cache = new QueryCache(1);
  let next;
  const first = cache.read("same", (signal) => new Promise((resolve) => {
    signal.addEventListener("abort", () => {
      next = cache.read("same", async () => "replacement");
      resolve("stale");
    });
  }));
  await tick();
  cache.clear();
  await assert.rejects(first, { name: "AbortError" });
  assert.equal(await next, "replacement");
  assert.equal(cache.peek("same"), "replacement");
});
