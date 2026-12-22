// Render only the trusted platform component in a browser with no network,
// session, service token or candidate code. The signed answer stays in Python.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { join } from "node:path";
import { createHash } from "node:crypto";
const root = process.env.DEVDESK_TRIAL_WEB_ROOT;
const require = createRequire(join(root, "package.json"));
const body = [];
for await (const chunk of process.stdin) body.push(chunk);
const { item, preview, keys: pending, ui, contract, input } = JSON.parse(Buffer.concat(body));
const { outputFiles } = require("esbuild").buildSync({
  stdin: {
    resolveDir: root,
    loader: "tsx",
    contents: `
import {createRoot} from "react-dom/client";
import {ServiceWorkbench} from "./src/kit/ServiceWorkbench";
window.form = (contract) => {
  const request=async (method,p)=>{
    if(method==="service.describe")return contract;
    if(method==="bridge.service.upload")return {file_id:"preview"};
    if(method==="service.submit"){window.previewInput=p.input;return {request_id:"preview"};}
    if(method==="service.list_requests")return {items:[]};
    throw Error("no live connections in preview");
  };
  createRoot(document.getElementById("form")).render(
    <ServiceWorkbench request={request} projectId="preview" service={contract.id} version={contract.version} />);
};
import {RecordsReview} from "./src/kit/ServiceViews";
window.render = ({item,preview,ui}) => {
  const request = async (method,p) => {
    if (method !== 'bridge.service.preview' || p.file_id !== preview.file_id) throw Error('unexpected file');
    return {media_type:preview.media_type,bytes:Uint8Array.from(atob(preview.data), c=>c.charCodeAt(0))};
  };
  createRoot(document.getElementById("root")).render(
    <RecordsReview item={item} request={request} scope={{}} labels={{}} ui={ui} busy={false}
      submit={async value=>{window.submitted=value}} />);
};`,
  },
  write: false,
  bundle: true,
  jsx: "automatic",
  define: { "process.env.NODE_ENV": '"production"' },
});
const browser = await require("playwright").chromium.launch({
  executablePath: process.env.DEVDESK_TRIAL_BROWSER_BIN,
});
try {
  const page = await browser.newPage({
    viewport: { width: 1520, height: 920 },
  });
  page.setDefaultTimeout(8000);
  await page.route("**/*", (route) =>
    route.request().url() === "http://localhost/"
      ? route.fulfill({
          contentType: "text/html",
          body: '<div id="root"></div><div id="form"></div>',
        })
      : route.abort(),
  );
  await page.goto("http://localhost/");
  await page.addScriptTag({ content: outputFiles[0].text });
  await page.evaluate((data) => window.render(data), { item, preview, ui });
  await page
    .locator("figure img")
    .first()
    .evaluate((el) => el.decode());
  const colors = await page
    .locator("figure button")
    .evaluateAll((items) => items.map((e) => e.style.borderColor));
  const red = colors.filter((c) => c === "rgb(217, 48, 37)").length;
  const green = colors.filter((c) => c === "rgb(30, 142, 62)").length;
  const { [pending]: keys, cells } = item.interaction.data;
  const fields = page.locator("table input");
  assert.equal(await page.locator("td[data-cell]").count(), cells.length);
  assert.equal(red, keys.length);
  assert.equal(green, cells.length - red);
  assert.equal(await fields.count(), red);
  const screenshot = createHash("sha256")
    .update(await page.screenshot({ fullPage: true }))
    .digest("hex");
  if (red) {
    const first = fields.first(),
      value = await first.inputValue();
    await first.fill("edit");
    assert.equal(await first.inputValue(), "edit");
    await first.fill(value);
    await page.locator("button[value=confirm]").click();
    await page.waitForFunction(() => window.submitted);
    const answer = await page.evaluate(() => window.submitted.answer);
    const map = Object.values(answer)[0];
    const spec = item.interaction.schema.properties[Object.keys(answer)[0]];
    for (const key of keys) {
      const current = String(key.current ?? "");
      const initial =
        item.interaction.data.prefill?.[Object.keys(answer)[0]]?.[key.key] ??
        current;
      if (
        "current" in key &&
        initial === current &&
        !spec.minProperties &&
        !spec.required?.length
      )
        assert(!Object.hasOwn(map, key.key));
      else assert.equal(map[key.key], initial);
    }
  }
  // A signed empty request must remain empty. In particular the first
  // optional enum option may not silently turn into an explicit command.
  let emptyInputVerified = false;
  if (
    input &&
    Object.keys(input).length === 0 &&
    !contract.input_schema?.required?.length &&
    contract.max_files > 0
  ) {
    await page.evaluate((value) => window.form(value), contract);
    await page.locator("#form input[type=file]").setInputFiles({
      name: `preview.${preview.media_type.split("/")[1]}`,
      mimeType: preview.media_type,
      buffer: Buffer.from(preview.data, "base64"),
    });
    await page.locator("#form form button[type=submit]").first().click();
    await page.waitForFunction(() => window.previewInput);
    assert.deepEqual(await page.evaluate(() => window.previewInput), {});
    emptyInputVerified = true;
  }
  process.stdout.write(
    JSON.stringify({
      empty_input_verified: emptyInputVerified,
      component: "RecordsReview",
      red,
      green,
      edit_restored: red > 0,
      screenshot_sha256: screenshot,
    }),
  );
} finally {
  await browser.close();
}
