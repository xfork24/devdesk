// Trusted SDK driver. Only the local disposable Host created by trial.py
// receives this one-use bootstrap credential. The domain iframe never sees it.
import assert from "node:assert/strict";
import { readFile, rm } from "node:fs/promises";
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";

const body = [];
for await (const chunk of process.stdin) body.push(chunk);
const { origin, token, project, domain, day, inputs, original, rows } =
  JSON.parse(Buffer.concat(body));
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
const { chromium } = await import(
  pathToFileURL(process.env.DEVDESK_TRIAL_PLAYWRIGHT).href
);
const browser = await chromium.launch({
  executablePath: process.env.DEVDESK_TRIAL_BROWSER_BIN,
});
try {
  const page = await browser.newPage({ acceptDownloads: true });
  page.setDefaultTimeout(45000);
  const login = await page.request.post(origin + "/session", {
    data: { access_token: token },
  });
  assert(login.ok());
  const url = new URL("/", origin);
  url.searchParams.set("domain", domain);
  url.searchParams.set("project_id", project);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  const entry = (n) =>
    frame.getByRole("listitem").filter({ hasText: day + " · 第 " + n + " 版" });
  const starts = [];
  const results = [];
  const rpc = (method) =>
    page.waitForResponse(
      (r) =>
        r.url() === origin + "/rpc" &&
        r.request().postDataJSON()?.method === method,
    );
  page.on("request", (r) => {
    if (r.url() !== origin + "/rpc") return;
    const call = r.postDataJSON();
    if (call.method === "domain.workflow.start")
      starts.push(call.params.command_id);
  });
  async function download(button, to) {
    const file = page.waitForEvent("download");
    await button.click();
    await (await file).saveAs(to);
    const sha = createHash("sha256")
      .update(await readFile(to))
      .digest("hex");
    if (!to.endsWith("-result.xlsx")) await rm(to);
    return sha;
  }
  async function checkVersion(n, expected) {
    const row = entry(n);
    const result = await download(
      row.getByRole("button", {
        name: "下载 report-" + day + ".xlsx",
        exact: true,
      }),
      n + "-result.xlsx",
    );
    await row.getByText("查看计算依据", { exact: true }).click();
    for (const [i, input] of expected.entries()) {
      const block = row
        .locator("details div")
        .filter({ hasText: "来源文件 " + input.name + " · " + input.sha256 });
      const button = block.getByRole("button", {
        name: "下载 " + input.name,
        exact: true,
      });
      assert.equal(
        await download(button, n + "-source-" + i + ".xlsx"),
        input.sha256,
      );
    }
    return result;
  }

  // A fresh project may open on its business directory. Keep direct-entry
  // report packages compatible and choose only an unambiguous report.
  async function enterReport() {
    const dayField = frame.getByLabel("业务日");
    const open = frame.getByRole("button", { name: /^进入/ });
    await open.or(dayField).first().waitFor();
    if (!(await dayField.isVisible())) await open.click();
    await dayField.waitFor();
  }
  await page.goto(url.href);
  await enterReport();
  for (const item of inputs) {
    const { revision, files } = item;
    const submit = frame.getByRole("button", { name: "生成报表", exact: true });
    await entry(revision - 1)
      .getByText("更正本日数据", { exact: true })
      .click();
    assert.equal(await frame.getByLabel("业务日").inputValue(), day);
    assert.equal(
      await frame.getByLabel("修订号").inputValue(),
      String(revision),
    );
    const pickers = frame.locator('input[type="file"]');
    for (let i = 0; i < files.length; i++) {
      const receipt = rpc("material.commit");
      await pickers.nth(i).setInputFiles(files[i].name);
      assert.equal(
        (await (await receipt).json()).result.sha256,
        files[i].sha256,
      );
      if (i === 0) assert(await submit.isDisabled());
    }
    const started = rpc("domain.workflow.start");
    await submit.dblclick();
    const { execution_id, owner_id } = (await (await started).json()).result;
    assert(execution_id && owner_id);
    const proof = { revision, execution_id, owner_id };
    if (item.reject) {
      const reason = frame.getByRole("alert");
      await reason.waitFor();
      assert.match(await reason.innerText(), /业务日期与报表日不一致/);
      proof.rejected = "业务日期与报表日不一致";
    } else {
      await entry(revision)
        .getByText("更正本日数据", { exact: true })
        .waitFor();
      await entry(revision - 1)
        .getByText("已由第 " + revision + " 版替代。", { exact: false })
        .waitFor();
    }
    results.push(proof);
  }
  await page.reload();
  await enterReport();
  await entry(4).getByText("更正本日数据", { exact: true }).waitFor();
  assert.equal(await entry(5).count(), 0);
  assert.equal(starts.length, 3);
  assert.equal(new Set(starts).size, 3);
  assert.equal(await checkVersion(1, original.inputs), original.sha256);
  for (const [i, proof] of results.slice(0, 2).entries())
    proof.sha256 = await checkVersion(proof.revision, inputs[i].files);
  process.stdout.write(JSON.stringify({ rows, results }));
} finally {
  await browser.close();
}
