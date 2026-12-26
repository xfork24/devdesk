// Only the synthetic package created by tests/entrypoints/onboarding_web.py.
// Never grant a confirmation outside the fresh project and expected actions.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { operationCall } from "../support/service-operation.ts";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { sessionBody } from "../../support/host-session.mjs";
const require = createRequire(
  new URL("../../../web/package.json", import.meta.url),
);
const { chromium } = require("playwright");
const [origin, project, folder, stage] = process.argv.slice(2);
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
assert.match(project, /^[a-f0-9-]{36}$/);
assert.match(process.env.DEVDESK_TEST_RUN ?? "", /^[a-f0-9]{32}$/);
assert.match(folder, /\/upgrade-live\/signatures-[\w-]+$/);
const browser = await chromium.launch();
const page = await browser.newPage({
  acceptDownloads: true,
  viewport: { width: 1440, height: 1080 },
});
page.setDefaultTimeout(45000);
const frame = page.frameLocator("iframe.domain-sandbox-frame");
const errors = [];
const materialRequests = [];
const confirmations = [];
const receipts = [];
let active;
page.on("dialog", async (dialog) => {
  try {
    const [label, method, ...lines] = dialog.message().split("\n");
    assert.equal(label, "授权领域操作");
    assert.equal(method, "");
    const action = lines.shift();
    assert.equal(action, active);
    const command = JSON.parse(lines.join("\n"));
    assert.equal(command.project_id, project);
    if (action === "workflow.step.confirm") {
      assert.equal(
        command.payload.step,
        ["requirements", "acceptance", "release"][
          confirmations.filter((m) => m !== "workflow.release.holdout").length
        ],
      );
      assert.ok(command.payload.outputs.result);
    } else if (stage === "withdraw") {
      assert.equal(action, "workflow.release.withdraw");
      assert.ok(command.confirmation_id && command.root && command.output);
      assert.equal(command.reason, "合成数据试验，调整交接口径。");
      writeFileSync(
        resolve(folder, "withdraw-command.json"),
        JSON.stringify(command),
      );
    } else if (stage === "correction") {
      assert.equal(action, "workflow.release.feedback");
      assert.equal(command.category, "rule");
      assert.equal(command.description, "按楼栋拆分汇总。合成样本联调。");
      writeFileSync(
        resolve(folder, "feedback-command.json"),
        JSON.stringify(command),
      );
    } else assert.equal(action, "workflow.release.holdout");
    confirmations.push(action);
    await dialog.accept();
  } catch (error) {
    errors.push(error.message);
    await dialog.dismiss();
  }
});
page.on("pageerror", (error) => errors.push(error.message));
page.on("response", async (response) => {
  if (!response.url().endsWith("/rpc")) return;
  const message = await response.json().catch(() => null);
  const request = operationCall(response.request());
  if (request?.method?.startsWith("material.")) {
    materialRequests.push([request.method, response.status()]);
  }
  if (
    message?.error &&
    message?.error?.data?.code !== "operator_confirmation_required"
  ) {
    errors.push([request.method, message.error.message]);
  }
  if (
    message?.result &&
    [
      "workflow.step.confirm",
      "workflow.release.holdout",
      "workflow.release.feedback",
      "workflow.release.withdraw",
    ].includes(request.method)
  ) {
    receipts.push(request.method);
  }
});
const button = (name) => frame.getByRole("button", { name, exact: true });
async function verifyManager() {
  await page.waitForURL(
    (url) =>
      url.searchParams.get("tab") === "execution" &&
      url.searchParams.get("detail") === "manager" &&
      !!url.searchParams.get("root"),
  );
  await button("补充与确认").waitFor();
  assert.equal(await frame.getByLabel("事项名称").isVisible(), false);
  assert.equal(await frame.getByRole("tab", { name: "角色讨论" }).count(), 0);
}
async function submit(label, method = "workflow.step.confirm") {
  active = method;
  const ack = page.waitForResponse(
    async (r) =>
      r.url().endsWith("/rpc") &&
      operationCall(r.request())?.method === method &&
      operationCall(r.request())?.operator_confirmed === true,
  );
  await button(label).click();
  const response = await (await ack).json();
  assert(!response.error, JSON.stringify(response.error));
  console.log("Authorized isolated fixture", label);
  active = null;
}
async function upload(label, group, name) {
  // File selection does not wait for an enabled control. The legacy page
  // disables its pickers while opening the project or processing a workbook.
  const picker = frame
    .getByLabel(label, { exact: true })
    .and(frame.locator('input[type="file"]:enabled'));
  await picker.waitFor({ state: "attached" });
  const buffer = readFileSync(resolve(folder, group, name));
  const sealed = page.waitForResponse(
    (r) =>
      r.url().endsWith("/rpc") &&
      operationCall(r.request())?.method === "material.commit",
  );
  await picker.setInputFiles({
    name,
    buffer,
    mimeType:
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  });
  const response = await (await sealed).json();
  assert(!response.error, JSON.stringify(response.error));
  assert.equal(response.result.project_id, project);
  assert.equal(response.result.name, name);
  const digest = createHash("sha256").update(buffer).digest("hex");
  assert.equal(response.result.sha256, digest);
  // The iframe applies the receipt after the parent gets the RPC response.
  await frame.getByTitle(digest, { exact: true }).waitFor();
}
async function download(label, group) {
  const ready = page.waitForEvent("download");
  await button(label).first().click();
  await (await ready).saveAs(resolve(folder, group, "rendered.xlsx"));
}
async function screenshot(name) {
  await page.screenshot({ path: resolve(folder, name + ".png") });
}
try {
  const login = await page.request.post(origin + "/session", {
    headers: { "content-type": "application/json" },
    data: await sessionBody(origin),
  });
  assert(login.ok());
  await page.goto(
    origin +
      "/?domain=" +
      (stage === "correction" ? "construction-daily" : "domain-onboarding") +
      "&project_id=" +
      encodeURIComponent(project),
  );
  if (stage === "approve" || stage === "withdraw") {
    await frame.getByLabel("事项名称").fill("模拟日报接入");
    await frame.getByLabel("接入目标").selectOption("report");
    await frame.getByLabel("示例业务日").fill("2026-12-14");
    await frame
      .getByLabel("平时怎么做")
      .fill("按项目工区汇总工程量和工时，再除算工效。合成数据仅供隔离联调。");
    await upload("第一份输入", "public", "工程量.xlsx");
    await upload("第二份输入", "public", "人工.xlsx");
    await button("检查材料").click();
    await frame.getByText("查看识别的内容和位置").waitFor();
    if (stage === "withdraw") {
      // Lose the launch response only after the Host has accepted the request.
      // The existing matter must be recoverable after a full page reload.
      const launches = [];
      let committed;
      const dropLaunch = async (route) => {
        const body = operationCall(route.request());
        if (body?.method !== "domain.workflow.start") return route.continue();
        launches.push(body.params.command_id);
        if (committed) return route.continue();
        const response = await route.fetch();
        const rpc = await response.json();
        assert(!rpc.error, JSON.stringify(rpc.error));
        committed = rpc.result.execution_id;
        assert(committed);
        await route.abort("connectionreset");
      };
      await page.route("**/rpc", dropLaunch);
      const lost = page.waitForEvent("requestfailed", {
        predicate: (req) =>
          req.url().endsWith("/rpc") &&
          operationCall(req)?.method === "domain.workflow.start",
      });
      await button("提交给业务分析师").click();
      await lost;
      await page.reload();
      const linked = page.waitForResponse((response) => {
        if (!response.url().endsWith("/rpc")) return false;
        const rpc = operationCall(response.request());
        return (
          rpc?.method === "domain.entity.put" &&
          rpc.params.type_ref === "domain-onboarding.tracking:1"
        );
      });
      await button("继续提交").dblclick();
      const receipt = await linked;
      assert.equal(
        operationCall(receipt.request()).params.data.execution,
        committed,
      );
      assert(!(await receipt.json()).error);
      await page.unroute("**/rpc", dropLaunch);
      assert.equal(launches.length, 1);
      writeFileSync(
        resolve(folder, "recovered-launch.json"),
        JSON.stringify({ committed, launches }),
      );
    } else {
      await button("提交给业务分析师").click();
    }
    await verifyManager();
    await button("业务说明与样例").click();
    await button("按本版业务说明试算").waitFor({ timeout: 90000 });
    await frame.getByRole("tab", { name: "工作流程", exact: true }).click();
    await frame
      .getByLabel("阶段进度", { exact: true })
      .getByText(/步骤已完成/)
      .first()
      .waitFor();
    await frame.getByRole("tab", { name: "团队主管", exact: true }).click();
    await verifyManager();
    await button("业务说明与样例").click();
    assert.equal(await frame.getByText(/领域页面未声明此 RPC 权限/).count(), 0);
    assert(await button("确认本版完整需求").isDisabled());
    await button("按本版业务说明试算").click();
    await frame.getByText("第 3 行", { exact: false }).first().waitFor();
    await screenshot("requirements");
    await submit("确认本版完整需求");
    if (stage === "withdraw") {
      await frame.getByText("撤回本次签署", { exact: true }).click();
      assert(await button("确认撤回本次签署").isDisabled());
      await frame.getByLabel("撤回原因").fill("合成数据试验，调整交接口径。");
      await submit("确认撤回本次签署", "workflow.release.withdraw");
      await frame.getByText(/撤回原因 合成数据试验/).waitFor();
      assert.equal(await button("确认本版完整需求").count(), 0);
      await screenshot("withdrawn");
      assert.deepEqual(confirmations, [
        "workflow.step.confirm",
        "workflow.release.withdraw",
      ]);
      assert.deepEqual(receipts, confirmations);
    } else {
      await frame.getByLabel("留验业务日").fill("2026-12-15");
      await upload("第一份留验输入", "holdout", "工程量.xlsx");
      await upload("第二份留验输入", "holdout", "人工.xlsx");
      await upload("独立预期成品", "holdout", "预期日报.xlsx");
      await button("确认本次业务验收结果").waitFor({ timeout: 130000 });
      assert(await button("确认本次业务验收结果").isDisabled());
      await download("下载 trial.xlsx", "public");
      await submit("封存留验组", "workflow.release.holdout");
      await frame.getByText(/共核对 21 个单元格/).waitFor({ timeout: 130000 });
      await download("下载 holdout.xlsx", "holdout");
      await screenshot("holdout");
      await submit("确认本次业务验收结果");
      await frame.getByText(/新建试点/).waitFor();
      await screenshot("release");
      await submit("批准此版本上线");
      await button("上线与运行").click();
      await frame
        .getByText("等候首单制表和下载", { exact: true })
        .waitFor({ timeout: 90000 });
      await screenshot("awaiting-first");
      assert.deepEqual(confirmations, [
        "workflow.step.confirm",
        "workflow.release.holdout",
        "workflow.step.confirm",
        "workflow.step.confirm",
      ]);
      assert.deepEqual(receipts, confirmations);
    }
  } else if (stage === "correction") {
    await button("进入施工日报").click();
    await button("更正本日数据").click();
    assert.equal(await frame.getByLabel("业务日").inputValue(), "2026-12-16");
    assert.equal(await frame.getByLabel("修订号").inputValue(), "2");
    assert(await button("生成报表").isDisabled());
    for (const name of ["工程量", "人工"])
      await upload("上传 " + name, "corrected", name + ".xlsx");
    const starts = [];
    page.on("request", (r) => {
      if (!r.url().endsWith("/rpc")) return;
      const body = operationCall(r);
      if (body?.method === "domain.workflow.start")
        starts.push(body.params.command_id);
    });
    await button("生成报表").dblclick();
    await frame.getByText(/已由第 2 版替代/).waitFor();
    assert.equal(starts.length, 1);
    await download("下载 report-2026-12-16.xlsx", "corrected");
    await frame.getByText("反馈给原接入团队").first().click();
    await frame
      .getByLabel("问题说明")
      .first()
      .fill("按楼栋拆分汇总。合成样本联调。");
    await submit("创建关联修订草稿", "workflow.release.feedback");
    await frame.getByText(/已关联修订草稿/).waitFor();
    await screenshot("correction");
    assert.deepEqual(confirmations, ["workflow.release.feedback"]);
    assert.deepEqual(receipts, confirmations);
  } else if (stage === "revision") {
    await button("核对关联修订").click();
    await frame.getByText(/关联原成品/).waitFor();
    assert.equal(
      await frame.getByLabel("事项名称").inputValue(),
      "规则修订 · 2026-12-16",
    );
    const description = frame.getByLabel("平时怎么做");
    assert.match(await description.inputValue(), /按楼栋拆分汇总/);
    await description.fill(
      (await description.inputValue()) + "\n请核对跨日班组。",
    );
    await upload("第一份输入", "corrected", "工程量.xlsx");
    await upload("第二份输入", "corrected", "人工.xlsx");
    await screenshot("revision");
    await button("确认提交关联修订").click();
    await verifyManager();
    await button("业务说明与样例").click();
    await frame
      .getByText(/请核对跨日班组。/)
      .first()
      .waitFor();
    await frame.getByText(/关联原成品/).waitFor();
    await button("按本版业务说明试算").waitFor({ timeout: 90000 });
    assert(await button("确认本版完整需求").isDisabled());
    assert.deepEqual(confirmations, []);
    await screenshot("reopened");
  } else {
    assert.equal(stage, "verify");
    await button("查看详情").waitFor();
    assert.equal(await button("上线与运行").count(), 0);
    assert.equal(await button("业务说明与样例").count(), 0);
    await button("查看详情").click();
    await verifyManager();
    await button("上线与运行").click();
    await frame.getByText("首单已核验，交接完成", { exact: true }).waitFor();
    await screenshot("handed-over");
  }
  assert.deepEqual(errors, []);
} catch (error) {
  console.error("Shell:", (await page.locator("body").innerText()).slice(-350));
  console.error(
    "Frame:",
    (
      await frame
        .locator("body")
        .innerText({ timeout: 1000 })
        .catch(() => "unavailable")
    ).slice(-950),
  );
  console.error("Material RPCs:", materialRequests.slice(-8));
  console.error("Errors:", errors.slice(-6));
  await screenshot("failure");
  throw error;
} finally {
  await browser.close();
}
