// The case `card` of runtime_tools.py: an approver refuses one write of an agent and approves
// another one, which was asked for again. The page is only used the way a person uses it.
import fs from "node:fs";
import { chromium } from "playwright";

const { url, scope, token, requests, out } = JSON.parse(
  fs.readFileSync(0, "utf8"),
);
const browser = await chromium.launch();
const page = await browser.newPage();
page.setDefaultTimeout(20_000);
const broken = [];
page.on("pageerror", (error) => broken.push(String(error)));

async function shot(name) {
  for (const [size, width] of [
    ["wide", 1280],
    ["narrow", 390],
  ]) {
    await page.setViewportSize({ width, height: 900 });
    await page.screenshot({
      path: `${out}/${name}-${size}.png`,
      fullPage: true,
    });
  }
  await page.setViewportSize({ width: 1280, height: 900 });
}
const card = (request) =>
  page
    .getByRole("article", { name: "Agent 工具写入 issue" })
    .filter({ hasText: request });
const says = (text) =>
  page.getByRole("status").filter({ hasText: text }).waitFor();
async function reads(place, ...texts) {
  const shown = await place.innerText();
  for (const text of texts)
    if (!shown.includes(text)) throw Error(`${text} is missing in ${shown}`);
}

await page.goto(url + "/cluster.html");
await page.getByLabel("项目").fill(scope.project_id);
await page.getByLabel("服务", { exact: true }).fill(scope.service);
await page.getByLabel("服务版本").fill(String(scope.version));
await page.getByLabel("访问令牌").fill(token);
await page.getByRole("button", { name: "进入工作台" }).click();

const [refused, approved] = requests;
await card(refused).waitFor();
await card(approved).waitFor();
await shot("cards");
await reads(
  card(refused),
  "从库存领用零件",
  "stock.bolt",
  "-6",
  "甲批装配要用 6 个螺栓",
  "agent-7",
  "requester",
);
await reads(card(approved), "写入之前数量已被别的请求改动", "-2", "乙批缺");
if ((await card(refused).innerText()).includes("登记甲批零件"))
  throw Error("the input of the turn is shown");

const dialog = page.getByRole("dialog");
await card(refused).getByRole("button", { name: "拒绝" }).click();
await dialog.getByLabel("拒绝原因").fill("本周盘点，最多领 2 个");
await shot("reject");
await dialog.getByRole("button", { name: "确认拒绝" }).click();
await says("已拒绝 Agent 工具写入 issue");
await card(approved).getByRole("button", { name: "批准" }).click();
await shot("approve");
await dialog.getByRole("button", { name: "确认批准" }).click();
await says("已批准 Agent 工具写入 issue");
await page.getByText("现在没有等您处理的事项").waitFor();
await browser.close();
if (broken.length) throw Error(broken.join("\n"));
