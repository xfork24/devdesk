// Launch the existing rule revision after checking the original workbook and files.
// This driver never approves decisions or supplies holdout workbooks.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { chromium } from "../../../web/node_modules/playwright/index.mjs";
import { sessionBody } from "../../support/host-session.mjs";

const [origin, out] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:[1-9]\d*$/);
const {
  scope,
  draft,
  public: folder,
  documents,
  day,
} = JSON.parse(readFileSync(join(out, "submission.json")));
const prior = JSON.parse(draft.data.previous);
assert.equal(prior.category, "rule");
assert.equal(draft.data.destination, "");
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1480, height: 1120 } });
page.setDefaultTimeout(45000);
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const record = (name, value) =>
  writeFileSync(join(out, name + ".json"), JSON.stringify(value, null, 2), {
    mode: 0o600,
    flag: "wx",
  });
function rpc(name, match = () => true) {
  return page
    .waitForResponse((r) => {
      if (r.url() !== origin + "/rpc") return false;
      const req = r.request().postDataJSON();
      return req.method === name && match(req.params);
    })
    .then(async (r) => {
      const reply = await r.json();
      assert(!reply.error, JSON.stringify(reply.error));
      return {
        request: r.request().postDataJSON().params,
        result: reply.result,
      };
    });
}
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  const query = new URLSearchParams({
    domain: "domain-onboarding",
    project_id: scope.project_id,
  });
  await page.goto(origin + "/?" + query);
  const headline = draft.data.title + " · " + draft.data.day;
  // Do not choose arbitrarily among two still-pending drafts with the same title.
  const controls = frame
    .getByRole("button", { name: "核对关联修订", exact: true })
    .locator("..")
    .filter({ hasText: headline });
  await controls.first().waitFor();
  assert.equal(await controls.count(), 1);
  await controls
    .getByRole("button", { name: "核对关联修订", exact: true })
    .click();
  await frame
    .getByText("关联原成品 " + prior.workbook + " · 摘要 " + prior.sha256, {
      exact: true,
    })
    .waitFor();
  assert.equal(
    await frame.getByLabel("事项名称").inputValue(),
    draft.data.title,
  );
  assert.equal(
    await frame.getByLabel("平时怎么做").inputValue(),
    draft.data.request,
  );
  await frame.getByLabel("示例业务日").fill(day);
  for (const [label, file] of [
    ["第一份输入", "工程量.xlsx"],
    ["第二份输入", "人工.xlsx"],
    ["空白模板（可选）", "试点模板.xlsx"],
    ["成品样例、图片和说明", "预期日报.xlsx"],
  ]) {
    const ack = rpc("material.commit");
    await frame
      .getByLabel(label, { exact: true })
      .setInputFiles(join(folder, file));
    const { result } = await ack;
    assert.equal(result.sha256, documents[file]);
    assert.equal(result.project_id, scope.project_id);
  }
  await frame.getByRole("button", { name: "检查材料", exact: true }).click();
  await frame.getByText("查看识别的内容和位置").first().waitFor();
  await page.screenshot({ path: join(out, "review.png"), fullPage: true });
  const edits = [];
  await page.route("**/rpc", async (route) => {
    const { method, params: p } = route.request().postDataJSON();
    if (method === "domain.workflow.start") {
      if (
        edits.length !== 1 ||
        p.entity_id !== draft.id ||
        p.project_id !== scope.project_id ||
        p.epoch !== scope.domain_epoch ||
        !p.work_configuration_ref
      )
        return route.abort();
      edits.push(method);
    } else if (method === "domain.entity.put") {
      if (p.type_ref === "domain-onboarding.matter:1") {
        const body = p.data;
        if (
          edits.length ||
          p.entity_id !== draft.id ||
          p.project_id !== scope.project_id ||
          p.expected_revision !== draft.revision ||
          !p.require_unstarted ||
          body.destination ||
          body.title !== draft.data.title ||
          body.previous !== draft.data.previous ||
          body.request !== draft.data.request ||
          body.day !== day ||
          body.materials.length !== 3 ||
          body.references.length !== 1 ||
          [...body.materials, ...body.references].some(
            (file, i) => file.sha256 !== Object.values(documents)[i],
          )
        )
          return route.abort();
        edits.push(method);
      } else if (
        edits.length !== 2 ||
        p.type_ref !== "domain-onboarding.tracking:1" ||
        p.data.matter !== draft.id
      )
        return route.abort();
    }
    return route.continue();
  });
  const changed = rpc("domain.entity.put", (p) => p.entity_id === draft.id);
  const start = rpc("domain.workflow.start", (p) => p.entity_id === draft.id);
  const linked = rpc(
    "domain.entity.put",
    (p) => p.type_ref === "domain-onboarding.tracking:1",
  );
  await frame
    .getByRole("button", { name: "确认提交关联修订", exact: true })
    .click();
  const [matter, launch, link] = await Promise.all([changed, start, linked]);
  assert.equal(link.request.data.execution, launch.result.execution_id);
  assert.equal(matter.result.revision, launch.request.expected_revision);
  record("case", {
    root: launch.result.execution_id,
    scope,
    owner: draft.id,
    launch: launch.request,
    data: matter.request.data,
  });
  record("tracking", link.result);
  await page.screenshot({ path: join(out, "submitted.png"), fullPage: true });
} catch (error) {
  await page
    .screenshot({ path: join(out, "failure.png"), fullPage: true })
    .catch(() => {});
  throw error;
} finally {
  await browser.close();
}
