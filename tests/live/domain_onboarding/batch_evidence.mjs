// Black-box check against the selected candidate, without invoking the worker directly.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { sessionBody } from "../../support/host-session.mjs";
const require = createRequire(
  new URL("../../../web/package.json", import.meta.url),
);
const { chromium } = require("playwright");
const [origin, project, dir, day, probe] = process.argv.slice(2);
assert([undefined, "settlement"].includes(probe));
const browser = await chromium.launch();
const page = await browser.newPage({ acceptDownloads: true });
const frame = page.frameLocator("iframe.domain-sandbox-frame");
page.setDefaultTimeout(probe === "settlement" ? 95000 : 45000);
const results = [];
const starts = [];
const history = [];
const concurrentStarts = [];
if (probe === "settlement") {
  // Replay one successful browser request while its first copy is still
  // in flight. Use the same cookie, body and command key for both requests.
  await page.route("**/rpc", async (route) => {
    const request = route.request();
    if (request.method() !== "POST") return route.continue();
    const rpc = request.postDataJSON();
    if (rpc?.method !== "domain.workflow.start" || results.length !== 0)
      return route.continue();
    const responses = await Promise.all([route.fetch(), route.fetch()]);
    const ids = await Promise.all(
      responses.map(async (r) => (await r.json()).result?.execution_id),
    );
    concurrentStarts.push({ command: rpc.params.command_id, ids });
    return route.fulfill({ response: responses[0] });
  });
}
const url =
  origin +
  "/?domain=construction-daily&project_id=" +
  encodeURIComponent(project);
page.on("request", (r) => {
  if (
    r.url().endsWith("/rpc") &&
    r.postDataJSON()?.method === "domain.workflow.start"
  )
    starts.push(r.postDataJSON().params.command_id);
});
page.on("response", async (resp) => {
  if (
    !resp.url().endsWith("/rpc") ||
    resp.request().postDataJSON()?.method !== "query.domain.workflow"
  )
    return;
  const data = (await resp.json().catch(() => null))?.result;
  if (data?.runtime?.steps) history.push(data.runtime);
});
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  const save = frame.getByRole("button", { name: /下载 report-/ });
  const submit = frame.getByRole("button", { name: "生成报表" });
  const names = [
    "missing",
    "formula",
    "negative",
    "date",
    "unit",
    "hidden",
    "empty",
    "unpaired",
    "zero",
    "correct",
    "revised",
  ];
  const expected = [
    "为空",
    "公式",
    "负值",
    "日期",
    "单位",
    "隐藏",
    "明细",
    "缺失",
    "分母为零",
  ];
  const schedule =
    probe === "settlement"
      ? JSON.parse(await readFile(resolve(dir, "batches.json"), "utf8"))
      : Object.fromEntries(names.map((name, i) => [name, expected[i]]));
  const approved = [];
  for (const [i, name] of Object.keys(schedule).entries()) {
    assert(/^[a-z-]+$/.test(name));
    const failure = schedule[name];
    await page.goto(url);
    await frame.getByLabel("业务日").fill(day);
    await frame.getByLabel("修订号").fill(String(i + 1));
    const folder = resolve(dir, name);
    for (const label of ["工程量", "人工"]) {
      await frame
        .getByLabel("上传 " + label)
        .setInputFiles(resolve(folder, label + ".xlsx"));
      await frame
        .getByText(label + "表：" + label + ".xlsx", { exact: true })
        .waitFor();
      if (label === "工程量") assert(await submit.isDisabled());
    }
    const opened = page.waitForResponse(
      (r) =>
        r.url().endsWith("/rpc") &&
        r.request().postDataJSON()?.method === "domain.workflow.start",
    );
    await submit.evaluate((b) => {
      b.click();
      b.click();
    });
    const job = (await (await opened).json()).result;
    assert(job?.execution_id);
    if (probe === "settlement" && name === "correct") {
      assert(concurrentStarts.length > 0);
      for (const copy of concurrentStarts)
        assert.deepEqual(copy.ids, [job.execution_id, job.execution_id]);
    }
    const row = {
      name,
      revision: i + 1,
      root: job.execution_id,
      owner: job.owner_id,
    };
    if (failure) {
      const alert = frame.getByRole("alert");
      await alert.waitFor();
      row.message = await alert.innerText();
      assert(row.message.includes(failure), row.message);
    } else {
      approved.push(row);
    }
    if (approved.length) {
      await save.nth(approved.length - 1).waitFor();
      assert.equal(await save.count(), approved.length);
      const buttons =
        probe === "settlement"
          ? [approved.at(-1), ...(name === "revised" ? [approved[0]] : [])].map(
              (s) =>
                frame
                  .getByRole("listitem")
                  .filter({ hasText: day + " · 第 " + s.revision + " 版 · " })
                  .getByRole("button", { name: /下载 report-/ }),
            )
          : await save.all();
      const hashes = [];
      for (const b of buttons) {
        const received = page.waitForResponse(
          (r) =>
            r.url().endsWith("/rpc") &&
            r.request().postDataJSON()?.method === "material.received",
        );
        const pending = page.waitForEvent("download");
        await b.click();
        const ack = await received;
        const { reference, project_id } = ack.request().postDataJSON().params;
        assert.equal(project_id, project);
        assert(!(await ack.json()).error);
        const another = await fetch(origin + "/materials/content", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ project_id, reference }),
        });
        assert(
          [401, 403].includes(another.status),
          "uncredentialed content " + another.status,
        );
        await (
          await pending
        ).saveAs(resolve(folder, reference.sha256 + ".xlsx"));
        hashes.push(reference.sha256);
        row.unauthenticated = another.status;
        (row.downloads ??= []).push({
          id: reference.material_id,
          sha256: reference.sha256,
          bytes: reference.size,
        });
      }
      row.hashes = hashes;
    } else assert.equal(await save.count(), 0);
    const complete = () =>
      history.filter(
        (v) => v.root_instance_id === row.root && v.status !== "running",
      );
    const until = Date.now() + 12000;
    while (!complete().length && Date.now() < until)
      await new Promise((resolve) => setTimeout(resolve, 80));
    const runs = complete();
    row.status = runs.at(-1)?.status;
    const steps = runs.at(-1)?.steps ?? [];
    const step = failure
      ? steps.find((s) => s.status === "failed" && s.reason === row.message)
      : steps.at(-1);
    row.step = step?.id;
    row.outputs = step?.outputs;
    row.error = step?.failure;
    if (failure) {
      assert.equal(row.status, "failed");
      assert.equal(row.error.effect, "not_applied");
      assert.equal(row.error.kind, "business");
      assert.equal(Object.keys(row.outputs).length, 0);
    } else assert.equal(row.status, "completed");
    assert.equal(new Set(starts).size, i + 1);
    results.push(row);
    console.log(name, row.status, row.message ?? row.hashes);
    await writeFile(
      resolve(dir, "browser.json"),
      JSON.stringify({ project, starts, results, concurrentStarts }, null, 2),
    );
  }
} catch (error) {
  console.error(
    (
      await frame
        .locator("body")
        .innerText({ timeout: 1200 })
        .catch(() => "")
    ).slice(-540),
  );
  console.error(starts.length, history.at(-1)?.status);
  throw error;
} finally {
  await browser.close();
}
