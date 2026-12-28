import { createHash } from "node:crypto";
import type { Route } from "@playwright/test";
import { test, expect, type Kernel } from "../support/kernel";
import { openLoadedPackages } from "../support/workbench-nav";
const zipModule = new URL("../../../sdk/domain/lib/zip.mjs", import.meta.url);
const signModule = new URL("../../../sdk/domain/lib/sign.mjs", import.meta.url);
const scaffoldModule = new URL(
  "../../../sdk/domain/lib/wasm-scaffold.mjs",
  import.meta.url,
);

async function domainArchive(
  id: string,
  assets: Record<string, string | Buffer> = {},
  extra: object = {},
) {
  const { zip } = (await import(zipModule.href)) as {
    zip: (entries: Record<string, string | Buffer>) => Buffer;
  };
  const files = Object.fromEntries(
    Object.entries(assets).map(([name, value]) => [
      name,
      createHash("sha256").update(value).digest("hex"),
    ]),
  );
  return zip({
    ...assets,
    "manifest.json": JSON.stringify({
      format: 2,
      domain_protocol: 3,
      id,
      version: "1.0.0",
      files,
      ...extra,
    }),
  });
}

async function activate(kernel: Kernel, archive: Buffer) {
  const installed = await kernel.rpc("domain.install", {
    archive: archive.toString("base64"),
  });
  expect(installed.error).toBeUndefined();
  const directory = await kernel.rpc("query.domain.active");
  const enabled = await kernel.rpc("domain.activate", {
    digest: installed.result?.digest,
    epoch: directory.result?.epoch,
  });
  expect(enabled.error).toBeUndefined();
}

test("审阅缺少内置工具的包时提示配套升级，保留普通配置错误", async ({
  page,
  kernel,
}) => {
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call?.method !== "domain.review") return route.fallback();
    await route.fulfill({
      json: {
        id: call.id,
        jsonrpc: "2.0",
        error: {
          code: -32000,
          data: { code: "not_found" },
          message:
            "配置不存在: " +
            Buffer.from(call.params.archive, "base64").toString(),
        },
      },
    });
  });
  await page.goto("/?view=packages");
  await page.getByLabel("领域 ZIP").setInputFiles(
    ["builtin-tool-package-prepare:2", "example.agent:1"].map((ref, i) => ({
      name: `package-${i}.zip`,
      mimeType: "application/zip",
      buffer: Buffer.from(ref),
    })),
  );
  await page.getByRole("button", { name: "审阅权限" }).click();
  const errors = page.getByRole("alert", { name: "审阅失败的文件" });
  await expect(errors).toContainText(
    "当前 Host 缺少内置工具 builtin-tool-package-prepare:2",
  );
  await expect(errors).toContainText("重启工作台后重新审阅");
  await expect(errors).toContainText("not_found · 配置不存在: example.agent:1");
  expect((await kernel.rpc("query.domain.installed")).result).toEqual([]);
});

test("21 个已激活领域可在紧凑切换器中键盘搜索和切换", async ({
  page,
  kernel,
}) => {
  for (let number = 1; number <= 21; number++) {
    await activate(
      kernel,
      await domainArchive(`selection-${String(number).padStart(2, "0")}`),
    );
  }
  await page.setViewportSize({ width: 1024, height: 640 });
  await page.goto("/?view=packages");
  const navigation = page.getByRole("navigation", { name: "工作台管理" });
  const switcher = navigation.getByRole("button", { name: "切换领域" });
  await expect(switcher).toBeHidden();
  await openLoadedPackages(page);
  await expect(switcher).toContainText("已激活 21 个领域");
  await expect(navigation.locator(".domain-sidebar-group")).toHaveCount(21);

  await switcher.focus();
  await page.keyboard.press("Enter");
  const search = navigation.getByRole("searchbox", { name: "搜索领域" });
  await expect(search).toBeFocused();
  const list = navigation.locator(".domain-switcher-list");
  await expect(list.getByRole("button")).toHaveCount(21);
  expect(
    await list.evaluate(
      (element) => element.scrollHeight > element.clientHeight,
    ),
  ).toBe(true);
  expect((await list.boundingBox())!.height).toBeLessThanOrEqual(240);

  await search.press("Escape");
  await expect(switcher).toBeFocused();
  await expect(switcher).toHaveAttribute("aria-expanded", "false");
  await switcher.click();
  await search.fill("selection-17");
  await expect(list.getByRole("button")).toHaveCount(1);
  await list.getByRole("button", { name: "selection-17" }).click();
  await expect(page).toHaveURL(/domain=selection-17/);
  await expect(switcher).toContainText("selection-17");
  await expect(
    navigation.getByRole("button", { name: "领域管理" }),
  ).toBeInViewport();

  const next = await domainArchive("selection-17", {}, { version: "2.0.0" });
  const installed = await kernel.rpc("domain.install", {
    archive: next.toString("base64"),
  });
  expect(installed.error).toBeUndefined();
  await page.reload();
  await navigation.getByRole("button", { name: "领域管理" }).click();
  await page
    .getByRole("searchbox", { name: "搜索领域包" })
    .fill("selection-17");
  const versions = page.getByRole("list", { name: "已安装的领域包" });
  await expect(
    versions.getByRole("heading", { name: "selection-17" }),
  ).toHaveCount(1);
  const oldRow = versions.getByRole("listitem", { name: "selection-17 1.0.0" });
  const newRow = versions.getByRole("listitem", { name: "selection-17 2.0.0" });
  const upgrade = newRow.getByRole("button", { name: "激活", exact: true });
  let complete!: () => void;
  const pending = new Promise<void>((resolve) => {
    complete = resolve;
  });
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (call?.method !== "domain.activate") return route.fallback();
    await pending;
    await route.continue();
  });
  try {
    await upgrade.click();
    await expect(upgrade).toBeDisabled();
    await expect(
      oldRow.getByRole("button", { name: "卸载", exact: true }),
    ).toBeEnabled();
  } finally {
    complete();
  }
  await expect(page).toHaveURL(/domain=selection-17/);
});

test("签名包审阅绑定安装摘要，公钥变更后可重新审阅", async ({
  page,
  kernel,
}) => {
  const { generateKeyPair, signZip } = (await import(signModule.href)) as {
    generateKeyPair(): { privateKeyPem: string; publicKeyBase64: string };
    signZip(
      archive: Buffer,
      options: { privateKeyPem: string; keyId: string; publisher: string },
    ): { archive: Buffer };
  };
  const { scaffoldWasm } = (await import(scaffoldModule.href)) as {
    scaffoldWasm(handler: string): Buffer;
  };
  const id = "review-wasm";
  const key = generateKeyPair();
  const unsigned = await domainArchive(
    id,
    { "runtime/worker.wasm": scaffoldWasm(`${id}.ping`) },
    {
      runtime: {
        entry: "runtime/worker.wasm",
        handlers: { [`${id}.ping`]: {} },
      },
    },
  );
  const { archive } = signZip(unsigned, {
    privateKeyPem: key.privateKeyPem,
    keyId: "browser-phase4",
    publisher: "工作台验收",
  });
  await page.goto("/?view=packages");
  await page.getByLabel("领域 ZIP").setInputFiles({
    name: "signed.zip",
    mimeType: "application/zip",
    buffer: archive,
  });
  await page.getByRole("button", { name: "审阅权限" }).click();
  const card = page.getByRole("article", { name: "审阅 review-wasm 1.0.0" });
  await expect(card).toContainText("发布者公钥未加入信任列表");
  expect((await kernel.rpc("query.domain.installed")).result).toEqual([]);

  await page.getByLabel("公钥标识").fill("browser-phase4");
  await page.getByLabel("发布者", { exact: true }).fill("工作台验收");
  await page.getByLabel("Ed25519 公钥（Base64）").fill(key.publicKeyBase64);
  await page.getByRole("button", { name: "添加信任公钥" }).click();
  await expect(card.getByRole("button", { name: "确认安装" })).toBeDisabled();
  await card.getByRole("button", { name: "重新审阅" }).click();
  await expect(card).toContainText("受信任签名");
  const expected = await kernel.rpc("domain.review", {
    archive: archive.toString("base64"),
  });
  const receipt = page.waitForRequest(
    (request) =>
      request.url().endsWith("/rpc") &&
      request.method() === "POST" &&
      request.postDataJSON()?.method === "domain.install",
  );
  await card.getByRole("button", { name: "确认安装" }).click();
  expect((await receipt).postDataJSON().params.approved_review_digest).toEqual(
    expected.result?.review_digest,
  );
  const row = page
    .locator(".domain-package-row")
    .filter({ hasText: "1.0.0 .wasm" });
  await expect(row).toBeVisible();
  await page.getByRole("searchbox", { name: "搜索领域包" }).fill("missing");
  await expect(row).toHaveCount(0);
  await page.getByRole("searchbox", { name: "搜索领域包" }).clear();
  await row.getByRole("button", { name: "激活", exact: true }).click();
  await expect(page).toHaveURL(/domain=review-wasm/);
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await expect(
    row.getByRole("button", { name: "打开", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("combobox", { name: "状态", exact: true })
    .selectOption("inactive");
  await expect(row).toHaveCount(0);
  page.once("dialog", (dialog) => void dialog.accept());
  await page.getByRole("button", { name: "移除公钥" }).click();
  await expect(page.getByText("工作台验收 · browser-phase4")).toHaveCount(0);
});

test("等待样式后挂载，跨领域刷新不重插样式，崩溃后可重试或返回管理", async ({
  page,
  kernel,
}) => {
  const contribution = "styled-domain.overview";
  const { generateKeyPair, signZip } = (await import(signModule.href)) as {
    generateKeyPair(): { privateKeyPem: string; publicKeyBase64: string };
    signZip(
      archive: Buffer,
      options: { privateKeyPem: string; keyId: string; publisher: string },
    ): { archive: Buffer };
  };
  const key = generateKeyPair();
  const keyId = "browser-inline-style";
  const publisher = "工作台验收";
  const grant = { key_id: keyId, publisher, public_key: key.publicKeyBase64 };
  const trusted = await kernel.rpc("domain.trust.add", grant);
  expect(trusted.error).toBeUndefined();
  const unsigned = await domainArchive(
    "styled-domain",
    {
      "ui/contributions.json": JSON.stringify([
        {
          id: contribution,
          context: "project",
          kind: "collection",
          title: "带样式的页面",
          fields: [],
          query: "query.workspace",
          projection: true,
        },
      ]),
      "ui/web/theme.css": ".fixture-heading { color: rgb(17, 129, 71); }",
      "ui/web/page.mjs": `import { createElement, useState } from "/assets/devdesk-ui.mjs";
      export function DomainPage() {
        const [broken, setBroken] = useState(false);
        if (broken) throw new Error("验收页面渲染失败");
        return createElement("section", null,
          createElement("h1", { className: "fixture-heading" }, "带样式的页面"),
          createElement("input", { "aria-label": "未提交编辑" }),
          createElement("button", { onClick: () => setBroken(true) }, "触发渲染错误"));
      }`,
    },
    {
      ui: {
        contributions: "ui/contributions.json",
        style_prefix: "fixture-",
        targets: [
          {
            renderer: "web.react",
            sdk: 1,
            isolation: "inline",
            styles: ["ui/web/theme.css"],
            bindings: [
              {
                contribution,
                entry: "ui/web/page.mjs",
                export: "DomainPage",
                home: true,
              },
            ],
          },
        ],
      },
    },
  );
  await activate(
    kernel,
    signZip(unsigned, { privateKeyPem: key.privateKeyPem, keyId, publisher })
      .archive,
  );
  let letStylesLoad!: () => void;
  const blocked = new Promise<void>((resolve) => {
    letStylesLoad = resolve;
  });
  const nextStyle = page.waitForRequest("**/domain-assets/**/theme.css");
  await page.route(
    "**/domain-assets/**/theme.css",
    async (route) => {
      await blocked;
      await route.continue();
    },
    { times: 1 },
  );
  const heading = page.getByRole("heading", { name: "带样式的页面" });
  try {
    await page.goto(`/?domain=styled-domain&view=${contribution}`, {
      waitUntil: "domcontentloaded",
    });
    await nextStyle;
    await expect(heading).toHaveCount(0);
  } finally {
    letStylesLoad();
  }
  await expect(heading).toHaveCSS("color", "rgb(17, 129, 71)");
  const stylesheet = page.locator('link[href*="/ui/web/theme.css"]');
  await stylesheet.evaluate((link) =>
    link.setAttribute("data-test-original", "true"),
  );
  const directoryRefresh = page.waitForResponse(async (response) => {
    if (
      !response.url().endsWith("/rpc") ||
      response.request().postDataJSON()?.method !== "query.domain.active"
    )
      return false;
    return (await response.text()).includes('"id":"background-domain"');
  });
  await activate(kernel, await domainArchive("background-domain"));
  await directoryRefresh;
  await expect(
    page.getByRole("button", { name: "background-domain", exact: true }),
  ).toBeVisible();
  await expect(stylesheet).toHaveAttribute("data-test-original", "true");

  await page
    .locator("html")
    .evaluate((element) => element.setAttribute("data-test-document", "same"));
  await page.getByRole("button", { name: "触发渲染错误" }).click();
  await expect(page.getByRole("alert")).toContainText("验收页面渲染失败");
  await expect(stylesheet).toHaveCount(0);
  await page.getByRole("button", { name: "重试加载" }).click();
  await expect(heading).toHaveCSS("color", "rgb(17, 129, 71)");
  await expect(stylesheet).toHaveCount(1);
  await page.getByRole("button", { name: "触发渲染错误" }).click();
  await page.getByRole("button", { name: "返回领域管理" }).click();
  await expect(page.getByRole("heading", { name: "领域管理" })).toBeVisible();
  await expect(stylesheet).toHaveCount(0);
  await expect(page.locator("html")).toHaveAttribute(
    "data-test-document",
    "same",
  );

  const sandboxHeading = page
    .frameLocator("iframe.domain-sandbox-frame")
    .getByRole("heading", { name: "带样式的页面" });
  const pauseStream = async () => {
    let ready!: (route: Route) => void;
    const request = new Promise<Route>((resolve) => {
      ready = resolve;
    });
    await page.route("**/domain-events?**", ready, { times: 1 });
    return { request };
  };
  for (const path of ["shared", "initial", "reconnect"]) {
    if (path === "initial") {
      // Only a page-owned EventSource can be paused before the Host subscribes.
      await page.addInitScript(() => {
        Object.defineProperty(window, "SharedWorker", { value: undefined });
      });
    }
    if (path !== "shared") {
      await page.goto("about:blank");
      expect(
        (await kernel.rpc("domain.trust.add", grant)).error,
      ).toBeUndefined();
    }
    const initial = path === "shared" ? undefined : await pauseStream();
    await page.goto(`/?domain=styled-domain&view=${contribution}`);
    await expect(heading).toBeVisible();
    let stream = await initial?.request;
    if (path === "reconnect" && stream) {
      const draft = page.getByLabel("未提交编辑");
      await draft.fill("保留");
      const retry = await pauseStream();
      await stream.abort("connectionreset");
      stream = await retry.request;
      await expect(draft).toHaveValue("保留");
    }
    const removed = await kernel.rpc("domain.trust.remove", { key_id: keyId });
    expect(removed.error).toBeUndefined();
    expect(removed.result?.removed).toBe(true);
    await stream?.continue();
    await expect(heading).toHaveCount(0);
    await expect(sandboxHeading).toBeVisible();
  }
  const initial = await pauseStream();
  await page.goto(`/?domain=styled-domain&view=${contribution}`);
  await expect(sandboxHeading).toBeVisible();
  const stream = await initial.request;
  expect((await kernel.rpc("domain.trust.add", grant)).error).toBeUndefined();
  await stream.continue();
  await expect(heading).toBeVisible();
  await expect(page.locator("iframe.domain-sandbox-frame")).toHaveCount(0);
});

test("Core Pages 合并 200 毫秒内的资源刷新事件", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "SharedWorker", { value: undefined });
    const OriginalEventSource = window.EventSource;
    window.EventSource = class extends OriginalEventSource {
      constructor(url: string | URL, options?: EventSourceInit) {
        super(url, options);
        if (String(url).startsWith("/domain-events?tail=true"))
          Reflect.set(window, "configurationEventsForTest", this);
      }
    };
  });
  let bootstraps = 0;
  page.on("request", (request) => {
    if (
      request.url().endsWith("/rpc") &&
      request.postDataJSON()?.method === "query.ui_bootstrap"
    )
      bootstraps++;
  });
  await page.goto("/?view=core");
  await expect.poll(() => bootstraps).toBe(1);
  await expect
    .poll(() =>
      page.evaluate(() => !!Reflect.get(window, "configurationEventsForTest")),
    )
    .toBe(true);
  const clockStart = new Date();
  await page.clock.install({ time: clockStart });
  await page.clock.pauseAt(new Date(clockStart.getTime() + 500));
  await page.evaluate(() => {
    const source: EventSource = Reflect.get(
      window,
      "configurationEventsForTest",
    );
    for (let count = 0; count < 8; count++) {
      source.dispatchEvent(
        new MessageEvent("message", {
          data: JSON.stringify({
            kind: "resource.changed",
            project_id: "global",
          }),
        }),
      );
    }
  });
  await page.clock.runFor(199);
  expect(bootstraps).toBe(1);
  await page.clock.runFor(1);
  await expect.poll(() => bootstraps).toBe(2);
});

test("Core Pages 渲染异常可在当前页面返回领域管理", async ({ page }) => {
  await page.route("**/assets/CorePages-*.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: 'export function CorePages() { throw new Error("共享页面渲染失败"); }',
    }),
  );
  await page.goto("/?view=core");
  await expect(page.getByRole("alert")).toContainText("共享页面渲染失败");
  await page
    .locator("html")
    .evaluate((element) => element.setAttribute("data-test-document", "same"));
  await page.getByRole("button", { name: "返回领域管理" }).click();
  await expect(page.getByRole("heading", { name: "领域管理" })).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute(
    "data-test-document",
    "same",
  );
});

test("Web Kit 较旧程序集可运行，缺少导出和过新版本拒绝后可热更新", async ({
  page,
  kernel,
}) => {
  const id = "kit-probe";
  const contribution = id + ".home";
  const build = (version: string, kit: string, missing = false) =>
    domainArchive(
      id,
      {
        "ui/contributions.json": JSON.stringify([
          {
            id: contribution,
            context: "project",
            kind: "collection",
            title: "兼容性验证",
            fields: [],
            query: "query.workspace",
            projection: true,
          },
        ]),
        "ui/web/page.mjs": `import { createElement } from "/assets/devdesk-ui.mjs";
        import { ${missing ? "MissingPageForTest" : "ManagerSummary"} } from "/assets/devdesk-kit.mjs";
        export function DomainPage() { return createElement("h1", null, "业务页面 ${version}"); }`,
      },
      {
        version,
        ui: {
          contributions: "ui/contributions.json",
          style_prefix: "probe-",
          targets: [
            {
              renderer: "web.react",
              sdk: 1,
              kit,
              isolation: "inline",
              bindings: [
                {
                  contribution,
                  entry: "ui/web/page.mjs",
                  export: "DomainPage",
                  home: true,
                },
              ],
            },
          ],
        },
      },
    );
  await activate(kernel, await build("1.0.0", "0.5"));
  const route = `/?domain=${id}&view=${contribution}`;
  await page.goto(route);
  // Unsigned packages remain sandboxed despite requesting inline.
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await expect(
    frame.getByRole("heading", { name: "业务页面 1.0.0" }),
  ).toBeVisible();
  await activate(kernel, await build("1.1.0", "0.6", true));
  await expect(
    page.getByRole("alert").filter({ hasText: "MissingPageForTest" }),
  ).toBeVisible();
  await activate(kernel, await build("1.2.0", "0.999"));
  await expect(
    page.getByRole("alert").filter({ hasText: "Web Kit 0.999" }),
  ).toBeVisible();
  await expect(page.locator("iframe.domain-sandbox-frame")).toHaveCount(0);
  await activate(kernel, await build("1.3.0", "0.6"));
  await expect(
    frame.getByRole("heading", { name: "业务页面 1.3.0" }),
  ).toBeVisible();
});
