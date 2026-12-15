// Targeted browser probe. Files are supplied only to the actual sandbox controls.
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { sessionBody } from "../support/host-session.mjs";
const require = createRequire(
  new URL("../../web/package.json", import.meta.url),
);
const { chromium } = require("playwright");
const [origin, project, folder, day = "2026-12-14", probe, hints, revision] =
  process.argv.slice(2);
const browser = await chromium.launch();
const page = await browser.newPage({ acceptDownloads: true });
page.setDefaultTimeout(probe && (hints || probe !== "reject") ? 75000 : 18000);
page.on("pageerror", (error) => console.error(error.message));
const errors = [];
let progress;
const timing = { day, project, probe, uploads: [] };
page.on("response", (r) => {
  if (
    r.url().endsWith("/rpc") &&
    r.request().postDataJSON()?.method === "material.commit" &&
    r.ok()
  )
    timing.uploads.push(Date.now());
});
page.on("response", async (response) => {
  if (response.url().endsWith("/rpc")) {
    const reply = await response.json().catch(() => null);
    if (reply?.result?.runtime?.steps) {
      progress = reply.result.runtime.steps.map((step) => [
        step.step,
        step.status,
        step.reason,
      ]);
    }
    if (reply?.error)
      errors.push([
        response.request().postDataJSON()?.method,
        reply.error.message,
      ]);
  }
});
const frame = page.frameLocator("iframe.domain-sandbox-frame");
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok(), "Loopback test session failed");
  await page.goto(
    origin +
      "/?domain=" +
      (hints === "multi" ? "stock-test" : "construction-daily") +
      "&project_id=" +
      encodeURIComponent(project),
  );
  // Recent Web Cores open the business directory first.
  const open = frame.getByRole("button", { name: /^进入/ });
  const enterReport = async () => {
    const field = frame.getByLabel("业务日");
    await open.or(field).first().waitFor({ timeout: 15000 });
    if (await open.isVisible()) await open.click();
    await field.waitFor({ timeout: 15000 });
  };
  await enterReport();
  const submit = frame.getByRole("button", { name: "生成报表" });
  const starts = [];
  page.on("request", (r) => {
    if (
      r.url().endsWith("/rpc") &&
      r.postDataJSON()?.method === "domain.workflow.start"
    )
      starts.push(r.postDataJSON().params.command_id);
  });
  if (probe !== "recover") {
    await frame.getByLabel("业务日").fill(day);
    if (probe === "invalid") await frame.getByLabel("修订号").fill(revision);
    const states = [];
    for (const name of hints === "multi"
      ? ["order", "delivery", "receipt"]
      : ["工程量", "人工"]) {
      if (hints === "hints") {
        const empty =
          "请上传" +
          name +
          "表（单位 " +
          (name === "工程量" ? "m3" : "h") +
          "）";
        await frame.getByText(empty, { exact: true }).waitFor();
        states.push(empty);
      }
      await frame
        .getByLabel("上传 " + name)
        .setInputFiles(resolve(folder, name + ".xlsx"));
      if (hints === "hints") {
        const selected = name + "表：" + name + ".xlsx";
        await frame.getByText(selected, { exact: true }).waitFor();
        states.push(selected);
      }
    }
    if (probe === "template") {
      const picker = frame.getByLabel("上传 空白模板", { exact: true });
      const mismatch = frame.getByText("模板与已确认版本不同。", {
        exact: true,
      });
      await picker.setInputFiles(resolve(folder, "异版.xlsx"));
      await mismatch.waitFor();
      assert(await submit.isDisabled());
      assert.equal(
        starts.length,
        0,
        "A mismatched template cannot start a batch",
      );
      await picker.setInputFiles(resolve(folder, "模板.xlsx"));
      await mismatch.waitFor({ state: "hidden" });
    }
    if (states.length) {
      const { writeFile } = await import("node:fs/promises");
      await writeFile(
        resolve(folder, "upload-labels.json"),
        JSON.stringify(states),
      );
      await page.screenshot({
        path: resolve(folder, "selected.png"),
        fullPage: true,
      });
    }
    if (probe === "reject") {
      await frame.getByLabel("业务日").fill("2026-11-01");
      await submit.click();
      const rejected = frame.getByRole("alert");
      await rejected.waitFor();
      timing.rejected_reason = await rejected.innerText();
      assert.match(timing.rejected_reason, /业务日期与报表日不一致/);
      assert.equal(starts.length, 1);
      assert.equal(
        await frame.getByRole("button", { name: /下载 report-/ }).count(),
        0,
      );
      await frame.getByLabel("业务日").fill(day);
    }
    timing.valid_submit = Date.now();
    if (probe === "reject") await submit.dblclick();
    else await submit.click();
  }
  if (probe === "invalid") {
    const { writeFile } = await import("node:fs/promises");
    const alert = frame.getByRole("alert");
    await alert.waitFor();
    const reason = await alert.innerText();
    assert(reason.includes(hints), reason);
    assert.equal(starts.length, 1);
    assert.equal(
      await frame.getByRole("button", { name: /下载 report-/ }).count(),
      0,
    );
    await writeFile(
      resolve(folder, "rejection.json"),
      JSON.stringify({
        ...timing,
        starts,
        reason,
        revision: Number(revision),
        rejected: Date.now(),
        progress,
      }),
    );
  } else {
    const save = frame.getByRole("button", {
      name: "下载 report-" + day + ".xlsx",
    });
    await save.waitFor();
    timing.download_available = Date.now();
    if (probe === "interrupt") {
      let received = 0;
      page.on("request", (r) => {
        if (
          r.url().endsWith("/rpc") &&
          r.postDataJSON()?.method === "material.received"
        )
          received++;
      });
      await page.route(
        "**/materials/content",
        (route) => route.abort("connectionreset"),
        { times: 1 },
      );
      await save.click();
      await frame.getByRole("alert").waitFor();
      assert.equal(received, 0, "No receipt after an interrupted transfer");
      await page.route(
        "**/materials/content",
        async (route) => {
          const response = await route.fetch();
          const body = await response.body();
          body[body.length - 1] ^= 1;
          await route.fulfill({ response, body });
        },
        { times: 1 },
      );
      await save.click();
      await frame.getByText(/文件未收全或摘要不符/).waitFor();
      assert.equal(received, 0, "No receipt after corrupted bytes");
      await page.route("**/rpc", (route) =>
        route.request().postDataJSON()?.method === "material.received"
          ? route.abort("connectionfailed")
          : route.continue(),
      );
      const original = page.waitForEvent("download");
      await save.click();
      await (await original).saveAs(resolve(folder, "without-receipt.xlsx"));
      await frame.getByRole("alert").waitFor();
      assert.equal(received, 1);
      assert.equal(
        await frame.getByText("浏览器已收齐并核验文件。").count(),
        0,
      );
      assert.equal(starts.length, 1);
      console.log(
        "PASS interrupted and corrupted bytes rejected, receipt intentionally lost after download",
      );
    } else {
      const download = page.waitForEvent("download");
      const receipt = page.waitForResponse(
        (response) =>
          response.url().endsWith("/rpc") &&
          response.request().postDataJSON()?.method === "material.received",
      );
      await save.click();
      const acknowledged = await receipt;
      assert.equal((await acknowledged.json()).error, undefined);
      if (hints) {
        const { writeFile } = await import("node:fs/promises");
        const { reference, project_id } = acknowledged
          .request()
          .postDataJSON().params;
        assert.equal(project_id, project);
        assert.equal(reference.name, "report-" + day + ".xlsx");
        if (probe === "reject")
          assert.equal(
            starts.length,
            2,
            "One rejected day and one corrected batch after double click",
          );
        await writeFile(
          resolve(folder, "receipt.json"),
          JSON.stringify({ project_id, reference, starts }),
        );
      }
      await (await download).saveAs(resolve(folder, "rendered.xlsx"));
      timing.saved = Date.now();
      if (hints) {
        const { writeFile } = await import("node:fs/promises");
        const last = timing.uploads.at(-1);
        await writeFile(
          resolve(folder, "timing.json"),
          JSON.stringify({
            ...timing,
            // A rejected attempt and subsequent correction are included in this span.
            elapsed_from_upload_ms: last ? timing.saved - last : null,
            elapsed_from_submit_ms: timing.valid_submit
              ? timing.saved - timing.valid_submit
              : null,
          }),
        );
      }
      await frame.getByText("浏览器已收齐并核验文件。").waitFor();
      if (probe === "reject") {
        await submit.click();
        await frame
          .getByText("已完成制表和回读。请在下方核对并下载。")
          .waitFor();
        assert.equal(await save.count(), 1);
      }
      await page.reload();
      await enterReport();
      await save.waitFor();
      assert.equal(await save.count(), 1);
      if (probe === "recover")
        assert.equal(starts.length, 0, "Recovery must reuse the saved output");
    }
  }
  assert.equal(errors.length, 0, JSON.stringify(errors));
} catch (error) {
  console.error(
    "Browser:",
    (await page.locator("body").innerText()).slice(-1000),
  );
  console.error(
    "Frame:",
    await frame
      .locator("body")
      .innerText({ timeout: 700 })
      .catch(() => "missing"),
  );
  console.error("Errors:", errors.slice(-5));
  console.error("Workflow:", progress);
  throw error;
} finally {
  await browser.close();
}
