// What a cold open of a domain page fetches. The module must not wait for the shell's
// start message, and the workspace is read a second time only when the event stream
// cannot show that the first read is still current.
import type { Page } from "@playwright/test";
import { softwarePackage } from "../support/artifacts";
import { expect, test, type Kernel } from "../support/kernel";
import { operationCall } from "../support/service-operation";

test.use({ domainPackages: [softwarePackage] });

type Result = {
  event_cursor: number;
  catalog_version: { global: number };
};

const domain_id = "software-development";
const workspaceReads = [
  "query.workspace",
  "query.execution_workspace",
  "query.ui_bootstrap",
];
const pages = [
  { view: "branches", tab: "overview", heading: "功能开发" },
  { view: "delivery", tab: "execution", heading: "执行与交付" },
  { view: "engineering-settings", tab: "settings", heading: "项目设置" },
];

async function featureAddress(kernel: Kernel) {
  const active = await kernel.rpc("query.domain.active", { domain_id });
  const epoch = active.result!.epoch;
  const project = await kernel.rpc("domain.project.create", {
    domain_id,
    epoch,
    command_id: crypto.randomUUID(),
    title: "冷启动验收",
  });
  expect(project.error).toBeUndefined();
  const project_id = String(project.result!.id);
  const feature = await kernel.rpc("domain.entity.put", {
    project_id,
    epoch,
    entity_id: crypto.randomUUID(),
    expected_revision: 0,
    type_ref: `${domain_id}.feature:1`,
    data: { title: "冷启动功能", initial_requirement: "冷启动验收" },
    command_id: crypto.randomUUID(),
  });
  expect(feature.error).toBeUndefined();
  return ({ view, tab }: (typeof pages)[number]) =>
    "/?" +
    new URLSearchParams({
      domain: domain_id,
      project_id,
      feature_id: String(feature.result!.id),
      view: `${domain_id}.${view}`,
      tab,
    });
}

/** The workspace reads the page makes, counted from before it is opened. */
function countWorkspaceReads(page: Page) {
  const seen: string[] = [];
  page.on("request", (request) => {
    if (!request.url().endsWith("/rpc")) return;
    const { method } = operationCall(request);
    if (workspaceReads.includes(method)) seen.push(method);
  });
  return seen;
}

/** Holds back or edits the reply of every workspace read. */
async function answerWorkspaceReads(
  page: Page,
  { delay = 0, edit }: { delay?: number; edit?: (result: Result) => void },
) {
  await page.route("**/rpc", async (route) => {
    if (!workspaceReads.includes(operationCall(route.request()).method))
      return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    edit?.(body.result);
    await new Promise((done) => setTimeout(done, delay));
    await route.fulfill({ response, json: body });
  });
}

/** Opens the page and waits past the refresh that the stream's ready would schedule. */
async function openAndSettle(page: Page, url: string, heading: string) {
  const subscribed = page.waitForResponse(
    (response) =>
      response.request().method() === "HEAD" &&
      response.url().includes("/events?"),
  );
  const answered = page.waitForResponse(
    (response) =>
      response.url().endsWith("/rpc") &&
      workspaceReads.includes(operationCall(response.request()).method),
  );
  await page.goto(url);
  await expect(
    page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("heading", { name: heading, exact: true }),
  ).toBeVisible();
  await Promise.all([subscribed, answered]);
  await page.waitForTimeout(2000);
}

for (const target of pages) {
  test(`冷启动「${target.heading}」不重读已是最新的工作区`, async ({
    page,
    kernel,
  }) => {
    const address = await featureAddress(kernel);
    const reads = countWorkspaceReads(page);
    await openAndSettle(page, address(target), target.heading);
    expect(reads).toHaveLength(1);
  });
}

for (const target of [pages[0], pages[2]]) {
  test(`「${target.heading}」首次读取慢于事件就绪时等它返回`, async ({
    page,
    kernel,
  }) => {
    const address = await featureAddress(kernel);
    await answerWorkspaceReads(page, { delay: 800 });
    const reads = countWorkspaceReads(page);
    await openAndSettle(page, address(target), target.heading);
    expect(reads).toHaveLength(1);
  });
}

// Each makes the first read look older than the stream, as if a change landed between
// that read and the subscription.
const stale = [
  {
    name: "读取之后配置版本已变化时仍然重读",
    edit: (result: Result) => {
      result.catalog_version.global -= 1;
    },
  },
  {
    name: "读取之后又有事件时仍然重读",
    edit: (result: Result) => {
      result.event_cursor -= 1;
    },
  },
  {
    name: "等到的首次读取落后于事件流时仍然重读",
    delay: 800,
    edit: (result: Result) => {
      result.event_cursor -= 1;
    },
  },
];
for (const { name, ...answer } of stale) {
  test(name, async ({ page, kernel }) => {
    const address = await featureAddress(kernel);
    await answerWorkspaceReads(page, answer);
    const reads = countWorkspaceReads(page);
    await openAndSettle(page, address(pages[2]), pages[2].heading);
    expect(reads).toHaveLength(2);
  });
}

test("领域模块与启动握手同时请求", async ({ page, kernel }) => {
  const address = await featureAddress(kernel);
  await page.addInitScript(() => {
    if (window === window.top) return;
    window.addEventListener("message", (event) => {
      if (event.data?.type === "devdesk-domain-init")
        document.documentElement.dataset.startedAt = String(performance.now());
    });
  });
  await page.goto(address(pages[0]));
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await expect(
    frame.getByRole("heading", { name: pages[0].heading, exact: true }),
  ).toBeVisible();
  const moments = await frame.locator("html").evaluate((html) => ({
    started: Number(html.dataset.startedAt),
    requested: performance
      .getEntriesByType("resource")
      .find((entry) => entry.name.includes("/domain/ui/web/workbench.mjs"))!
      .startTime,
  }));
  expect(moments.requested).toBeLessThan(moments.started);
});
