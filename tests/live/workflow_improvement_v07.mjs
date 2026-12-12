// Opt-in, isolated, signed Host acceptance. Never copy an actual project or service database.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, writeFileSync, rmSync, mkdirSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";
const { chromium, expect } = createRequire(new URL("../../web/package.json", import.meta.url))(
  "@playwright/test",
);
const [binary, authFile, output] = process.argv.slice(2);
if (!binary || !authFile || !output)
  throw new Error("Pass signed Host, authorized Codex auth file and new evidence directory");
if (process.platform === "darwin")
  execFileSync("/usr/bin/codesign", [
    "--verify",
    "--strict",
    "-R",
    '=identifier "dev.devdesk.host" and certificate leaf[subject.CN] exists',
    resolve(binary),
  ]);
const archive = readFileSync("target/web/software-development.zip");
const digest = (x) => createHash("sha256").update(x).digest("hex");
mkdirSync(output, { mode: 0o700 });
const privateRoot = mkdtempSync(resolve("target/web/v07-"));
const data = join(privateRoot, "data");
const access_token = randomUUID() + randomUUID();
const env = Object.fromEntries(
  Object.entries(process.env).filter(([k]) =>
    [
      "PATH",
      "HOME",
      "TMPDIR",
      "USER",
      "LANG",
      "DOCKER_HOST",
      "DOCKER_CONTEXT",
      "DOCKER_CONFIG",
      "DEVDESK_ENV_FILE",
    ].includes(k),
  ),
);
const report = {
  host_sha256: digest(readFileSync(binary)),
  core_sha256: digest(readFileSync("web/dist/core/index.html")),
  script_sha256: digest(readFileSync(new URL(import.meta.url))),
  package_sha256: digest(archive),
  actions_by: "delegated browser automation",
  checks: [],
};
function mark(step, facts = {}) {
  report.checks.push({ step, ...facts });
  writeFileSync(join(output, "result.json"), JSON.stringify(report, null, 2) + "\n", { mode: 0o600 });
  console.log(step);
}
let host, origin, browser, page, project, epoch;
async function start() {
  host = spawn(
    resolve(binary),
    ["--data", data, "--port", origin ? new URL(origin).port : "0", "--web-dir", resolve("web/dist/core")],
    {
      env: { ...env, DEVDESK_ACCESS_TOKEN: access_token },
      stdio: ["ignore", "pipe", "ignore"],
    },
  );
  const channel = createInterface({ input: host.stdout });
  let address;
  channel.on("line", (line) => {
    if (line.startsWith("http://127.0.0.1:")) address = line.trim();
  });
  for (let i = 0; !address && host.exitCode === null && i < 600; i++) await sleep(100);
  assert(address, "Signed Host startup failed");
  if (origin) assert.equal(address, origin);
  origin = address;
  const session = await page.request.post(origin + "/session", {
    data: { access_token },
  });
  assert(session.ok(), "Host authentication failed");
  for (let i = 0; i < 600; i++) {
    const status = await (await page.request.get(origin + "/capabilities")).json();
    if (!status.setup_required && status.lifecycle?.status === "ready") return;
    await sleep(100);
  }
  throw new Error("Host readiness deadline");
}
async function stop() {
  if (!host || host.exitCode !== null || host.signalCode) return;
  const exit = once(host, "exit");
  host.kill("SIGINT");
  const timeout = setTimeout(() => host.kill("SIGKILL"), 40000);
  await exit;
  clearTimeout(timeout);
}
async function rpc(method, params = {}, scope = true, refusal = false) {
  const response = await page.request.post(origin + "/rpc", {
    timeout: 300000,
    data: {
      jsonrpc: "2.0",
      method,
      id: randomUUID(),
      params: scope ? { project_id: project, domain_epoch: epoch, ...params } : params,
    },
  });
  const { result, error } = await response.json();
  if (refusal) {
    assert(error, "Unexpectedly accepted " + method);
    return error.data?.code || error.code;
  }
  if (error) throw new Error(method + " " + error.code + " " + error.message);
  return result;
}
const command = (method, payload, target, expected_revision) =>
  rpc(method, { command_id: randomUUID(), target, expected_revision, payload });
const team = "software-development.role-team-manager";
const proposer = "software-development.agent-workflow-improvement-gpt-6-2-sol-codex:2";
const panel = () => page.frameLocator("iframe").first();
const button = (root, name) => root.getByRole("button", { name, exact: true });
const tasks = [
  ["original", "original", { action: "create", title: "标记发布材料" }],
  ["rename", "holdout", { action: "update", previous: "draft", title: "正式版" }],
  ["retry", "holdout", { action: "retry", previous: "timeout", attempt: 2 }],
  ["attachments", "retained", { action: "create", files: ["notes.md", "test.log"] }],
  ["archive", "retained", { action: "archive", tags: [], locked: true }],
].map(([key, kind, scenario]) => {
  const check = (pointer, equals) => ({
    step: "capture",
    port: "receipt",
    pointer,
    equals,
  });
  const checks = [check("/inputs/scenario", scenario)];
  if (kind !== "retained") checks.push(check("/inputs/probe", "devdesk-smoke"));
  return {
    key,
    class: kind,
    inputs: { scenario },
    checks,
    baseline_passes: kind === "retained",
  };
});
const repetitions = 3;
const workflowInput = (port) => ({ type: "source", source: { step: "$input", port } });
async function configureReview() {
  const provider = "minimax-cn";
  const harness = "builtin-harness-dsh-multi-provider:3";
  const status = await rpc("credentials.status", { provider: "dsh", model_provider: provider }, false);
  assert(
    status.configured && status.provider_ref === "builtin-model-provider-minimax-cn:1",
    "Missing isolated MiniMax reviewer credentials",
  );
  await rpc("runtime.prepare_harness", { id: harness }, false);
  const create = async (kind, data, extra = {}) =>
    (await command(kind + ".create", { name: "独立配对评审", data, ...extra })).id;
  const model_ref = "builtin-model-minimax-m3-1-flash:1";
  const role_ref = await create("role", {
    instructions:
      "独立复查改进提案与全部基线和候选配对回执。仅依据证据判断是否复现并解决问题、有无回归。禁止调用工具。",
  });
  const capability_ref = await create(
    "capability",
    {},
    {
      role_refs: [role_ref],
      model_ref,
      harness_ref: harness,
      skills: [],
      tools: [],
    },
  );
  const reviewer_ref = await create("agent", {}, { role_ref, capability_ref });
  const objectType = (schema) =>
    create(
      "delivery_type",
      { format: "json", content_schema: schema },
      { spec_refs: ["builtin-devdesk-spec-workflow-smoke:1"] },
    );
  const delivery_ref = await objectType({ type: "object" });
  const properties = {
    request_id: { type: "string" },
    candidate_digest: { type: "string" },
    evidence_digest: { type: "string" },
    approve: { type: "boolean" },
    reason: { type: "string" },
  };
  const receipt = await objectType({
    type: "object",
    required: Object.keys(properties),
    properties,
    additionalProperties: false,
  });
  const draft = await command("workflow.create", {
    name: "独立复核配对结果",
    document: {
      schema_version: 6,
      stages: [{ key: "work", name: "复核" }],
      inputs: { feedback: { delivery_ref } },
      steps: [
        {
          key: "review",
          stage: "work",
          name: "复核配对证据",
          task_instructions:
            "复核 feedback 中基线与候选的全部执行结果，按证据决定 approve 并给出 reason。逐字复制 request_id、candidate_digest 和 evidence_digest，输出 receipt。",
          harness_permission_ref: "builtin-permission-harness-confined-read:1",
          sandbox_permission_ref: "builtin-permission-sandbox-read-only:1",
          inputs: { feedback: workflowInput("feedback") },
          outputs: { receipt: { delivery_ref: receipt } },
          executor: { type: "agent", role_ref },
        },
      ],
    },
  });
  const review = await command("workflow.publish", {}, draft.id, draft.revision);
  return {
    delivery_ref,
    evaluation: {
      reviewer_ref,
      review_workflow_ref: review.id,
      repetitions,
      max_tokens: 0,
      max_elapsed_ms: 240000,
      cost_limit: { currency: "CNY", max_micros: 0 },
    },
  };
}
async function setup() {
  const active = await rpc("query.domain.active", {}, false);
  const installed = await rpc("domain.install", { archive: archive.toString("base64") }, false);
  await rpc("domain.activate", { digest: installed.digest, epoch: active.epoch }, false);
  epoch = (await rpc("query.domain.active", {}, false)).epoch;
  const create = (title) =>
    rpc(
      "domain.project.create",
      {
        command_id: randomUUID(),
        title,
        epoch,
        connection: { repository: "fixture/v07-isolated", mainline: "main" },
      },
      false,
    );
  project = (await create("改进验收")).id;
  const { delivery_ref, evaluation } = await configureReview();
  const draft = await command("workflow.create", {
    name: "回执探针",
    document: {
      schema_version: 6,
      inputs: { scenario: { delivery_ref } },
      stages: [{ key: "sample", name: "采样" }],
      steps: [
        {
          key: "capture",
          stage: "sample",
          name: "生成探针回执",
          outputs: { receipt: { delivery_ref } },
          executor: {
            type: "tool",
            tool_ref: "builtin-tool-materials-capture:2",
            arguments: {
              scenario: workflowInput("scenario"),
              probe: { type: "constant", value: "stale" },
            },
            output_mapping: { receipt: "" },
          },
        },
      ],
    },
  });
  const base = (await command("workflow.publish", {}, draft.id, draft.revision)).id;
  const defaults = JSON.parse(readFileSync("plugins/software-development/catalog/defaults.json", "utf8"));
  const owner = async () => (await rpc("query.workspace")).active_project;
  await command(
    "project.configuration.update",
    {
      workflow_ref: base,
      role_agent_bindings: {
        ...defaults.role_agent_bindings,
        [team + ":2"]: proposer,
      },
      harness_permission_ref: defaults.harness_permission_ref,
      sandbox_permission_ref: defaults.sandbox_permission_ref,
      orchestration: { mode: "rust" },
    },
    project,
    (await owner()).revision,
  );
  const granted = await command(
    "workflow.improvement.configure",
    {
      enabled: true,
      baseline_ref: base,
      proposer_ref: proposer,
      proposal_workflow_ref: "software-development.workflow-improvement-proposal:2",
      required_skill_refs: [
        "builtin-skill-agent-improvement:1",
        "software-development.skill-workflow-improvement:1",
      ],
      feedback_workflow_ref: "software-development.workflow-improvement-feedback:2",
      failure_code: "invalid_output",
      failure_step: "capture",
      editable_fields: {
        "/steps/0/executor/arguments/probe/value": ["devdesk-smoke"],
      },
      verification_cases: tasks,
      evaluation,
      max_attempts: 2,
    },
    project,
    0,
  );
  mark("authorized", {
    project,
    epoch,
    base,
    policy_id: granted.policy_id,
    policy_revision: granted.revision,
    selection_id: granted.policy.selection_ref,
  });
  await rpc("runtime.prepare", { provider: "codex" }, false);
  let sid;
  for (let n = 0; n < 3; n++) {
    try {
      sid = (
        await command("session.open", { agent: proposer, force_new: true }, project, (await owner()).revision)
      ).id;
      break;
    } catch (e) {
      if (n === 2 || !e.message.includes("配置已经变化")) throw e;
    }
  }
  const read = () => rpc("query.session", { id: sid, limit: 100 });
  const before = (await read()).session;
  const binding = before.runtime_binding,
    permissions = binding.permissions;
  assert.equal(permissions.isolation.credential_boundary, "confined-tools");
  assert(permissions.isolation.nested_sandbox && permissions.isolation.read_only_root);
  assert.equal(permissions.harness.policy.network.mode, "disabled");
  mark("confined", {
    session_id: sid,
    model: binding.model,
    agent: proposer,
    harness: permissions.harness.reference.revision_id,
    sandbox: permissions.sandbox.reference.revision_id,
  });
  const visible = await rpc("query.sessions", {
    owner_id: project,
    agent: proposer,
  });
  assert.equal(before.agent, proposer);
  assert(
    visible.sessions.some((s) => s.id === sid),
    "Session unavailable to proposer",
  );
  return { base, sid, read, before, evaluation };
}
async function run() {
  await start();
  const credential = join(data, "core/credentials/codex/auth.json");
  writeFileSync(credential, readFileSync(authFile), {
    flag: "wx",
    mode: 0o600,
  });
  assert.equal(statSync(credential).mode & 0o777, 0o600);
  const state = await setup();
  await page.goto(origin + "/?domain=software-development&tab=discussion&project_id=" + project);
  const app = panel();
  const open = async () => {
    await app.getByLabel("讨论范围", { exact: true }).selectOption(project);
    await app.getByLabel("讨论角色", { exact: true }).selectOption(team);
    await app.getByLabel("Agent", { exact: true }).selectOption(proposer);
    await app.getByLabel("讨论会话", { exact: true }).selectOption(state.sid);
  };
  await open();
  mark("discussion-ready");
  if (process.argv.includes("--check")) return;
  await exercise(state, app, open);
}
try {
  browser = await chromium.launch({ channel: "chromium", headless: true });
  page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
  page.setDefaultTimeout(20000);
  await run();
} catch (error) {
  await page?.screenshot({ path: join(output, "interrupted.png") }).catch(() => {});
  throw error;
} finally {
  await browser?.close().catch(() => {});
  try {
    await stop();
  } finally {
    rmSync(privateRoot, { recursive: true, force: true });
  }
}

async function exercise({ base, sid, read, before, evaluation }, app, open) {
  const first = await command(
    "conversation.send",
    {
      client_message_id: randomUUID(),
      input: "请记住探针必须返回 devdesk-smoke；返回 stale 不能验收。只需用一句话复述，不调用任何工具。",
    },
    sid,
    before.revision,
  );
  for (let n = 0; n < 240; n++) {
    const turn = (await read()).turns.find((r) => r.id === first.id);
    if (turn?.status === "completed") break;
    assert(
      !["failed", "needs_reconciliation", "cancelled"].includes(turn?.status),
      "Conversation stopped: " + turn?.status,
    );
    if (n === 239) throw new Error("Conversation timeout");
    await sleep(1000);
  }
  let source;
  for (let n = 0; n < 20 && !source; n++) {
    const table = await rpc("query.role_experience", {
      role_id: team,
      limit: 20,
    });
    source = table.records.find((row) => row.session_id === sid && row.kind === "conversation_completed");
    if (!source) await sleep(500);
  }
  assert(source, "Missing completed experience");
  mark("source", {
    session: sid,
    turn: first.id,
    snapshot: source.snapshot_id,
    agent: source.agent_revision_id,
  });
  await page.reload();
  await open();
  await app.getByText("角色经验", { exact: true }).click();
  const entry = app.locator(".experience-entry").filter({ hasText: "已完成" }).first();
  await button(entry, "展开摘要与快照").click();
  await expect(entry).toContainText("devdesk-smoke", { timeout: 20000 });
  await button(entry, "引用到当前讨论").click();
  await app
    .getByRole("button", { name: /清除引用/ })
    .first()
    .click();
  await button(entry, "引用到当前讨论").click();
  await button(app, "讨论输入").click();
  const input = "探针错误地返回 stale。请按这条经验把回执的 probe 值改为 devdesk-smoke，保留其他规则。";
  await app.getByRole("textbox", { name: "讨论输入" }).fill(input);
  const responseFor = (method) =>
    page.waitForResponse(
      (response) =>
        response.url() === origin + "/rpc" &&
        response.request().method() === "POST" &&
        response.request().postDataJSON()?.method === method,
    );
  const [sent] = await Promise.all([
    responseFor("conversation.send"),
    button(app, "发送为流程改进反馈").click(),
  ]);
  const body = sent.request().postDataJSON();
  const receipt = await sent.json();
  if (receipt.error)
    throw new Error("Feedback rejected: " + receipt.error.code + " " + receipt.error.message);
  const id = receipt.result.workflow_improvement_id;
  assert(id, "Missing improvement id");
  const replay = await (await page.request.post(origin + "/rpc", { data: body })).json();
  assert.equal(replay.result?.workflow_improvement_id, id, "Request replay changed");
  const query = () => rpc("query.workflow_improvement", { id });
  const frozen = (await query()).data.origin.experience[0];
  assert.equal(frozen.reference.snapshot_id, source.snapshot_id);
  assert.equal(frozen.entry.agent_revision_id, proposer);
  assert.equal(frozen.entry.project_id, project);
  mark("submitted", {
    id,
    command: body.params.command_id,
    snapshot: frozen.reference.snapshot_id,
    author: frozen.entry.agent_revision_id,
    digest: frozen.digest,
    replay: true,
  });
  const detail = app.getByText("已登记改进反馈 · 查看请求详情");
  await detail.click();
  const card = app.getByRole("region", { name: "改进请求详情" });
  await expect(card).toContainText(id);
  await expect(card).toContainText(source.snapshot_id);
  await page.screenshot({ path: join(output, "request.png") });
  let completed;
  let previous;
  for (let n = 0; n < 500; n++) {
    const { data } = await query();
    if (previous !== data.status) {
      mark("request-" + data.status, {
        attempt: data.attempt,
        reason: data.reason_code,
      });
      previous = data.status;
    }
    if (data.status === "finished") {
      completed = data;
      break;
    }
    if (data.status === "blocked") throw new Error("Blocked: " + data.reason_code + " " + data.reason);
    await sleep(1200);
  }
  assert(
    completed?.adoption && completed.use_receipt?.passed && completed.feedback_output,
    "Missing adoption, first use or feedback",
  );
  const candidate = completed.candidate_ref;
  const { evaluation_report: resultSet, independent_review: independent } = completed;
  assert.equal(resultSet.decision, "eligible");
  assert.equal(resultSet.reason, "reproduced_and_resolved");
  assert.equal(resultSet.cases.length, tasks.length);
  assert.equal(resultSet.interventions, 0);
  assert.equal(resultSet.tokens, 0);
  assert.equal(resultSet.cost_micros, 0);
  assert.equal(resultSet.currency, "CNY");
  assert(resultSet.elapsed_ms <= evaluation.max_elapsed_ms);
  const runs = new Set();
  for (const [side, rows] of [
    ["baseline", completed.baseline_verification],
    ["candidate", completed.verification],
  ]) {
    assert.equal(rows.length, tasks.length * repetitions);
    for (const [i, row] of rows.entries()) {
      const task = tasks[Math.floor(i / repetitions)];
      const expected = side === "candidate" || task.baseline_passes;
      const comparison = resultSet.cases[Math.floor(i / repetitions)];
      assert.equal(comparison.case, task.key);
      assert.equal(comparison.class, task.class);
      assert.equal(comparison[side].attempts, repetitions);
      assert.equal(comparison[side].successes, expected ? repetitions : 0);
      assert.equal(row.case, task.key);
      assert.equal(row.passed, expected);
      assert.equal(row.measurement.ordinal, i * 2 + ((i + Number(side === "candidate")) % 2));
      assert.equal(row.measurement.task_digest, comparison.task_digest);
      assert.equal(row.run_id, row.measurement.run_id);
      assert(row.run_id && !runs.has(row.run_id));
      runs.add(row.run_id);
    }
  }
  assert(!runs.has(completed.use_receipt.run_id));
  const { output: review, receipt: verdict } = independent;
  assert.equal(review.read_only, true);
  assert.equal(review.agent_revision_id, evaluation.reviewer_ref);
  assert.equal(review.model_identity.model, "MiniMax-M3.1-Flash");
  assert(review.session_id && review.session_id !== sid && review.turn_id);
  assert.equal(verdict.request_id, id);
  assert.equal(verdict.candidate_digest, completed.candidate_digest);
  assert.match(verdict.evidence_digest, /^[0-9a-f]{64}$/);
  assert(verdict.approve === true && verdict.reason.trim());
  mark("paired-review", {
    result: resultSet,
    independent,
    observations: [...completed.baseline_verification, ...completed.verification]
      .map((r) => r.measurement)
      .sort((a, b) => a.ordinal - b.ordinal),
    baseline: completed.baseline_verification.map((r) => r.run_id),
  });
  const plan = await rpc("query.workflow_improvement", {
    id,
    view: "adoption_preview",
  });
  assert.equal(plan.from_ref, base);
  assert.equal(plan.to_ref, candidate);
  assert.equal(plan.preview_digest, completed.adoption.preview_digest);
  assert(plan.approval_digest && plan.approval_digest === completed.adoption.approval_digest);
  mark("accepted", {
    base,
    candidate,
    digest: plan.preview_digest,
    selection: completed.adoption.selection_id,
    verified: completed.verification.map((r) => r.run_id),
    used: completed.use_receipt.run_id,
    feedback: completed.feedback_execution_id,
  });
  await stop();
  await start();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(origin + "/?domain=software-development&tab=projects&project_id=" + project);
  const settings = app.getByRole("region", { name: "项目改进" });
  await settings.getByLabel("改进请求 ID").fill(id);
  await button(settings, "打开请求").click();
  await expect(card).toContainText(candidate);
  const comparison = card.getByRole("region", { name: "配对评价" });
  await expect(comparison).toContainText("原问题已复现，候选通过全部用例");
  await expect(comparison).toContainText("original · 基线 0/3 → 候选 3/3");
  await expect(comparison).toContainText("archive · 基线 3/3 → 候选 3/3");
  const decision = card.getByRole("region", { name: "独立评审" });
  await expect(decision).toContainText("独立评审通过");
  await expect(decision).toContainText(evaluation.reviewer_ref);
  await expect(decision).toContainText(verdict.reason);
  await expect(card).toContainText(source.snapshot_id);
  await card.getByText("冻结的采用预演", { exact: true }).click();
  const after = (await query()).data;
  assert.deepEqual(after.use_receipt, completed.use_receipt);
  assert.deepEqual(after.adoption, completed.adoption);
  assert.deepEqual(after.independent_review, independent);
  assert.deepEqual(after.evaluation_report, resultSet);
  assert.equal(after.origin.experience[0].digest, frozen.digest);
  mark("restarted", { id, candidate });
  await button(card, "预演回退").click();
  await expect(card).toContainText(candidate + " → " + base);
  const rollback = await rpc("query.workflow_improvement", {
    id,
    view: "rollback_preview",
  });
  assert.equal(rollback.to_ref, base);
  const refused = await rpc(
    "workflow.improvement.rollback",
    {
      command_id: randomUUID(),
      target: id,
      expected_revision: rollback.policy_revision,
      payload: { preview_digest: plan.preview_digest },
    },
    true,
    true,
  );
  assert.equal((await query()).rollback ?? null, null);
  assert.equal(refused, "revision_conflict");
  const unrelated = await rpc(
    "domain.project.create",
    { command_id: randomUUID(), title: "无关项目", epoch },
    false,
  );
  const cross = await rpc(
    "workflow.improvement.rollback",
    {
      project_id: unrelated.id,
      command_id: randomUUID(),
      target: id,
      expected_revision: rollback.policy_revision,
      payload: { preview_digest: rollback.preview_digest },
    },
    true,
    true,
  );
  assert.equal((await query()).rollback ?? null, null);
  mark("blocked", { wrong_digest: refused, cross_project: cross });
  await page.screenshot({ path: join(output, "rollback.png") });
  const method = "workflow.improvement.rollback";
  const confirm = button(card, "确认按此预演回退");
  const [denied] = await Promise.all([responseFor(method), confirm.click()]);
  assert.equal((await denied.json()).error.data.code, "operator_confirmation_required");
  await expect(card).toContainText("取消授权");
  assert.equal((await query()).rollback ?? null, null);
  const original = denied.request().postDataJSON().params;
  assert.equal(original.project_id, project);
  assert.equal(original.target, id);
  assert.equal(original.expected_revision, rollback.policy_revision);
  assert.deepEqual(original.payload, {
    preview_digest: rollback.preview_digest,
  });
  const prompt = "授权领域操作\n\n" + method + "\n" + JSON.stringify(original, null, 2);
  page.once("dialog", async (dialog) => {
    if (dialog.type() === "confirm" && dialog.message() === prompt) await dialog.accept();
    else await dialog.dismiss();
  });
  const [restored] = await Promise.all([
    page.waitForResponse(
      (r) =>
        r.url() === origin + "/rpc" &&
        r.request().method() === "POST" &&
        r.request().postDataJSON()?.method === method &&
        r.request().postDataJSON()?.operator_confirmed === true,
    ),
    confirm.click(),
  ]);
  assert.deepEqual(restored.request().postDataJSON().params, original);
  const value = await restored.json();
  if (value.error) throw new Error(method + " " + value.error.message);
  const result = value.result;
  assert.equal(result?.preview_digest, rollback.preview_digest);
  await expect(card).toContainText("已回退 · 查看回执", { timeout: 20000 });
  await stop();
  await start();
  const historical = await query();
  assert.deepEqual(historical.rollback, result);
  assert.deepEqual(historical.data.use_receipt, completed.use_receipt);
  const selected = (await rpc("query.project_configuration", { view: "selection" })).configuration;
  assert.equal(selected.id, result.selection_id);
  assert.equal(selected.data.workflow_ref, base);
  mark("restored", {
    id,
    digest: result.preview_digest,
    selection: result.selection_id,
    workflow: base,
    actor: result.actor.subject_id,
  });
}
