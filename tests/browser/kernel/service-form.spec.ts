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
  const request = async (method, params) => {
    if (method === "service.describe") return contract;
    if (method === "service.submit") { window.sent = params.input; return {request_id: "r"}; }
    return {items: []};
  };
  createRoot(document.getElementById("root")).render(
    <ServiceWorkbench request={request} projectId="p" service="visits.record" version={1} />);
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
