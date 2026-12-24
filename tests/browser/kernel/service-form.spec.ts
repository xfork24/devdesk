import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";

const web = fileURLToPath(new URL("../../../web/", import.meta.url));

/** The standard service form with a recorded request function and no Host. */
async function openForm(page: Page, contract: object) {
  const { buildSync } = createRequire(web + "package.json")("esbuild");
  const { outputFiles } = buildSync({
    stdin: {
      resolveDir: web,
      loader: "tsx",
      contents: `
import {createRoot} from "react-dom/client";
import {ServiceWorkbench} from "./src/kit/ServiceWorkbench";
window.show = (contract) => {
  window.calls = [];
  const request = async (method, params) => {
    if (method === "service.describe") return contract;
    window.calls.push([method, params]);
    if (method === "bridge.service.upload") return {file_id: "id-" + params.file.name};
    if (method === "query.domain.extension_targets")
      return params.target_digest
        ? {businesses: [{id: "daily"}]}
        : [{id: "acme", version: "1.0.0", digest: "d1", active: true}];
    if (method === "service.submit") {
      if (window.refuse) { const message = window.refuse; window.refuse = ""; throw new Error(message); }
      window.sent = params.input; return {request_id: "r"};
    }
    return {items: []};
  };
  createRoot(document.getElementById("root")).render(
    <ServiceWorkbench request={request} projectId="p" service="visits.record" version={1} epoch={1} exampleOrigin="http://host"
      authorizeDelegation={async (input) => { window.asked = input; return {ready: !!window.ready, authorized: !!window.authorized}; }} />);
};`,
    },
    write: false,
    bundle: true,
    loader: { ".css": "empty" },
    jsx: "automatic",
    define: { "process.env.NODE_ENV": '"production"' },
  });
  await page.route("http://localhost/", (route) =>
    route.fulfill({ contentType: "text/html", body: '<div id="root"></div>' }),
  );
  await page.goto("http://localhost/");
  await page.addScriptTag({ content: outputFiles[0].text });
  await page.evaluate(
    (value) => (window as unknown as { show(value: object): void }).show(value),
    contract,
  );
}

const sent = (page: Page) =>
  page
    .waitForFunction(() => (window as unknown as { sent?: object }).sent)
    .then((value) => value.jsonValue());

const choice = (name: string, extra: object = {}) => ({
  type: "string",
  description: name,
  enum: ["甲", "乙"],
  ...extra,
});
const contract = {
  id: "visits.record",
  version: 1,
  modes: ["none"],
  input_schema: {
    type: "object",
    required: ["floor"],
    properties: {
      floor: choice("楼层"),
      lift: choice("电梯"),
      door: choice("入口", { default: "乙" }),
    },
  },
};

test("可选枚举未操作时留空，不提交第一个选项也不提交默认值", async ({
  page,
}) => {
  await openForm(page, contract);
  const select = (name: string) => page.locator(`[name="input:${name}"]`);
  await expect(select("lift")).toHaveValue("");
  await expect(select("lift").locator("option").first()).toHaveText("未指定");
  await expect(select("door")).toHaveValue("");
  await expect(select("door").locator("option").first()).toHaveText(
    "默认（乙）",
  );
  await select("floor").selectOption("乙");
  await page.getByRole("button", { name: "提交" }).click();
  expect(await sent(page)).toEqual({ floor: "乙" });
});

test("可选枚举选过后提交所选值，与默认值相同也照样提交", async ({ page }) => {
  await openForm(page, contract);
  await page.locator('[name="input:floor"]').selectOption("甲");
  await page.locator('[name="input:lift"]').selectOption("甲");
  await page.locator('[name="input:door"]').selectOption("乙");
  await page.getByRole("button", { name: "提交" }).click();
  expect(await sent(page)).toEqual({ floor: "甲", lift: "甲", door: "乙" });
});

type FormWindow = Window & {
  sent?: object;
  refuse?: string;
  ready?: boolean;
  asked?: object;
  calls: [string, Record<string, unknown>][];
};
const submissions = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as FormWindow).calls
      .filter(([method]) => method === "service.submit")
      .map(([, params]) => params),
  );

const combined = {
  id: "visits.record",
  version: 1,
  modes: ["none", "interactive"],
  min_files: 1,
  max_files: 3,
  ui: {
    fields: {
      folder: { label: "输出目录", widget: "directory" },
      baseline: { label: "改造对象", widget: "service_target" },
      note: { label: "说明", widget: "textarea" },
    },
    files: { label: "记录照片", accept: [".png", "image/jpeg"] },
  },
  examples: [
    {
      title: "两人巡检",
      input: { kind: "visit", people: [{ name: "甲" }, { name: "乙" }] },
      interaction_mode: "interactive",
    },
  ],
  input_schema: {
    type: "object",
    additionalProperties: false,
    required: ["kind", "people"],
    properties: {
      kind: { enum: ["visit", "repair"] },
      people: {
        type: "array",
        minItems: 1,
        items: {
          type: "object",
          required: ["name"],
          properties: {
            name: { type: "string", pattern: "\\S" },
            hours: { type: "number", minimum: 0.5 },
          },
        },
      },
      days: { type: "array", items: { enum: ["周一", "周二", "周三"] } },
      site: {
        type: "object",
        required: ["code"],
        properties: { code: { type: "string" }, open: { type: "boolean" } },
      },
      tags: { type: "object", additionalProperties: { type: "string" } },
      part: { type: "string" },
      folder: { type: "string" },
      note: { type: "string" },
      baseline: {
        type: "object",
        required: ["business_id", "baseline_ref"],
        properties: {
          business_id: { type: "string" },
          baseline_ref: { type: "string" },
        },
      },
      approval_mode: {
        enum: ["interactive", "silent"],
        default: "interactive",
      },
    },
    if: { properties: { kind: { const: "repair" } }, required: ["kind"] },
    then: { required: ["part"] },
    else: { not: { required: ["part"] } },
  },
};
const photo = (name: string, mimeType = "image/png") => ({
  name,
  mimeType,
  buffer: Buffer.from(name),
});

test("嵌套对象、列表、多选、键值、条件必填、目录和多文件组合成一次提交", async ({
  page,
}) => {
  await openForm(page, combined);
  const field = (name: string) => page.locator(`[name="input:${name}"]`);
  await expect(field("part")).toHaveCount(0);
  await field("kind").selectOption("repair");
  await expect(field("part")).toBeVisible();
  await page.getByRole("button", { name: "添加people" }).click();
  await field("people.0.hours").fill("1.5");
  await page.getByRole("button", { name: "提交", exact: true }).click();
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("part 必填");
  await expect(alert).toContainText("people.0.name 必填");
  expect(await submissions(page)).toEqual([]);

  await field("part").fill("水泵");
  await field("people.0.name").fill("甲");
  await page.getByRole("button", { name: "添加people" }).click();
  await field("people.1.name").fill("乙");
  await page.getByRole("button", { name: "添加people" }).click();
  await field("people.2.name").fill("丙");
  await page.getByRole("button", { name: "删除people 2" }).click();
  await expect(field("people.1.name")).toHaveValue("丙");
  await page.getByLabel("周三").check();
  await page.getByLabel("周一").check();
  await page.getByLabel("填写site").check();
  await field("site.code").fill("A1");
  await field("site.open").selectOption("false");
  await page.getByRole("button", { name: "添加键值" }).click();
  await page.getByLabel("键 1", { exact: true }).fill("区域");
  await page.getByLabel("值 1", { exact: true }).fill("东");
  await field("folder").fill("/data/out");
  await field("note").fill("第一行\n第二行");
  await field("baseline.baseline_ref").selectOption("d1");
  await expect(page.getByText("此包已有业务 daily")).toBeVisible();
  await field("baseline.business_id").fill("daily");
  const files = page.locator("input[type=file]");
  await files.setInputFiles([
    photo("1.png"),
    photo("x.pdf", "application/pdf"),
  ]);
  await expect(page.getByText(/不接受的文件类型：x.pdf/)).toBeVisible();
  await files.setInputFiles([photo("2.png")]);
  await page.getByRole("button", { name: "上移 2.png" }).click();
  await page.locator("[name=mode]").selectOption("interactive");
  await page.getByRole("button", { name: "提交", exact: true }).click();
  await expect(page.getByText("已提交 r")).toBeVisible();
  expect(await submissions(page)).toMatchObject([
    {
      interaction_mode: "interactive",
      files: ["id-2.png", "id-1.png"],
      input: {
        kind: "repair",
        part: "水泵",
        people: [{ name: "甲", hours: 1.5 }, { name: "丙" }],
        days: ["周一", "周三"],
        site: { code: "A1", open: false },
        tags: { 区域: "东" },
        folder: "/data/out",
        note: "第一行\n第二行",
        baseline: { business_id: "daily", baseline_ref: "d1" },
      },
    },
  ]);
});

test("示例一键填入；没收到回执再提交时用同一个幂等键，也不重复上传", async ({
  page,
}) => {
  await openForm(page, combined);
  await page.getByRole("button", { name: "填入“两人巡检”" }).click();
  await expect(page.locator('[name="input:people.1.name"]')).toHaveValue("乙");
  await expect(page.locator("[name=mode]")).toHaveValue("interactive");
  await page.locator("input[type=file]").setInputFiles([photo("1.png")]);
  await page.evaluate(() => {
    (window as unknown as FormWindow).refuse = "连接中断";
  });
  const send = page.getByRole("button", { name: "提交", exact: true });
  await send.click();
  await expect(page.getByRole("alert")).toContainText("连接中断");
  await send.click();
  await expect(page.getByText("已提交 r")).toBeVisible();
  const [first, second] = await submissions(page);
  expect(second).toEqual(first);
  const uploads = await page.evaluate(
    () =>
      (window as unknown as FormWindow).calls.filter(
        ([method]) => method === "bridge.service.upload",
      ).length,
  );
  expect(uploads).toBe(1);
});

test("静默审批先核对授权，有缺项时不提交，代码示例不带静默", async ({
  page,
}) => {
  await openForm(page, { ...combined, min_files: 0 });
  await page.getByRole("button", { name: "填入“两人巡检”" }).click();
  await page.getByLabel("审批方式").selectOption("silent");
  const code = page.getByRole("region", { name: "代码示例" });
  await expect(code.locator("pre")).toContainText('"name": "乙"');
  await expect(code.locator("pre")).toContainText("--out");
  await expect(code.locator("pre")).not.toContainText("silent");
  const send = page.getByRole("button", { name: "提交", exact: true });
  await send.click();
  await expect(page.getByRole("alert")).toContainText("受理前检查还有缺项");
  expect(await submissions(page)).toEqual([]);
  await page.evaluate(() => {
    (window as unknown as FormWindow).ready = true;
  });
  await send.click();
  expect(await sent(page)).toMatchObject({ approval_mode: "silent" });
});

test("交互审批可以在提交前授权，不授权也不拦提交", async ({ page }) => {
  await openForm(page, { ...combined, min_files: 0 });
  await page.getByRole("button", { name: "填入“两人巡检”" }).click();
  const authorize = page.getByRole("button", { name: "核对并授权" });
  await authorize.click();
  await expect(page.getByText(/也可以先提交/)).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await page.evaluate(() => {
    Object.assign(window, { ready: true, authorized: true });
  });
  await authorize.click();
  await expect(page.getByText("所需授权已办好。")).toBeVisible();
  expect(
    await page.evaluate(() => (window as unknown as FormWindow).asked),
  ).toMatchObject({ service: "visits.record", version: 1 });
  expect(await submissions(page)).toEqual([]);
  await page.evaluate(() => {
    Object.assign(window, { ready: false, authorized: false });
  });
  await page.getByRole("button", { name: "提交", exact: true }).click();
  await sent(page);
});

test("任何字段都能按 JSON 编辑，写错时指出并保留原文", async ({ page }) => {
  await openForm(page, { ...combined, min_files: 0 });
  await page.locator('[name="input:kind"]').selectOption("visit");
  await page.locator('[data-json-toggle="input:people"]').click();
  const json = page.locator('[name="input:people"]');
  await json.fill('[{"name": "甲"');
  await page.getByRole("button", { name: "提交", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("people 不是有效的 JSON");
  await expect(json).toHaveValue('[{"name": "甲"');
  await json.fill('[{"name": "甲"}]');
  await page.getByRole("button", { name: "提交", exact: true }).click();
  expect(await sent(page)).toEqual({ kind: "visit", people: [{ name: "甲" }] });
});
