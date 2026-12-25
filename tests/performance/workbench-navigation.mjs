// Navigation latency of the current workbench: Web Core sidebar in the main document,
// domain pages in a sandboxed iframe. Timing follows the 2026-12-07 contract:
// `first` is action -> target visible + 2 frames; `loaded` is no pending RPC, 75 ms of
// quiet and 2 more frames. Run it through workbench_fixture.py --browser.
// `locator.waitFor` retries after 0, 20, 50, 100, 100 and then every 500 ms, so visibility
// is polled here instead. `legacy_first` / `legacy_loaded` keep the waitFor timing only
// to compare with the 2026-12-07 numbers, which were taken that way.
// Cold samples also carry `timeline`: when each request of the load started and ended,
// in ms after the navigation began, so the critical path can be read from the order.
import {
  appendFileSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { performance } from "node:perf_hooks";
import { chromium } from "../../web/node_modules/playwright-core/index.mjs";
import { sessionBody } from "../support/host-session.mjs";

const [origin, output, project, feature, otherProject, fixture] =
  process.argv.slice(2);
if (![origin, output, project, feature, otherProject, fixture].every(Boolean))
  throw new Error(
    "Usage: workbench-navigation.mjs ORIGIN OUTPUT PROJECT FEATURE OTHER_PROJECT FIXTURE_JSON",
  );
// The finished workflow of the fixture: its materials, execution records and experience.
const finished = JSON.parse(readFileSync(fixture, "utf8")).finished;

// With DEVDESK_CONCURRENT_BROWSERS set, only the concurrent tab switching is measured.
const concurrentBrowsers = Number(process.env.DEVDESK_CONCURRENT_BROWSERS || 0);
const concurrentSeconds = Number(process.env.DEVDESK_CONCURRENT_SECONDS || 60);
const warmRounds = concurrentBrowsers
  ? 0
  : Number(process.env.DEVDESK_BROWSER_SAMPLES || 10);
const coldRounds = concurrentBrowsers
  ? 0
  : Number(process.env.DEVDESK_COLD_SAMPLES || 5);
const timeout = 15_000;
const viewport = { width: 1440, height: 1000 };
// Pages the software-development package keeps, shown in its sandboxed iframe.
const DOMAIN_PAGES = ["功能开发", "执行与交付", "项目设置"];
// Workbench sidebar buttons that open a Web Core page: [sample name, button and heading].
// The first five keep their 2026-12-23 sample names. The last three were package pages then.
const CORE_PAGES = [
  ["工作与待办", "工作与待办"],
  ["领域管理", "领域管理"],
  ["全局基础组件", "基础组件"],
  ["全局历史记录", "历史记录"],
  ["全局设置", "设置"],
  ["角色讨论", "角色讨论"],
  ["流程与规范", "流程与规范"],
  ["角色与代理", "角色与代理"],
];
// Top tabs by page. A page in DOMAIN_PAGES has them in its iframe, the others in Web Core.
const TOP_TABS = {
  执行与交付: ["团队主管", "工作流程", "材料", "执行记录"],
  流程与规范: ["Workflow", "Delivery", "Spec", "Standard"],
  角色与代理: ["Role", "Capability", "Agent"],
  基础组件: [
    "Model",
    "Harness",
    "Sandbox",
    "Permission",
    "MCP",
    "Skills",
    "Tools",
    "Harness Tools",
    "Internal Tools",
    // Extended Tools is left out: it needs the Host's Python SDK, which the fixture lacks.
  ],
};

mkdirSync(output, { recursive: true });
const browser = await chromium.launch({ channel: "chromium", headless: true });
const now = () => performance.now();
const rows = [];
/** The action each page is timing; concurrent pages must not share one. */
const traces = new Map();

function track(page) {
  const open = new Map();
  page.setDefaultTimeout(timeout);
  page.on("request", (request) => {
    const trace = traces.get(page);
    if (!trace || !request.url().endsWith("/rpc")) return;
    open.set(request, trace);
    trace.pending += 1;
    trace.rpc += 1;
    trace.lastActivity = now();
    const target = request.postDataJSON()?.params?.project_id;
    if (target) trace.projects.add(target);
  });
  const done = (request) => {
    const owner = open.get(request);
    if (!owner) return;
    open.delete(request);
    owner.pending -= 1;
    owner.lastActivity = now();
  };
  page.on("requestfinished", (request) => {
    // Its body is read once the page has settled: reading it during the load holds back
    // the frames the page opens next, by about 160 ms on a cold domain page.
    open.get(request)?.finished.push(request);
    done(request);
  });
  page.on("requestfailed", (request) => {
    const owner = open.get(request);
    const reason = request.failure()?.errorText;
    // A page cancels its own superseded reads; that is not a failed load.
    if (owner && reason !== "net::ERR_ABORTED")
      owner.checks.push(Promise.resolve(`rpc request failed: ${reason}`));
    done(request);
  });
}

/** The Host answers a failed call with HTTP 200 and a JSON-RPC error. */
async function rpcFailure(request) {
  const { method, params } = request.postDataJSON() ?? {};
  const response = await request.response();
  if (!response?.ok()) return `${method}: HTTP ${response?.status()}`;
  const body = await response.json().catch(() => null);
  // The shared pages ask every package who uses a record; one without it says not_found.
  if (
    method === "query.configuration_usage" &&
    params?.domain_id &&
    body?.error?.data?.code === "not_found"
  )
    return null;
  return body?.error
    ? `${method}: ${body.error.data?.code || body.error.message}`
    : null;
}

/** Why a settled page does not count as loaded, or null. */
async function unloaded(page, trace) {
  const failure = (
    await Promise.all([...trace.checks, ...trace.finished.map(rpcFailure)])
  ).find(Boolean);
  if (failure) return failure;
  if (trace.expected && !trace.projects.has(trace.expected))
    return "the target project was never read";
  for (const scope of [page, frameOf(page)]) {
    // The benchmark Host is unsigned, so macOS refuses it the Keychain.
    const shown = scope
      .locator('[role="alert"]:visible')
      .filter({ hasNotText: "无法访问 macOS 钥匙串" })
      .or(
        scope.getByText(/正在读取|正在连接|载入中/).filter({ visible: true }),
      );
    if (await shown.count().catch(() => 0))
      return `page shows: ${(await shown.first().innerText()).slice(0, 80)}`;
  }
  return null;
}

/**
 * Records the requests of one cold load. The returned function turns them into the
 * moments of that load, in ms after `origin` (epoch ms). A request a domain page makes
 * is the shell's fetch on its behalf, so it carries `domain_bridge`.
 */
async function recordTimeline(page) {
  // Inside a domain page's sandbox: when the shell's start message arrived.
  await page.addInitScript(() => {
    if (window === window.top) return;
    window.addEventListener("message", (event) => {
      if (event.data?.type === "devdesk-domain-init")
        window.__sandboxStart = performance.timeOrigin + performance.now();
    });
  });
  const requests = [];
  page.on("request", (request) => requests.push({ request, done: false }));
  page.on("requestfinished", (request) => {
    const entry = requests.find((item) => item.request === request);
    if (entry) entry.done = true;
  });
  const executedAt = (frame) =>
    frame.evaluate(() => {
      const [navigation] = performance.getEntriesByType("navigation");
      return {
        executed: performance.timeOrigin + navigation.domContentLoadedEventEnd,
        started: window.__sandboxStart ?? null,
      };
    });
  return async (origin, visible) => {
    const shell = await executedAt(page.mainFrame());
    const frame = page
      .frames()
      .find((item) => item.url().includes("/domain-sandbox/"));
    const sandbox = frame ? await executedAt(frame) : null;
    const round = (value) => Math.round(value * 10) / 10;
    const since = (value) => (value ? round(value - origin) : null);
    const rows = requests.map(({ request, done }) => {
      const url = new URL(request.url());
      const body = url.pathname === "/rpc" ? request.postDataJSON() : null;
      const timing = request.timing();
      // A worker's request carries no start time.
      const start =
        timing.startTime > 0 ? round(timing.startTime - origin) : null;
      return {
        path: url.pathname.replace(/[0-9a-f]{32,}/g, "*"),
        ...(body ? { method: body.method } : {}),
        ...(body?.params?.operation
          ? { operation: body.params.operation }
          : {}),
        ...(body?.domain_bridge ? { bridged: true } : {}),
        start,
        end:
          start !== null && done && timing.responseEnd >= 0
            ? round(start + timing.responseEnd)
            : null,
      };
    });
    rows.sort((a, b) => a.start - b.start);
    const assets = rows.filter((row) =>
      row.path.startsWith("/sandbox-assets/"),
    );
    const module = assets.find(
      (row) => row.path.includes("/domain/") && row.path.endsWith(".mjs"),
    );
    const last = (values) =>
      values.some((value) => value !== null)
        ? Math.max(...values.filter((value) => value !== null))
        : null;
    const business = rows.find((row) => row.bridged);
    return {
      navigation_start: 0,
      core_script_executed: since(shell.executed),
      sandbox_script_executed: since(sandbox?.executed),
      sandbox_start_message: since(sandbox?.started),
      domain_module_start: module?.start ?? null,
      domain_module_end: module?.end ?? null,
      // The entry module only re-exports; its code is in the chunks it imports.
      module_graph_end: last(
        assets.filter((row) => row.path.endsWith(".mjs")).map((row) => row.end),
      ),
      style_ready: last(
        assets.filter((row) => row.path.endsWith(".css")).map((row) => row.end),
      ),
      first_business_rpc: business?.start ?? null,
      last_rpc_end: last(
        rows.filter((row) => row.path === "/rpc").map((row) => row.end),
      ),
      target_visible: round(visible),
      requests: rows,
    };
  };
}

async function newPage() {
  const context = await browser.newContext({ viewport });
  const session = await context.request.post(origin + "/session", {
    data: await sessionBody(origin),
    headers: { "Content-Type": "application/json" },
  });
  if (!session.ok())
    throw new Error(`Host session was refused with status ${session.status()}`);
  const page = await context.newPage();
  track(page);
  return { context, page };
}

const painted = (page) =>
  page.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() => requestAnimationFrame(done)),
      ),
  );

async function settle(page, trace) {
  const start = now();
  let settled = false;
  do {
    await new Promise((done) => setTimeout(done, 20));
    settled = !trace.pending && now() - trace.lastActivity >= 75;
  } while (!settled && now() - start < timeout);
  await painted(page);
  return settled;
}

async function appear(target) {
  const until = now() + timeout;
  while (!(await target.isVisible().catch(() => false))) {
    if (now() > until) throw new Error(`Timeout waiting for ${target}`);
    await new Promise((done) => setTimeout(done, 8));
  }
}

const newTrace = (expected) => ({
  pending: 0,
  rpc: 0,
  checks: [],
  finished: [],
  projects: new Set(),
  expected,
  lastActivity: now(),
});

/** Run one action and wait for its target, without recording a sample. */
async function quietly(page, action, ready) {
  const trace = newTrace();
  traces.set(page, trace);
  await action();
  await appear(ready());
  await settle(page, trace);
  traces.delete(page);
}

async function timed(
  page,
  cohort,
  group,
  name,
  sample,
  action,
  ready,
  expected,
) {
  const timeline = cohort === "cold" ? await recordTimeline(page) : null;
  const started = now();
  const trace = newTrace(expected);
  traces.set(page, trace);
  let first = null,
    loaded = null,
    legacyFirst = null,
    legacyLoaded = null,
    visible = null,
    error = null;
  try {
    await action();
    const legacy = ready()
      .waitFor()
      .then(() => painted(page))
      .then(() => now() - started);
    legacy.catch(() => {});
    await appear(ready());
    visible = now() - started;
    await painted(page);
    first = now() - started;
    if (await settle(page, trace)) {
      loaded = now() - started;
      legacyFirst = await legacy;
      legacyLoaded = loaded;
      if (legacyFirst > loaded) {
        await settle(page, trace);
        legacyLoaded = now() - started;
      }
      error = await unloaded(page, trace);
    } else error = "unsettled";
  } catch (failure) {
    error = String(failure.message || failure)
      .split("\n")[0]
      .slice(0, 200);
  }
  traces.delete(page);
  const moments =
    timeline && visible !== null
      ? await timeline(performance.timeOrigin + started, visible)
      : null;
  const row = {
    cohort,
    group,
    name,
    sample,
    at: Math.round(performance.timeOrigin + started),
    first_ms: first,
    loaded_ms: loaded,
    legacy_first_ms: legacyFirst,
    legacy_loaded_ms: legacyLoaded,
    rpc: trace.rpc,
    error,
    ...(moments ? { timeline: moments } : {}),
  };
  rows.push(row);
  appendFileSync(output + "/samples.jsonl", JSON.stringify(row) + "\n");
  if (error) console.log("FAILED", cohort, group, name, sample, error);
}

const frameOf = (page) =>
  page.locator('iframe[src*="/domain-sandbox/"]').first().contentFrame();
// A Feature's execution has no sidebar entry. Its sample keeps the earlier name.
const sidebar = (page, name) =>
  name === "执行与交付"
    ? frameOf(page).getByRole("button", { name: "进入执行工作台", exact: true })
    : page
        .getByRole("navigation", { name: "软件开发导航" })
        .getByRole("button", { name, exact: true });
const coreButton = (page, label) =>
  page.getByRole("button", { name: label, exact: true }).first();
// A ready function returns the locator whose visibility ends the `first` timing.
const headingIn = (scope, name) =>
  scope.getByRole("heading", { name, exact: true }).first();
const domainReady = (page, name) => () => headingIn(frameOf(page), name);
const coreReady = (page, heading) => () => headingIn(page, heading);
const openDomain = (page, name) =>
  quietly(page, () => sidebar(page, name).click(), domainReady(page, name));
const openCore = (page, name) =>
  quietly(page, () => coreButton(page, name).click(), coreReady(page, name));
// `scope` is the document that holds the tabs: the page itself or the domain iframe.
const tabOf = (scope, name) => scope.getByRole("tab", { name, exact: true });
const selected = (scope, name) => () =>
  tabOf(scope, name).and(scope.locator('[aria-selected="true"]'));

function percentile(values, q) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted.length ? sorted[Math.ceil(q * sorted.length) - 1] : null;
}

function distribution(values) {
  const clean = values.filter((value) => value !== null);
  const round = (value) =>
    value === null ? null : Math.round(value * 10) / 10;
  return {
    count: clean.length,
    p50_ms: round(percentile(clean, 0.5)),
    p95_ms: round(percentile(clean, 0.95)),
    p99_ms: round(percentile(clean, 0.99)),
    max_ms: round(percentile(clean, 1)),
  };
}

function summarize() {
  const cases = new Map();
  for (const row of rows) {
    const key = [row.cohort, row.group, row.name].join(" | ");
    cases.set(key, [...(cases.get(key) || []), row]);
  }
  return Object.fromEntries(
    [...cases].map(([key, items]) => [
      key,
      {
        first: distribution(items.map((row) => row.first_ms)),
        loaded: distribution(items.map((row) => row.loaded_ms)),
        legacy_first: distribution(items.map((row) => row.legacy_first_ms)),
        legacy_loaded: distribution(items.map((row) => row.legacy_loaded_ms)),
        rpc_per_action: distribution(items.map((row) => row.rpc)).p50_ms,
        failures: items.filter((row) => row.error).length,
      },
    ]),
  );
}

/**
 * Interactions on the fixture's finished workflow. Each sample starts from a freshly
 * loaded page, so no sample reads what the one before it fetched. Every ready locator
 * names its target: the matching record, not only a settled page.
 */
async function finishedWork(page) {
  const { steps, experiences } = finished;
  const address = (params) =>
    origin +
    "/?" +
    new URLSearchParams({
      project_id: finished.project,
      view: "software-development.branches",
      ...params,
    });
  const execution = (detail, params = {}) =>
    address({
      tab: "execution",
      detail,
      feature_id: finished.feature,
      ...params,
    });
  const load = (url, ready) =>
    quietly(
      page,
      () => page.goto(url, { waitUntil: "domcontentloaded" }),
      ready,
    );
  const inFrame = (find) => () => find(frameOf(page));
  const entries = (scope) => scope.locator(".experience-entry");
  const total = (count) => (scope) =>
    scope.getByText(`${count} 条经验`, { exact: true });
  const roleSelect = (scope) => scope.getByLabel("讨论角色", { exact: true });
  const openExperience = async () => {
    await load(address({ tab: "discussion" }), inFrame(roleSelect));
    await quietly(
      page,
      () => roleSelect(frameOf(page)).selectOption(finished.role),
      inFrame((scope) => scope.getByText("角色经验", { exact: true })),
    );
    await quietly(
      page,
      () => frameOf(page).getByText("角色经验", { exact: true }).click(),
      inFrame(total(experiences)),
    );
  };
  const sample = async (name, prepare, action, ready, group = "常用操作") => {
    for (let index = 1; index <= warmRounds; index++) {
      await prepare();
      await timed(page, "warm", group, name, index, action, ready);
    }
  };

  // The project discussion is the one entry without the Feature, so it has to go.
  await sample(
    "角色经验筛选",
    openExperience,
    () =>
      frameOf(page)
        .getByRole("textbox", { name: "Feature 名称", exact: true })
        .fill(finished.feature_title),
    inFrame((scope) =>
      total(experiences - 1)(scope).and(
        scope.locator(
          `.experience-panel:not(:has(.experience-entry > strong:text-matches("^[^/]*$"))) p`,
        ),
      ),
    ),
  );
  // Entries are newest first, so the Feature's first one is the last step's turn.
  const snapshot = (scope) =>
    entries(scope).filter({ hasText: finished.feature_title }).first();
  await sample(
    "角色经验展开快照",
    openExperience,
    () =>
      snapshot(frameOf(page))
        .getByRole("button", { name: "展开摘要与快照", exact: true })
        .click(),
    inFrame((scope) =>
      snapshot(scope)
        .getByRole("region", { name: "快照摘要" })
        .getByText("BENCH_RESULT_summary", { exact: true }),
    ),
  );
  await sample(
    "打开 Agent 讨论",
    () =>
      load(
        execution("overview"),
        inFrame((scope) =>
          scope
            .getByRole("button", { name: "打开Agent讨论", exact: true })
            .first(),
        ),
      ),
    () =>
      frameOf(page)
        .getByRole("article", {
          name: `步骤 · ${steps.design.name}`,
          exact: true,
        })
        .getByRole("button", { name: "打开Agent讨论", exact: true })
        .click(),
    inFrame((scope) =>
      scope
        .getByRole("log", { name: "讨论记录" })
        .getByText("BENCH_RESULT_design")
        .first(),
    ),
  );
  const record = (step) => (scope) =>
    scope
      .getByRole("article", { name: "选中执行记录" })
      .getByText(`BENCH_RESULT_${step}`, { exact: true });
  // The directory starts with the role group of the records folded.
  const openRecords = async () => {
    await load(execution("records"), inFrame(record("requirements")));
    const folded = frameOf(page).locator(
      "details.wf-execution-role:not([open]) > summary",
    );
    while (await folded.count()) await folded.first().click();
  };
  await sample(
    "切换执行轮次",
    openRecords,
    () =>
      frameOf(page)
        .getByRole("navigation", { name: "执行轮次目录", exact: true })
        .getByRole("button", { name: steps.design.name })
        .click(),
    inFrame(record("design")),
  );
  const material = execution("documents", { output_id: steps.design.output });
  const materialReady = (target) => () =>
    frameOf(target)
      .locator(`[id="material-${steps.design.output}"]`)
      .getByRole("heading", { name: "BENCH_MATERIAL_design", exact: true });
  // A full load of the link from a page whose assets are already cached.
  await sample(
    "项目级材料深链",
    () =>
      load(
        address({}),
        inFrame((scope) => headingIn(scope, "功能开发")),
      ),
    () => page.goto(material, { waitUntil: "domcontentloaded" }),
    materialReady(page),
  );
  return { url: material, ready: materialReady };
}

/**
 * The 2026-12-07 capacity probe: independent browsers on one Feature, each switching
 * one execution tab per second, evenly staggered across the second.
 */
async function concurrentTabs(url) {
  const tabs = TOP_TABS["执行与交付"];
  const clients = [];
  for (let index = 0; index < concurrentBrowsers; index++) {
    const client = await newPage();
    await quietly(
      client.page,
      () => client.page.goto(url, { waitUntil: "domcontentloaded" }),
      domainReady(client.page, "执行与交付"),
    );
    clients.push(client);
  }
  const start = now() + 1000;
  await Promise.all(
    clients.map(async ({ page }, index) => {
      for (let second = 0; second < concurrentSeconds; second++) {
        const due = start + second * 1000 + (index * 1000) / concurrentBrowsers;
        await new Promise((done) => setTimeout(done, Math.max(0, due - now())));
        // The first tab is selected on load, so the sequence starts at the second.
        const tab = tabs[(second + 1) % tabs.length];
        await timed(
          page,
          "concurrent",
          `${concurrentBrowsers} 浏览器`,
          tab,
          second,
          () => tabOf(frameOf(page), tab).click(),
          selected(frameOf(page), tab),
        );
      }
    }),
  );
}

const startedAt = new Date().toISOString();
try {
  const { page } = await newPage();
  const home =
    origin +
    "/?" +
    new URLSearchParams({
      project_id: project,
      feature_id: feature,
      view: "software-development.branches",
      tab: "overview",
    });
  const openHome = () =>
    quietly(
      page,
      () => page.goto(home, { waitUntil: "domcontentloaded" }),
      domainReady(page, "功能开发"),
    );
  await openHome();
  const targets = new Map();

  for (const name of DOMAIN_PAGES) {
    const base = name === "功能开发" ? "项目设置" : "功能开发";
    for (let sample = 1; sample <= warmRounds; sample++) {
      await openDomain(page, base);
      await timed(
        page,
        "warm",
        "左侧入口",
        name,
        sample,
        () => sidebar(page, name).click(),
        domainReady(page, name),
      );
    }
    targets.set(name, {
      url: page.url(),
      ready: (target) => domainReady(target, name),
    });
  }

  for (const [name, tabs] of Object.entries(TOP_TABS)) {
    const inPackage = DOMAIN_PAGES.includes(name);
    if (inPackage) await openDomain(page, "功能开发");
    await (inPackage ? openDomain : openCore)(page, name);
    const scope = inPackage ? frameOf(page) : page;
    for (const tab of tabs) {
      const fallback = tabs.find((item) => item !== tab);
      for (let sample = 1; sample <= warmRounds; sample++) {
        await quietly(
          page,
          () => tabOf(scope, fallback).click(),
          selected(scope, fallback),
        );
        await timed(
          page,
          "warm",
          "右侧顶部标签",
          `${name} · ${tab}`,
          sample,
          () => tabOf(scope, tab).click(),
          selected(scope, tab),
        );
      }
    }
  }

  for (const [label, name] of CORE_PAGES) {
    for (let sample = 1; sample <= warmRounds; sample++) {
      await openHome();
      await timed(
        page,
        "warm",
        "全局入口",
        label,
        sample,
        () => coreButton(page, name).click(),
        coreReady(page, name),
      );
    }
    targets.set(label, {
      url: page.url(),
      ready: (target) => coreReady(target, name),
    });
  }

  await openHome();
  const selector = () => page.getByLabel("当前项目", { exact: true });
  // Both overviews look the same. A switch replaces the sandbox frame, so wait for the
  // heading in a frame with a new address, then require a read of the target project.
  const switchTo = async (sample, name, id) => {
    const frames = 'iframe[src*="/domain-sandbox/"]';
    const stale = await page.locator(frames).first().getAttribute("src");
    await timed(
      page,
      "warm",
      "常用操作",
      name,
      sample,
      () => selector().selectOption(id),
      () =>
        headingIn(
          page
            .locator(`${frames}:not([src="${stale}"])`)
            .first()
            .contentFrame(),
          "功能开发",
        ),
      id,
    );
  };
  for (let sample = 1; sample <= warmRounds; sample++) {
    await switchTo(sample, "项目切换 · 到另一项目", otherProject);
    await switchTo(sample, "项目切换 · 返回原项目", project);
  }

  if (warmRounds) targets.set("项目级材料深链", await finishedWork(page));

  for (const [name, target] of targets) {
    for (let sample = 1; sample <= coldRounds; sample++) {
      const cold = await newPage();
      await timed(
        cold.page,
        "cold",
        "直接打开",
        name,
        sample,
        () => cold.page.goto(target.url, { waitUntil: "domcontentloaded" }),
        target.ready(cold.page),
      );
      await cold.context.close();
    }
  }
  if (concurrentBrowsers) {
    // The last tabbed page is a shared one, where the package sidebar is closed.
    await openHome();
    await openDomain(page, "执行与交付");
    await concurrentTabs(page.url());
  }
} finally {
  writeFileSync(
    output + "/summary.json",
    JSON.stringify(summarize(), null, 2) + "\n",
  );
  writeFileSync(
    output + "/environment.json",
    JSON.stringify(
      {
        chromium: browser.version(),
        node: process.version,
        warmRounds,
        coldRounds,
        viewport,
        started_at: startedAt,
        finished_at: new Date().toISOString(),
      },
      null,
      2,
    ) + "\n",
  );
  await browser.close();
}
const failed = rows.filter((row) => row.error).length;
console.log(JSON.stringify({ samples: rows.length, failed }));
if (failed) process.exitCode = 1;
