import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { performance } from "node:perf_hooks";
import { chromium } from "../../web/node_modules/playwright-core/index.mjs";
import { observeWorkbench } from "./workbench-observation.mjs";

const [origin, output, project, feature, otherProject, otherFeature] =
  process.argv.slice(2);
if (
  ![origin, output, project, feature, otherProject, otherFeature].every(Boolean)
)
  throw new Error(
    "Usage: workbench-baseline.mjs ORIGIN OUTPUT PROJECT FEATURE OTHER_PROJECT OTHER_FEATURE",
  );

const rounds = Number(process.env.DEVDESK_BROWSER_SAMPLES || 10);
const linkRounds = Number(process.env.DEVDESK_LINK_SAMPLES || 3);
const coldRounds = Number(process.env.DEVDESK_COLD_SAMPLES || 3);
const coldLinkRounds = Number(
  process.env.DEVDESK_BENCHMARK_COLD_LINK_SAMPLES || 0,
);
const navigationOnly = process.env.DEVDESK_BENCHMARK_NAVIGATION_ONLY === "1";
const warmRounds = navigationOnly ? 0 : rounds;
const linkFilter = process.env.DEVDESK_BENCHMARK_LINK_FILTER;
const selectedLinks = linkFilter ? new RegExp(linkFilter) : undefined;
const caseFilter = process.env.DEVDESK_BENCHMARK_CASE_FILTER;
const selectedCases = caseFilter ? new RegExp(caseFilter) : undefined;
const caseRounds = (group, name, count) =>
  !selectedCases || selectedCases.test(`${group}:${name}`) ? count : 0;
const startedAt = new Date().toISOString();
const browser = await chromium.launch({ channel: "chromium", headless: true });
const viewport = { width: 1440, height: 1000 };
const observe = process.env.DEVDESK_BENCHMARK_TRACE === "1";
async function benchmarkContext() {
  const browserContext = await browser.newContext({ viewport });
  if (observe) await browserContext.addInitScript(observeWorkbench);
  browserContext.on("page", track);
  return browserContext;
}
const timeout = 8500;
const targets = new Map();
let phase;
let nextCase = 0;
const inspectedTargets = new Set([
  "view",
  "tab",
  "detail",
  "scope",
  "project_id",
  "feature_id",
  "task_id",
  "owner_id",
  "session_id",
  "turn_id",
  "instance_id",
  "execution_id",
  "output_id",
  "config_tab",
  "config_object",
  "workflow_id",
  "workflow_node",
  "workflow_port",
  "standard_id",
  "permission_ref",
  "read",
  "id",
  "event_id",
  "record_id",
  "context_id",
  "input_port",
]);
const workload = process.env.DEVDESK_BENCHMARK_WORKLOAD || "idle";
let cohort = "warm-browser";
const now = () => performance.now();
const context = await benchmarkContext();
const page = await context.newPage();
const nav = () => page.locator("[data-workbench-tab]");
const primary = {
  overview: (surface = page) =>
    surface.getByRole("heading", { name: /Feature 工作队列/ }),
  execution: (surface = page) => detailReady(surface, "manager"),
  projects: (surface = page) =>
    surface.getByLabel("基础 Standard", { exact: true }),
  discussion: (surface = page) =>
    surface.getByRole("heading", { name: "Agent能力", exact: true }),
  workflows: (surface = page) =>
    surface.getByRole("tablist", { name: "配置类别" }),
  actors: (surface = page) =>
    surface.getByRole("tablist", { name: "配置类别" }),
  components: (surface = page) =>
    surface.getByRole("tablist", { name: "配置类别" }),
  history: (surface = page) => surface.getByLabel("历史范围", { exact: true }),
  settings: (surface = page) =>
    surface.getByRole("heading", { name: "模型服务商与凭据" }),
};
const detailMarkers = {
  manager: ["heading", "团队主管协作"],
  overview: ["heading", "Feature Development"],
  documents: ["article", "选中材料正文"],
  records: ["article", "选中执行记录"],
};
const details = {
  团队主管: "manager",
  工作流程: "overview",
  材料: "documents",
  执行记录: "records",
};
const appParams = {
  project_id: project,
  feature_id: feature,
  view: "software-development.branches",
};

function url(params = {}) {
  return origin + "/?" + new URLSearchParams({ ...appParams, ...params });
}

function rpcCall(request) {
  if (!request.url().endsWith("/rpc")) return undefined;
  try {
    return request.postDataJSON();
  } catch {
    return undefined;
  }
}

function requestScope(params = {}) {
  const keys = [
    "domain_epoch",
    "epoch",
    "scope",
    "project_id",
    "source_project_id",
    "feature_id",
    "task_id",
    "owner_id",
    "instance_id",
    "id",
    "session_id",
    "turn_id",
    "execution_id",
    "output_id",
    "snapshot_id",
    "role_id",
    "refs",
    "project_name",
    "feature_name",
    "search",
    "keyword",
    "limit",
    "offset",
    "kind",
  ];
  return createHash("sha256")
    .update(JSON.stringify(keys.map((key) => params[key] ?? null)))
    .digest("hex")
    .slice(0, 16);
}

function sameReference(href) {
  const target = new URL(href);
  target.searchParams.sort();
  return target.pathname + target.search;
}

function track(tab) {
  const requests = new WeakMap();
  tab.setDefaultTimeout(timeout);
  tab.on("request", (request) => {
    const call = rpcCall(request);
    if (!phase || !call || call.method === "runtime.preparation_status") return;
    const entry = {
      method: call.method,
      scope: requestScope(call.params),
      traceId: request.headers()["x-devdesk-trace-id"] ?? null,
      begin: now(),
      trace: phase,
    };
    requests.set(request, entry);
    phase.pending.add(entry);
    phase.lastActivity = entry.begin;
  });
  async function finish(request, failed = false) {
    const entry = requests.get(request);
    if (!entry) return;
    const { trace, method, scope, traceId, begin } = entry;
    const ended = now();
    let error = failed ? request.failure()?.errorText : null;
    let requestId = null;
    let responseBytes = null;
    let serverTiming = null;
    let httpStatus = null;
    if (!failed) {
      try {
        const response = await request.response();
        const headers = response.headers();
        requestId = headers["x-devdesk-request-id"] ?? null;
        serverTiming = headers["server-timing"] ?? null;
        httpStatus = response.status();
        const body = await response.body();
        responseBytes = body.length;
        const result = JSON.parse(body);
        error = result.error?.data?.code ?? result.error?.code ?? null;
      } catch {
        error = "unreadable-response";
      }
    }
    trace.rpc.push({
      method,
      scope,
      trace_id: traceId,
      request_id: requestId,
      response_bytes: responseBytes,
      server_timing: serverTiming,
      http_status: httpStatus,
      started_ms: begin - trace.started,
      ms: ended - begin,
      completed_ms: ended - trace.started,
      error,
    });
    trace.pending.delete(entry);
    trace.lastActivity = now();
  }
  tab.on("requestfinished", (request) => {
    void finish(request);
  });
  tab.on("requestfailed", (request) => {
    void finish(request, true);
  });
  tab.on("pageerror", (error) => {
    if (phase) phase.errors.push(error.name);
  });
}
async function painted(tab) {
  await tab.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() => requestAnimationFrame(done)),
      ),
  );
}

function detailReady(tab, detail) {
  const [role, name] = detailMarkers[detail];
  return tab.getByRole(role, { name, exact: true }).first();
}

async function settle(trace, tab = page) {
  const start = now();
  let settled = false;
  do {
    await new Promise((done) => setTimeout(done, 20));
    settled = !trace.pending.size && now() - trace.lastActivity >= 75;
  } while (!settled && now() - start < timeout);
  await painted(tab);
  return settled;
}

async function timed(group, name, sample, action) {
  const started = now();
  const trace = {
    started,
    lastActivity: started,
    pending: new Set(),
    rpc: [],
    errors: [],
  };
  phase = trace;
  let error = null,
    first = null,
    loaded = null,
    settled = false;
  let target = page;
  try {
    target = (await action()) || page;
    await painted(target);
    first = now() - started;
    settled = await settle(trace, target);
    loaded = now() - started;
  } catch (failure) {
    error = (failure.message || String(failure)).split("\n")[0].slice(0, 250);
  }
  phase = undefined;
  const browserTrace = observe
    ? await target
        .evaluate(
          ([start, end]) => window.__devdeskWorkbenchObservation?.(start, end),
          [performance.timeOrigin + started, performance.timeOrigin + now()],
        )
        .catch(() => undefined)
    : undefined;
  const targetParams = new URL(target.url()).searchParams;
  appendFileSync(
    output + "/samples.jsonl",
    JSON.stringify({
      seq: ++nextCase,
      observed_at_ms: Date.now(),
      case_id: group + ":" + name,
      group,
      name,
      sample,
      cohort,
      workload,
      first_ms: first,
      loaded_ms: loaded,
      last_rpc_ms: trace.rpc
        .filter((row) => !row.error)
        .reduce((latest, row) => Math.max(latest, row.completed_ms), 0),
      settled,
      error,
      failure_kind: error?.startsWith("Reference source unavailable")
        ? "source_setup"
        : error
          ? "target"
          : !settled
            ? "unsettled"
            : null,
      target: Object.fromEntries(
        [...targetParams].filter(([key]) => inspectedTargets.has(key)),
      ),
      browser_trace: browserTrace,
      browser_errors: trace.errors,
      rpc: trace.rpc,
    }) + "\n",
  );
  if (error) console.log("FAILED", group, name, sample, error);
}

async function left(tab) {
  const button = page.locator(`[data-workbench-tab="${tab}"]`);
  await button.click();
  await page
    .locator(`[data-workbench-tab="${tab}"][aria-current="page"]`)
    .waitFor();
  await primary[tab]().first().waitFor();
}

async function configReady(label) {
  const candidate = page.getByRole("tab", { name: label, exact: true });
  await candidate.and(page.locator('[aria-selected="true"]')).waitFor();
  await page.waitForFunction(() =>
    [...document.querySelectorAll("main .panel")].some(
      (panel) =>
        !panel.querySelector(".configuration-tabs") &&
        panel.getBoundingClientRect().height > 0 &&
        panel.querySelector(
          "h2, h3, table, [role=search], .configuration-list",
        ),
    ),
  );
}

async function open(params, ready) {
  await page.goto(url(params), { waitUntil: "domcontentloaded" });
  await ready().first().waitFor();
}

async function collect(source, container = page.locator("main")) {
  const route = new URL(page.url()).searchParams;
  const configTab = route.get("config_tab");
  if (["spec", "skills", "agent", "capability"].includes(configTab)) {
    await page
      .waitForFunction(
        (kind) => {
          const params = new URLSearchParams(location.search);
          return (
            params.get("config_tab") === kind && params.has("config_object")
          );
        },
        configTab,
        { timeout: 750 },
      )
      .catch(() => undefined);
  }
  const sourceUrl = page.url();
  const links = await container.locator("a[href]").evaluateAll((anchors) =>
    anchors
      .filter((a) => a.getBoundingClientRect().height > 0)
      .map((a) => ({
        href: a.href,
        title: a.getAttribute("aria-label") || a.innerText.trim(),
        arrow:
          a.matches(".configuration-jump, .raw-json-link") ||
          a.innerText.includes("↗"),
        popup: a.target === "_blank",
      }))
      .filter(
        (a) =>
          a.arrow ||
          /^(查看此轮会话|查看流程步骤|查看执行记录|查看全部材料|输入[：:]|输出[：:])/.test(
            a.title,
          ),
      ),
  );
  for (const link of links) {
    if (!link.href.startsWith(origin + "/")) continue;
    const id = sameReference(link.href) + "|" + link.popup;
    if (!targets.has(id))
      targets.set(id, {
        ...link,
        sample_key:
          "link-" + createHash("sha256").update(id).digest("hex").slice(0, 16),
        sources: [],
        source_routes: {},
        primary_source: source,
        source_url: sourceUrl,
      });
    const row = targets.get(id);
    if (!row.sources.includes(source)) row.sources.push(source);
    row.source_routes[source] = sourceUrl;
  }
}

function referenceKind(href) {
  const p = new URL(href).searchParams;
  if (p.has("read")) return "原始阅读页 · " + p.get("read");
  if (p.has("config_tab")) return "配置引用 · " + p.get("config_tab");
  if (p.get("tab") === "discussion") return "定位来源会话";
  return "执行关联 · " + (p.get("detail") || p.get("tab"));
}

async function referenceReady(tab, href) {
  const p = new URL(href).searchParams;
  const selectedValue = (label, value) =>
    value
      ? tab
          .getByLabel(label, { exact: true })
          .locator(`option:checked[value=${JSON.stringify(value)}]`)
          .waitFor({ state: "attached" })
      : Promise.resolve();
  await tab.waitForURL((location) => {
    const hasExactTarget = p.has("output_id") || p.has("execution_id");
    for (const [key, value] of p)
      if (hasExactTarget && ["session_id", "turn_id"].includes(key)) continue;
      else if (location.searchParams.get(key) !== value) return false;
    return true;
  });
  if (p.get("read") === "retry-draft") {
    await tab.getByText("只读 · 未审批草稿").waitFor();
    await tab.getByText(p.get("record_id"), { exact: true }).waitFor();
  } else if (p.has("read")) {
    await tab.getByLabel("完整原始 JSON").first().waitFor();
  } else if (p.get("tab") === "discussion") {
    await selectedValue("讨论会话", p.get("session_id"));
    await selectedValue("讨论轮次", p.get("turn_id"));
    await tab.getByRole("log", { name: "讨论记录" }).waitFor();
  } else if (p.get("detail") === "documents" && p.has("output_id")) {
    await tab
      .getByRole("article", { name: "选中材料正文" })
      .and(
        tab.locator(`[id=${JSON.stringify("material-" + p.get("output_id"))}]`),
      )
      .getByRole("heading")
      .first()
      .waitFor();
  } else if (p.get("detail") === "records" && p.has("execution_id")) {
    await detailReady(tab, "records").getByText("执行身份与结果").waitFor();
  } else if (detailMarkers[p.get("detail")]) {
    await detailReady(tab, p.get("detail")).waitFor();
  } else {
    await tab.locator('[role="tab"][aria-selected="true"]').first().waitFor();
    await selectedValue("查看 Standard", p.get("standard_id"));
    await tab.waitForFunction(() =>
      [...document.querySelectorAll("main .panel")].some(
        (panel) =>
          !panel.querySelector(".configuration-tabs") &&
          panel.getBoundingClientRect().height > 0 &&
          panel.querySelector(
            "h2, h3, table, [role=search], .configuration-list",
          ),
      ),
    );
  }
}

const agent = "software-development.agent-developer-pi-glm-5-3-flash:18";
// Some saved links were discovered before the configuration editor wrote its
// selected revision to the URL. Pin those replay sources to the same revisions.
const configurationSources = {
  "流程与规范 · Spec": {
    tab: "workflows",
    config_tab: "spec",
    config_object: "software-development.spec-design-document:4",
  },
  "角色与代理 · Agent": {
    tab: "actors",
    config_tab: "agent",
    config_object: "software-development.agent-gpt-6-2-sol-reviewer:11",
  },
  "角色与代理 · Capability": {
    tab: "actors",
    config_tab: "capability",
    config_object: "builtin-capability-general-dsh-glm-5-3-flash:3",
  },
  "基础组件 · Skills": {
    tab: "components",
    config_tab: "skills",
    config_object: "software-development.skill-independent-review:7",
  },
  "基础组件 · Harness Tools": {
    tab: "components",
    config_tab: "native",
    config_object: "builtin-tool-codex-native:2",
  },
};
async function chooseAgent(scope = "global") {
  await page.getByLabel("讨论范围", { exact: true }).selectOption(scope);
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-developer");
  await page.getByLabel("Agent", { exact: true }).selectOption(agent);
  await page
    .getByText(/GLM 5\.3 Flash · Pi Harness/)
    .first()
    .waitFor();
}
async function openExperiences() {
  await routes.get("角色讨论")();
  await chooseAgent();
  await page.getByText("角色经验", { exact: true }).click();
  await page.locator(".experience-entry").first().waitFor();
}
async function selectReading(directory) {
  const entries = page
    .getByRole("navigation", { name: directory, exact: true })
    .locator("button.sd-reading-entry:visible");
  const target = entries
    .and(page.locator(':not([aria-current="true"])'))
    .first();
  await target.click();
  await entries.and(page.locator('[aria-current="true"]')).first().waitFor();
}

async function expandExecutionDirectory() {
  const directory = page.getByRole("navigation", {
    name: "执行轮次目录",
    exact: true,
  });
  for (const summary of await directory
    .locator("details:not([open]) > summary:visible")
    .all()) {
    if (await summary.isVisible()) await summary.click();
    if (
      await directory
        .locator('button.sd-reading-entry:not([aria-current="true"]):visible')
        .count()
    )
      return;
  }
}

async function findReference(target, routes) {
  const endpoint = sameReference(target.href);
  async function visibleLink() {
    const link = await page
      .waitForFunction(
        ({ path, popup }) => {
          for (const anchor of document.querySelectorAll("main a[href]")) {
            const resolved = new URL(anchor.href);
            resolved.searchParams.sort();
            if (
              resolved.origin === location.origin &&
              resolved.pathname + resolved.search === path &&
              (anchor.target === "_blank") === popup &&
              anchor.getClientRects().length
            )
              return anchor.getAttribute("href");
          }
          return null;
        },
        { path: endpoint, popup: target.popup },
        { timeout: 1000 },
      )
      .catch(() => undefined);
    if (!link) return;
    const href = await link.jsonValue();
    await link.dispose();
    const mode = target.popup ? '[target="_blank"]' : ':not([target="_blank"])';
    return page
      .locator(`main a[href=${JSON.stringify(href)}]${mode}:visible`)
      .first();
  }
  for (const source of target.sources) {
    const pinned = configurationSources[source];
    const exact = pinned
      ? url(pinned)
      : (target.source_routes?.[source] ?? target.source_url);
    const restore = routes.get(source);
    if (!restore && !exact) continue;
    if (pinned) {
      await page.goto(exact, { waitUntil: "domcontentloaded" });
      const found = await visibleLink();
      if (found) return found;
    }
    if (restore) {
      const ready = await restore().then(
        () => true,
        () => false,
      );
      if (ready) {
        const found = await visibleLink();
        if (found) return found;
      }
    }
    if (exact && sameReference(page.url()) !== sameReference(exact)) {
      const ready = await page
        .goto(origin + sameReference(exact), { waitUntil: "domcontentloaded" })
        .then(
          () => true,
          () => false,
        );
      if (ready) {
        const found = await visibleLink();
        if (found) return found;
      }
    }
  }
}

const routes = new Map();
const register = (name, setup) => {
  routes.set(name, setup);
  return setup;
};
try {
  await open({ tab: "overview" }, primary.overview);
  const sidebar = await nav().evaluateAll((buttons) =>
    buttons.map((button) => [
      button.dataset.workbenchTab,
      button.innerText.trim(),
    ]),
  );
  const top = [];
  for (const [tab, name] of sidebar) {
    const base = tab === "overview" ? "projects" : "overview";
    const entryRounds = caseRounds("左侧入口", name, warmRounds);
    for (let sample = 1; sample <= entryRounds; sample++) {
      await left(base);
      await timed("左侧入口", name, sample, async () => left(tab));
    }
    await left(tab);
    const source = register(name, () => open({ tab }, primary[tab]));
    if (tab !== "execution") await collect(name);
    const tabs = await page
      .getByRole("tablist")
      .getByRole("tab")
      .evaluateAll((controls) =>
        controls.map((control) => control.innerText.trim()),
      );
    top.push([tab, name, tabs]);
    for (const label of tabs) {
      const fallback = tabs.find((item) => item !== label);
      const openTop = () =>
        page.getByRole("tab", { name: label, exact: true }).click();
      const visible = () =>
        tab === "execution"
          ? detailReady(page, details[label]).waitFor()
          : configReady(label);
      const nameTop = name + " · " + label;
      const tabRounds = caseRounds("右侧顶部标签", nameTop, warmRounds);
      for (let sample = 1; sample <= tabRounds; sample++) {
        await page.getByRole("tab", { name: fallback, exact: true }).click();
        if (tab === "execution")
          await detailReady(page, details[fallback]).waitFor();
        else await configReady(fallback);
        await timed("右侧顶部标签", nameTop, sample, async () => {
          await openTop();
          await visible();
        });
      }
      register(nameTop, async () => {
        await source();
        await openTop();
        await visible();
      });
      await collect(nameTop);
    }
  }
  const managementRounds = caseRounds("左侧入口", "领域管理", warmRounds);
  for (let sample = 1; sample <= managementRounds; sample++) {
    await routes.get("工作总览")();
    await timed("左侧入口", "领域管理", sample, async () => {
      await page.getByRole("button", { name: "领域管理", exact: true }).click();
      await page.getByLabel("已安装的领域包").waitFor();
    });
  }
  const selectedFeature = page.getByLabel("当前 Feature", { exact: true });
  const selectedProject = page.getByLabel("当前项目", { exact: true });
  const ops = [
    [
      "项目切换 · 首项目到另一项目",
      () => routes.get("工作总览")(),
      async () => {
        await selectedProject.selectOption(otherProject);
        await page.waitForURL(
          (u) => u.searchParams.get("project_id") === otherProject,
        );
        await page
          .locator(".sd-breadcrumb")
          .getByText(/devdesk-merge-recovery/)
          .waitFor();
        await primary.overview().waitFor();
      },
    ],
    [
      "项目切换 · 返回 devdesk-project-1",
      async () => {
        await open(
          { tab: "overview", project_id: otherProject, feature_id: "" },
          primary.overview,
        );
      },
      async () => {
        await selectedProject.selectOption(project);
        await page.waitForURL(
          (u) => u.searchParams.get("project_id") === project,
        );
        await page
          .locator(".sd-breadcrumb")
          .getByText("devdesk-project-1", { exact: true })
          .waitFor();
        await primary.overview().waitFor();
      },
    ],
    [
      "Feature 切换 · 团队主管",
      () => routes.get("执行与交付 · 团队主管")(),
      async () => {
        await selectedFeature.selectOption(otherFeature);
        await page.waitForURL(
          (u) => u.searchParams.get("feature_id") === otherFeature,
        );
        await page
          .getByRole("heading", {
            name: "补齐健康检查响应的 Content-Length",
            exact: true,
          })
          .waitFor();
        await detailReady(page, "manager").waitFor();
      },
    ],
    [
      "Feature 切换 · 材料目录",
      () => routes.get("执行与交付 · 材料")(),
      async () => {
        await selectedFeature.selectOption(otherFeature);
        await page.waitForURL(
          (u) => u.searchParams.get("feature_id") === otherFeature,
        );
        await page
          .getByRole("heading", {
            name: "补齐健康检查响应的 Content-Length",
            exact: true,
          })
          .waitFor();
        await detailReady(page, "documents").waitFor();
      },
    ],
    [
      "切换 Agent 材料",
      () => routes.get("执行与交付 · 材料")(),
      () => selectReading("材料目录"),
    ],
    [
      "切换执行轮次",
      async () => {
        await routes.get("执行与交付 · 执行记录")();
        await expandExecutionDirectory();
      },
      () => selectReading("执行轮次目录"),
    ],
    [
      "展开工作流步骤",
      async () => {
        await routes.get("执行与交付 · 工作流程")();
        const toggle = page
          .getByRole("article", {
            name: "步骤 · Draft Product Requirements",
            exact: true,
          })
          .locator(".workflow-step-toggle");
        if ((await toggle.getAttribute("aria-expanded")) === "true")
          await toggle.click();
      },
      async () => {
        await page
          .getByRole("article", {
            name: "步骤 · Draft Product Requirements",
            exact: true,
          })
          .locator(".workflow-step-toggle")
          .first()
          .click();
        await page
          .getByRole("article", {
            name: "步骤 · Draft Product Requirements",
            exact: true,
          })
          .locator(".workflow-step-body")
          .waitFor();
      },
    ],
    [
      "打开 Agent 讨论",
      () => routes.get("执行与交付 · 执行记录")(),
      async () => {
        const link = page
          .getByRole("link", { name: "查看此轮会话", exact: true })
          .first();
        const href = new URL(await link.getAttribute("href"), origin).href;
        await link.click();
        await referenceReady(page, href);
      },
    ],
    [
      "材料目录 · 搜索 PRD",
      () => routes.get("执行与交付 · 材料")(),
      async () => {
        const query = page.waitForResponse(
          (response) => {
            const call = rpcCall(response.request());
            return (
              call?.method === "query.workflow_materials" &&
              Object.values(call.params || {}).includes("PRD")
            );
          },
          { timeout },
        );
        await page
          .getByRole("searchbox", { name: "搜索工作流产物" })
          .fill("PRD");
        const value = await (await query).json();
        if (value.error || !value.result.total)
          throw new Error("Search did not return PRD records");
      },
    ],
    [
      "团队主管 · 审批历史",
      async () => {
        await routes.get("执行与交付 · 团队主管")();
        const list = page.getByRole("list", { name: "已处理的决定" }).first();
        if (await list.isVisible())
          await page.getByText("审批历史", { exact: true }).first().click();
      },
      async () => {
        await page.getByText("审批历史", { exact: true }).first().click();
        const history = page
          .getByRole("list", { name: "已处理的决定" })
          .first();
        await history.getByRole("button").first().click();
        await history.getByRole("article").first().waitFor();
      },
    ],
    [
      "角色经验 · 展开",
      async () => {
        await routes.get("角色讨论")();
        await chooseAgent();
      },
      async () => {
        await page.getByText("角色经验", { exact: true }).click();
        await page.locator(".experience-entry").first().waitFor();
      },
    ],
    [
      "角色经验 · 输入模型",
      openExperiences,
      async () => {
        await page
          .getByRole("textbox", { name: "Feature 名称", exact: true })
          .pressSequentially("模型");
        await page.getByText("1 条经验", { exact: true }).waitFor();
      },
    ],
    [
      "角色经验 · 项目名无结果",
      openExperiences,
      async () => {
        await page
          .getByRole("textbox", { name: "项目名称", exact: true })
          .fill("devdesk-benchmark-no-match");
        await page.getByText("0 条经验", { exact: true }).waitFor();
      },
    ],
    [
      "角色经验 · 清空筛选",
      async () => {
        await openExperiences();
        await page
          .getByRole("textbox", { name: "Feature 名称", exact: true })
          .fill("模型");
        await page.getByText("1 条经验", { exact: true }).waitFor();
      },
      async () => {
        await page
          .getByRole("textbox", { name: "Feature 名称", exact: true })
          .clear();
        await page.locator(".experience-entry").nth(1).waitFor();
      },
    ],
    [
      "角色经验 · 展开快照",
      openExperiences,
      async () => {
        await page
          .getByRole("button", { name: "展开摘要与快照", exact: true })
          .first()
          .click();
        await page
          .getByRole("heading", { name: /· 快照摘要/ })
          .first()
          .waitFor();
      },
    ],
  ];
  for (const [name, setup, action] of ops) {
    const operationRounds = caseRounds(
      "常见操作",
      name,
      name.startsWith("项目切换 · ") ? rounds : warmRounds,
    );
    for (let sample = 1; sample <= operationRounds; sample++) {
      await setup();
      await timed("常见操作", name, sample, action);
    }
    const call = register(name, async () => {
      await setup();
      await action();
    });
    try {
      await call();
      await collect(name);
    } catch {
      /* Failed setup remains in the samples. */
    }
  }
  const developer = register("角色讨论 · 全局 Software Developer", async () => {
    await routes.get("角色讨论")();
    await chooseAgent();
  });
  await developer();
  await collect("角色讨论 · 全局 Software Developer");
  await routes.get("执行与交付 · 工作流程")();
  const stepCards =
    linkRounds &&
    (await page
      .locator("article.workflow-step-runtime[id]")
      .evaluateAll((cards) =>
        cards.map((card) => [card.id, card.getAttribute("aria-label")]),
      ));
  for (const [id, label] of stepCards || []) {
    const article = page.locator(`[id="${id}"]`);
    const toggle = article.locator(".workflow-step-toggle").first();
    const reveal = async () => {
      if ((await toggle.getAttribute("aria-expanded")) !== "true")
        await toggle.click();
      await article.locator(".workflow-step-body").waitFor();
    };
    const source = "工作流程 · " + label;
    register(source, async () => {
      await routes.get("执行与交付 · 工作流程")();
      await reveal();
    });
    await reveal();
    await collect(source, article);
  }
  for (const record of targets.values())
    record.kind = referenceKind(record.href);
  const frozenPath = process.env.DEVDESK_BENCHMARK_INVENTORY;
  if (frozenPath) {
    const frozen = JSON.parse(readFileSync(frozenPath, "utf8")).references;
    for (const prior of frozen) {
      const id = sameReference(prior.href) + "|" + prior.popup;
      if (!targets.has(id)) {
        targets.set(id, { ...prior, href: origin + sameReference(prior.href) });
      }
    }
  }
  writeFileSync(
    output + "/inventory.json",
    JSON.stringify(
      {
        sidebar: [...sidebar, ["packages", "领域管理"]],
        top,
        operations: ops.map(([name]) => name),
        references: [...targets.values()],
      },
      null,
      2,
    ) + "\n",
  );
  for (const target of targets.values()) {
    if (selectedLinks && !selectedLinks.test(target.sample_key)) continue;
    for (let sample = 1; sample <= linkRounds; sample++) {
      const found = await findReference(target, routes);
      await timed("引用链接", target.sample_key, sample, async () => {
        if (!found)
          throw new Error(
            "Reference source unavailable in " + target.primary_source,
          );
        const [destination] = await Promise.all([
          target.popup ? context.waitForEvent("page", { timeout }) : page,
          found.click(),
        ]);
        await referenceReady(destination, target.href);
        return destination;
      });
      for (const popup of context.pages().filter((tab) => tab !== page))
        await popup.close();
    }
  }
  cohort = "cold-browser-context";
  for (const [tab, name] of [...sidebar, ["packages", "领域管理"]]) {
    for (let sample = 1; sample <= coldRounds; sample++) {
      const cold = await benchmarkContext();
      const tabPage = await cold.newPage();
      await timed("左侧入口", name, sample, async () => {
        if (tab === "packages") {
          await tabPage.goto(url({ tab: "overview" }), {
            waitUntil: "domcontentloaded",
          });
          await tabPage.getByRole("button", { name, exact: true }).click();
          await tabPage.getByLabel("已安装的领域包").waitFor();
          return tabPage;
        }
        await tabPage.goto(url({ tab }), { waitUntil: "domcontentloaded" });
        await tabPage
          .locator(`[data-workbench-tab="${tab}"][aria-current="page"]`)
          .waitFor();
        await primary[tab](tabPage).first().waitFor();
        return tabPage;
      });
      await cold.close();
    }
  }
  for (let sample = 1; sample <= coldRounds; sample++) {
    const cold = await benchmarkContext();
    const tabPage = await cold.newPage();
    await timed("左侧入口", "领域管理 · 直接打开", sample, async () => {
      await tabPage.goto(url({ view: "packages" }), {
        waitUntil: "domcontentloaded",
      });
      await tabPage.getByLabel("已安装的领域包").waitFor();
      return tabPage;
    });
    await cold.close();
  }
  if (coldLinkRounds) {
    const representatives = new Map();
    for (const target of targets.values()) {
      if (!representatives.has(target.kind))
        representatives.set(target.kind, target);
    }
    for (const target of representatives.values()) {
      for (let sample = 1; sample <= coldLinkRounds; sample++) {
        const cold = await benchmarkContext();
        const targetPage = await cold.newPage();
        await timed("引用直达", target.sample_key, sample, async () => {
          const href = origin + sameReference(target.href);
          await targetPage.goto(href, { waitUntil: "domcontentloaded" });
          await referenceReady(targetPage, href);
          return targetPage;
        });
        await cold.close();
      }
    }
  }
  const version = browser.version();
  writeFileSync(
    output + "/environment.json",
    JSON.stringify(
      {
        chromium: version,
        node: process.version,
        rounds,
        linkRounds,
        coldRounds,
        coldLinkRounds,
        navigationOnly,
        linkFilter,
        caseFilter,
        workload,
        project,
        feature,
        otherProject,
        otherFeature,
        viewport,
        browser_trace: observe,
        started_at: startedAt,
        finished_at: new Date().toISOString(),
        origin,
      },
      null,
      2,
    ) + "\n",
  );
} finally {
  await browser.close();
}
