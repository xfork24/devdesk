// Render only the trusted platform page in a browser with no network, session,
// service token or candidate code. The signed answer stays in Python, which
// also states what the page must show (page_review.py).
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { join } from "node:path";
import { createHash } from "node:crypto";

const root = process.env.DEVDESK_TRIAL_WEB_ROOT;
const RED = "rgb(217, 48, 37)";
const reply = (value) => process.stdout.write(JSON.stringify(value));

const page_source = `
import {createRoot} from "react-dom/client";
import {ServiceWorkbench} from "./src/kit/ServiceWorkbench";
import {RecordsReview} from "./src/kit/ServiceViews";
let mounted;
const mount = (node) => {
  mounted?.unmount();
  window.submitted = undefined;
  mounted = createRoot(document.getElementById("root"));
  mounted.render(node);
};
window.form = (contract) => {
  let uploads = 0;
  const request = async (method, p) => {
    if (method === "service.describe") return contract;
    if (method === "bridge.service.upload") return {file_id: "preview-" + uploads++};
    if (method === "service.submit") { window.submitted = p; return {request_id: "preview"}; }
    if (method === "service.list_requests") return {items: []};
    throw Error("no live connections in preview");
  };
  mount(<ServiceWorkbench request={request} projectId="preview" service={contract.id} version={contract.version} />);
};
window.review = ({item, previews, ui}) => {
  const request = async (method, p) => {
    const file = previews.find((entry) => entry.file_id === p.file_id);
    if (method !== "bridge.service.preview" || !file) throw Error("unexpected file");
    return {media_type: file.media_type, bytes: Uint8Array.from(atob(file.data), (c) => c.charCodeAt(0))};
  };
  mount(<RecordsReview item={item} request={request} scope={{}} labels={{}} ui={ui} busy={false}
    submit={async (value) => { window.submitted = value; }} />);
};`;

async function open() {
  const require = createRequire(join(root, "package.json"));
  const { outputFiles } = require("esbuild").buildSync({
    stdin: { resolveDir: root, loader: "tsx", contents: page_source },
    write: false,
    bundle: true,
    jsx: "automatic",
    // The check reads marks and values, never the look of a component.
    loader: { ".css": "empty" },
    define: { "process.env.NODE_ENV": '"production"' },
  });
  const browser = await require("playwright").chromium.launch({
    executablePath: process.env.DEVDESK_TRIAL_BROWSER_BIN,
  });
  const page = await browser.newPage({ viewport: { width: 1520, height: 920 } });
  page.setDefaultTimeout(8000);
  await page.route("**/*", (route) =>
    route.request().url() === "http://localhost/"
      ? route.fulfill({ contentType: "text/html", body: '<div id="root"></div>' })
      : route.abort(),
  );
  await page.goto("http://localhost/");
  await page.addScriptTag({ content: outputFiles[0].text });
  return { browser, page };
}

const cell = (page, key) => page.locator(`td[data-cell=${JSON.stringify(key)}]`);

// The selected row must show its own source file with one box per located cell.
async function checkSource(page, row, previews) {
  const files = row.files.map((index) => previews[index]).filter(Boolean);
  if (files.length !== 1) return 0;
  const [file] = files;
  if (!file.image) return 0;
  const image = page.locator("figure img");
  await page.waitForFunction(
    (name) => document.querySelector("figure img")?.getAttribute("alt") === name,
    file.name,
  );
  await image.evaluate((el) => el.decode());
  const boxes = await page
    .locator("figure button")
    .evaluateAll((items) => items.map((e) => [e.title, e.style.borderColor]))
    .then((items) => items.map(([title, color]) => [row.boxed.find((key) => title.startsWith(key + " ")) ?? title, color]));
  assert.deepEqual(boxes.map(([key]) => key).sort(), row.boxed, "原图上的框与数据不符");
  const red = boxes.filter(([, color]) => color === RED).map(([key]) => key).sort();
  assert.deepEqual(red, row.attention, "需人工处理的框没有标红，或标红了其他框");
  return boxes.length;
}

async function submitAnswer(page) {
  const confirm = page.locator("button[value=confirm]");
  await ((await confirm.count()) ? confirm : page.locator(".actions button")).first().click();
  await page.waitForFunction(() => window.submitted);
  return Object.values(await page.evaluate(() => window.submitted.answer))[0];
}

async function review(page, { item, keys, previews, ui, board }) {
  const show = () => page.evaluate((data) => window.review(data), { item, previews, ui });
  await show();
  await page.locator("form").waitFor();
  const pending = board.flatMap((row) => row.pending);
  const inputs = page.locator("td[data-cell] input");
  assert.equal(await inputs.count(), pending.length, "可修改的格与待确认的格数量不同");
  for (const key of pending)
    assert.equal(await cell(page, key).locator("input").count(), 1, `待确认的格 ${key} 不能修改`);
  let boxes = 0;
  const seen = new Set();
  for (const [index, row] of board.entries()) {
    if (board.length > 1) await page.locator("tbody tr").nth(index).locator("td").first().click();
    boxes += await checkSource(page, row, previews);
    row.files.forEach((file) => seen.add(file));
  }
  const screenshot = createHash("sha256").update(await page.screenshot({ fullPage: true })).digest("hex");
  const listed = new Map(keys.map((entry) => [entry.key, entry]));
  const answerName = Object.keys(item.interaction.schema?.properties ?? {}).find(
    (key) => item.interaction.schema.properties[key].additionalProperties?.type === "string",
  );
  const spec = item.interaction.schema?.properties?.[answerName] ?? {};
  const correctionsOnly = !spec.minProperties && !spec.required?.length;
  const known = (key) => correctionsOnly && listed.has(key) && "current" in listed.get(key);
  const checked = { edited: false, restored: false };
  if (pending.length) {
    // Edit and put back: an accepted reading is not sent as a correction.
    const key = pending[0];
    const field = cell(page, key).locator("input");
    const before = await field.inputValue();
    await field.fill("改动");
    assert.equal(await field.inputValue(), "改动", `待确认的格 ${key} 不能修改`);
    await field.fill(before);
    const answer = await submitAnswer(page);
    for (const other of pending) {
      const shown = String(listed.get(other)?.current ?? "");
      const initial = item.interaction.data.prefill?.[answerName]?.[other] ?? shown;
      if (known(other) && initial === shown)
        assert.ok(!Object.hasOwn(answer, other), `未改动的格 ${other} 被当成更正提交`);
      else assert.equal(answer[other], initial, `${other} 提交的值与页面不同`);
    }
    checked.restored = true;
    // Edit one cell of the last row that has one: only that cell changes.
    await show();
    const last = pending.at(-1);
    await cell(page, last).locator("input").fill("改动");
    const corrected = await submitAnswer(page);
    assert.equal(corrected[last], "改动", `${last} 的更正没有提交到该格`);
    for (const other of pending)
      if (other !== last && known(other) && !item.interaction.data.prefill?.[answerName])
        assert.ok(!Object.hasOwn(corrected, other), `更正 ${last} 时误提交了 ${other}`);
    checked.edited = true;
  }
  return {
    component: "RecordsReview",
    rows: board.length,
    files: previews.length,
    files_without_rows: previews.filter((_, index) => !seen.has(index)).length,
    pending: pending.length,
    read_only: board.reduce((n, row) => n + row.fields.length, 0) - pending.length,
    boxes,
    edit_restored: checked.restored,
    correction_only: checked.edited,
    screenshot_sha256: screenshot,
  };
}

// A text box cannot hold line breaks, and a hidden field is not on the page.
const typeable = (schema, value) =>
  schema?.type !== "string" || schema.enum || (value === value.trim() && !/[\r\n]/.test(value));

async function form(page, { contract, input, previews }) {
  await page.evaluate((value) => window.form(value), contract);
  await page.locator("form").first().waitFor();
  const properties = contract.input_schema?.properties ?? {};
  const required = contract.input_schema?.required ?? [];
  const compared = [];
  for (const [key, value] of Object.entries(input)) {
    const control = page.locator(`[name=${JSON.stringify("input:" + key)}]`);
    // A structured field shows its parts; the signed value is entered as JSON.
    const toggle = page.locator(`[data-json-toggle=${JSON.stringify("input:" + key)}]`);
    if (!(await control.count()) && (await toggle.count())) await toggle.click();
    if (!(await control.count()) || !typeable(properties[key], value)) continue;
    const kind = await control.evaluate((el) => (el.tagName === "SELECT" ? "select" : el.type));
    if (kind === "select") await control.selectOption(String(value));
    else if (kind === "checkbox") await control.setChecked(value === true);
    else await control.fill(typeof value === "object" ? JSON.stringify(value) : String(value));
    compared.push(key);
  }
  const skipped = Object.keys(input).filter((key) => !compared.includes(key));
  // A required field the page cannot hold leaves nothing to submit.
  if (skipped.some((key) => required.includes(key)))
    return { component: "ServiceWorkbench", submitted: false, not_on_page: skipped };
  if (previews.length)
    await page.locator("input[type=file]").setInputFiles(
      previews.map((file) => ({ name: file.name, mimeType: file.media_type, buffer: Buffer.from(file.data, "base64") })),
    );
  await page.locator("form button[type=submit]").first().click();
  await page.waitForFunction(() => window.submitted).catch(async () => {
    assert.fail("表单没有提交：" + (await page.locator("[role=alert]").allTextContents()).join("；"));
  });
  const sent = await page.evaluate(() => window.submitted);
  for (const key of compared) assert.deepEqual(sent.input[key], input[key], `字段 ${key} 提交的值与填写的不同`);
  const unset = Object.keys(properties).filter(
    (key) => properties[key].enum && !required.includes(key) && !(key in input),
  );
  for (const key of unset) assert.ok(!Object.hasOwn(sent.input, key), `未选择的可选项 ${key} 被提交了默认值`);
  assert.equal(sent.files.length, previews.length, "页面提交的文件数与选择的不同");
  return { component: "ServiceWorkbench", submitted: true, fields: compared, unset_choices: unset, not_on_page: skipped };
}

const body = [];
for await (const chunk of process.stdin) body.push(chunk);
const work = JSON.parse(Buffer.concat(body));
let session;
try {
  session = await open();
} catch (error) {
  reply({ started: false, problem: String(error?.message ?? error).split("\n")[0] });
  process.exit(1);
}
try {
  const evidence = work.review ? await review(session.page, work.review) : await form(session.page, work.form);
  reply({ started: true, evidence });
} catch (error) {
  reply({ started: true, problem: String(error?.message ?? error).split("\n")[0] });
  process.exitCode = 1;
} finally {
  await session.browser.close();
}
