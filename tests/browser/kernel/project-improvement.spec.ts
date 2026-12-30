import type { Locator, Page } from "@playwright/test";
import { onboardingPackage, softwarePackage } from "../support/artifacts";
import { operationCall } from "../support/service-operation";
import { captureWorkbench } from "../support/execution-pages";
import { test, expect, type Kernel } from "../support/kernel";

async function create(kernel: Kernel, title: string) {
  const { result, error } = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title },
  });
  expect(error).toBeUndefined();
  return String(result!.id);
}
async function settings(page: Page, project: string) {
  await page.goto("/");
  await page
    .getByRole("navigation", { name: "工作台导航" })
    .getByRole("button", { name: "设置", exact: true })
    .click();
  const hint = page.getByText("选择项目后，这里显示该项目的改进事项");
  await expect(hint).toBeVisible();
  await page.getByLabel("项目范围", { exact: true }).selectOption(project);
  const panel = page.getByRole("region", { name: "项目改进" });
  await expect(panel).toBeVisible();
  await expect(hint).toHaveCount(0);
  return panel;
}
async function advanced(panel: Locator) {
  await panel.getByText("高级", { exact: true }).click();
  const strategies = panel.getByRole("region", { name: "对比试验策略" });
  await expect(strategies).toBeVisible();
  return strategies;
}
const fits = (panel: Locator) =>
  panel.evaluate((element) => element.scrollWidth <= element.clientWidth + 1);

test("真实 Host 保存项目改进策略，拒绝越权目标、过期修订和无效启用", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "版本控制");
  const other = await create(kernel, "另一项目");
  const whole = await settings(page, project);
  await expect(whole.getByText("配置改进策略")).toHaveCount(0);
  const panel = await advanced(whole);
  await expect(panel).toContainText("未配置");
  await panel.getByText("配置改进策略").click();
  // Every revision is chosen from the catalog; none is typed.
  const choose = async (label: string) => {
    const select = panel.getByLabel(label, { exact: true });
    const first = select.locator("option:not([value=''])").first();
    await expect(first).toBeAttached();
    await select.selectOption((await first.getAttribute("value"))!);
  };
  for (const label of ["基线流程", "提案流程", "反馈流程", "提案 Agent"])
    await choose(label);
  await panel
    .getByLabel("必需 Skill（可多选）")
    .selectOption("builtin-devdesk-skill-platform-improvement:1");
  await panel.getByLabel("触发步骤").fill("disabled-fixture");
  await panel.getByLabel("失败代码").fill("disabled-fixture");
  const paired = panel.getByLabel("配对评价与独立评审");
  await expect(panel).toContainText("仅试跑");
  await paired.check();
  await choose("独立评审 Agent");
  await choose("只读评审流程");
  await panel.getByLabel("总耗时上限").fill("60000");
  await panel.getByLabel("总 Token 上限").fill("0");
  const cases = panel.getByLabel("验收用例（JSON）");
  await cases.fill(
    JSON.stringify(
      ["original", "holdout", "holdout", "retained", "retained"].map(
        (kind, i) => ({
          key: "c" + i,
          class: kind,
          baseline_passes: i !== 0,
          inputs: { i },
          checks: [
            { step: "review", port: "receipt", pointer: "/i", equals: i },
          ],
        }),
      ),
    ),
  );
  const preview = panel.getByRole("button", { name: "预览策略变更" });
  await panel.getByLabel("计价币种").fill("CNY");
  await preview.click();
  await expect(panel).toContainText("币种和费用上限需要同时填写");
  await panel.getByLabel("费用上限").fill("0");
  await preview.click();
  await expect(
    panel.getByRole("region", { name: "策略变更预览" }),
  ).toContainText("预计执行 30 次");
  await paired.uncheck();
  await expect(panel.getByRole("region", { name: "策略变更预览" })).toHaveCount(
    0,
  );
  await cases.fill("[]");
  await preview.click();
  const inspect = () =>
    kernel.rpc("query.workflow_improvement", { project_id: project });
  expect((await inspect()).result?.revision).toBe(0);
  await panel.getByRole("button", { name: "确认保存策略" }).click();
  await expect(panel).toContainText("已停用 · 策略版本 1");
  const saved = (await inspect()).result;
  expect(saved?.data).toMatchObject({
    enabled: false,
    delegation: { project_id: project, configured_revision: 1 },
  });
  const payload = { ...(saved?.data as Record<string, unknown>) };
  delete payload.delegation;
  for (const [target, revision] of [
    [other, 1],
    [project, 0],
  ]) {
    const wrong = await kernel.rpc("workflow.improvement.configure", {
      project_id: project,
      command_id: crypto.randomUUID(),
      target,
      expected_revision: revision,
      payload,
    });
    expect(wrong.error).toBeDefined();
  }
  await panel.getByRole("button", { name: "启用策略" }).click();
  await panel.getByRole("button", { name: "确认保存策略" }).click();
  await expect(panel.getByRole("alert")).toContainText("核对");
  expect((await inspect()).result).toEqual(saved);
  await page.getByLabel("项目范围", { exact: true }).selectOption(other);
  await expect(panel).toHaveCount(0);
  await advanced(whole);
  await expect(panel).toContainText("未配置 · 策略版本 0");
  await expect(panel).not.toContainText("disabled-fixture");
});

test("窄屏固定合同保留改进来源与失败证据，回退核对确切预演并按原命令重试", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "改进回执");
  const id = "workflow_improvement_request:" + crypto.randomUUID();
  let restored = false,
    command = "";
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (params.project_id !== project) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    const receipt = {
      request_id: id,
      preview_digest: "a".repeat(64),
      selection_id: "selection:3",
      actor: { kind: "operator" },
    };
    if (call.method === "query.workflow_improvement" && params.id === id) {
      if (params.view === "rollback_preview")
        return reply({
          ...receipt,
          action: "rollback",
          policy_revision: 4,
          from_ref: "revision:2",
          to_ref: "revision:1",
        });
      return reply({
        id,
        revision: 7,
        data: {
          status: "finished",
          attempt: 2,
          asset: "skill",
          origin: {
            kind: "discussion",
            input: "保留失败回执",
            experience: [
              {
                reference: {
                  source_project_id: project,
                  snapshot_id: "frozen-snapshot",
                },
                entry: {
                  project_id: project,
                  agent_name: "架构师",
                  agent_revision_id: "agent:4",
                },
                digest: "stored-digest",
              },
            ],
          },
          policy: {
            proposer_ref: "proposer:2",
            skill: { agent_ref: "daily:1", evaluation_workflow_ref: "probe:2" },
          },
          evaluation_report: {
            decision: "eligible",
            reason: "reproduced_and_resolved",
            elapsed_ms: 120,
            interventions: 0,
            tokens: 0,
            cost_micros: null,
            cases: [
              {
                case: "original",
                baseline: { successes: 0, attempts: 3 },
                candidate: { successes: 3, attempts: 3 },
              },
            ],
          },
          independent_review: {
            output: { agent_revision_id: "reviewer:2", read_only: true },
            receipt: { approve: true, reason: "输入与验收规则相符" },
          },
          rounds: [
            {
              attempt: 1,
              rejection: { reason: "旧版本不通过" },
              verification: [{ case: "holdout", passed: false }],
            },
          ],
          adoption: {
            previous_skill_ref: "revision:1",
            agent_ref: "daily:2",
            skill_ref: "revision:2",
            workflow_ref: "baseline-workflow:17",
          },
          use_receipt: { decision_id: "decision:3" },
          feedback_output: {
            status: "completed",
            agent_revision_id: "proposer:2",
          },
        },
        rollback: restored ? receipt : undefined,
      });
    }
    if (call.method !== "workflow.improvement.rollback")
      return route.fallback();
    expect(params).toMatchObject({
      target: id,
      expected_revision: 4,
      payload: { preview_digest: "a".repeat(64) },
    });
    expect(Object.keys(params.payload)).toEqual(["preview_digest"]);
    if (!command) {
      command = params.command_id;
      return route.abort("failed");
    }
    expect(params.command_id).toBe(command);
    restored = true;
    return reply(receipt);
  });
  const panel = await settings(page, project);
  await advanced(panel);
  await panel.getByLabel("改进请求 ID").fill(id);
  await panel.getByRole("button", { name: "打开请求" }).click();
  await expect(panel).toContainText("架构师");
  await page.setViewportSize({ width: 390, height: 844 });
  // The address keeps the chosen project.
  await page.reload();
  await expect(panel).toContainText("agent:4");
  await expect(panel).toContainText("frozen-snapshot");
  await expect(panel).toContainText("holdout · 未通过");
  const report = panel.getByRole("region", { name: "配对评价" });
  await expect(report).toContainText("基线 0/3 → 候选 3/3");
  await expect(report).toContainText("Token 0 · 费用 未知");
  await expect(panel.getByRole("region", { name: "独立评审" })).toContainText(
    "独立评审通过 · reviewer:2",
  );
  await expect(panel).toContainText("revision:1 → revision:2");
  await expect(panel).toContainText("原执行 Agent daily:1 → daily:2");
  await expect(panel).toContainText("后续工作已接纳");
  await expect(panel).toContainText("接收人 proposer:2");
  await panel.getByRole("button", { name: "预演回退" }).click();
  await expect(panel).toContainText("revision:2 → revision:1");
  expect(command).toBe("");
  const confirm = panel.getByRole("button", { name: "确认按此预演回退" });
  await confirm.click();
  await expect(panel.getByRole("alert")).toBeVisible();
  await confirm.click();
  await expect(panel).toContainText("已回退 · 查看回执");
  await expect(confirm).toHaveCount(0);
  expect(await fits(panel)).toBe(true);
});

test("真实 Host 核验改进授权和选择版本，项目操作员可启停策略", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "正式授权");
  const call = async (method: string, params: object) => {
    const { result, error } = await kernel.rpc(method, {
      project_id: project,
      ...params,
    });
    expect(error, method + " " + JSON.stringify(error)).toBeUndefined();
    return result!;
  };
  const command = (method: string, payload: object, extra: object = {}) =>
    call(method, { command_id: crypto.randomUUID(), payload, ...extra });
  const role = "builtin-devdesk-role-administrator:2";
  const capabilities = await call("query.configuration_index", {
    kind: "capability",
    limit: 1000,
  });
  const proposer = await command("agent.create", {
    name: "提案人",
    role_ref: role,
    capability_ref: (capabilities.records as { id: string }[]).find((row) =>
      row.id.startsWith("builtin-capability-agent-improvement:"),
    )!.id,
    data: {},
  });
  const delivery = await command("delivery_type.create", {
    name: "反馈回执",
    spec_refs: ["builtin-devdesk-spec-workflow-smoke:1"],
    data: { format: "json", content_schema: { type: "object" } },
  });
  const draft = await command("workflow.create", {
    name: "复核",
    document: {
      schema_version: 6,
      stages: [{ key: "work", name: "复核" }],
      inputs: { feedback: { delivery_ref: delivery.id } },
      steps: [
        {
          key: "acknowledge",
          stage: "work",
          name: "复核",
          task_instructions: "复核证据",
          outputs: { receipt: { delivery_ref: delivery.id } },
          executor: { type: "agent", role_ref: role },
        },
      ],
    },
  });
  const review = await command(
    "workflow.publish",
    {},
    { target: draft.id, expected_revision: draft.revision },
  );
  const baseline = "builtin-devdesk-workflow-smoke:1";
  const owner = (await call("query.workspace", {})).active_project as {
    revision: number;
  };
  await command(
    "project.configuration.update",
    {
      workflow_ref: baseline,
      role_agent_bindings: { [role]: proposer.id },
      harness_permission_ref: "builtin-permission-harness-full-access:2",
      sandbox_permission_ref: "builtin-permission-sandbox-full-access:2",
      orchestration: { mode: "rust" },
    },
    { target: project, expected_revision: owner.revision },
  );
  const policy = {
    enabled: false,
    baseline_ref: baseline,
    proposer_ref: proposer.id,
    proposal_workflow_ref: review.id,
    required_skill_refs: ["builtin-skill-agent-improvement:1"],
    feedback_workflow_ref: review.id,
    failure_code: "invalid_output",
    failure_step: "capture",
    verification_cases: ["original", "holdout"].map((key) => ({
      key,
      inputs: {},
      checks: [
        {
          step: "capture",
          port: "receipt",
          pointer: "/inputs/probe",
          equals: "devdesk-smoke",
        },
      ],
    })),
    editable_fields: {
      "/steps/0/executor/arguments/probe/value": ["devdesk-smoke"],
    },
    max_attempts: 1,
  };
  await command("workflow.improvement.configure", policy, {
    target: project,
    expected_revision: 0,
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await advanced(await settings(page, project));
  await expect(panel).toContainText("已停用 · 策略版本 1");
  for (const [enabled, revision] of [
    [true, 2],
    [false, 3],
  ] as const) {
    await panel
      .getByRole("button", { name: enabled ? "启用策略" : "停用策略" })
      .click();
    await panel.getByRole("button", { name: "确认保存策略" }).click();
    await expect(panel).toContainText(
      (enabled ? "已启用" : "已停用") + " · 策略版本 " + revision,
    );
    expect(await fits(panel)).toBe(true);
    const readback = await call("query.workflow_improvement", {});
    expect(readback).toMatchObject({
      revision,
      data: {
        ...policy,
        enabled,
        selection_ref: expect.any(String),
        delegation: {
          project_id: project,
          configured_revision: revision,
          delegator: { subject_id: expect.any(String) },
        },
      },
    });
  }
});

test("新项目默认跨项目参考，自动反思与采用分别授权且项目间隔离", async ({
  page,
  kernel,
}) => {
  const a = await create(kernel, "RSI A");
  const b = await create(kernel, "RSI B");
  const read = async (project_id: string) =>
    (
      await kernel.rpc("query.workflow_improvement", {
        project_id,
        view: "experience",
      })
    ).result;
  const defaults = {
    provide: true,
    receive: true,
    auto_reflect: false,
    auto_adopt: false,
  };
  expect(await read(a)).toMatchObject({ revision: 1, data: defaults });
  const panel = await settings(page, a);
  const observe = panel.getByLabel("自动发现问题");
  const diagnose = panel.getByLabel("自动诊断问题");
  await expect(observe).toBeChecked();
  await expect(diagnose).toBeChecked();
  const background = panel.getByLabel("允许业务运行期间进行只读诊断");
  await expect(background).toBeChecked();
  await background.click();
  await expect.poll(() => read(a)).toMatchObject({ revision: 2 });
  await expect(background).not.toBeChecked();
  expect(await read(a)).not.toMatchObject({
    data: { background_diagnosis: true },
  });
  expect(await read(b)).toMatchObject({ data: { background_diagnosis: true } });
  const diagnosticRuntime = panel.getByLabel("问题诊断 Agent");
  await expect(diagnosticRuntime).toHaveValue("");
  await expect(diagnosticRuntime.locator('option[value=""]')).toHaveText(
    "平台默认",
  );
  await diagnose.click();
  await expect(diagnose).not.toBeChecked();
  await expect(diagnosticRuntime).toHaveCount(0);
  await expect
    .poll(() => read(a))
    .toMatchObject({
      revision: 3,
      data: { ...defaults, observe: true, diagnose: false },
    });
  await advanced(panel);
  await panel.getByLabel("参考同一 Agent 在其他项目的通用经验").uncheck();
  await panel.getByLabel("新建个人工作方法时，默认在失败后自动反思").check();
  await panel.getByText("不接收的经验").click();
  await panel.getByLabel("重试前核对原操作回执").check();
  await panel.getByRole("button", { name: "保存经验设置" }).click();
  await expect
    .poll(() => read(a))
    .toMatchObject({
      revision: 4,
      data: {
        ...defaults,
        receive: false,
        auto_reflect: true,
        blocked: ["retry_effects"],
        // A form keeps the settings it does not show.
        observe: true,
        diagnose: false,
      },
    });
  expect(await read(b)).toMatchObject({ revision: 1, data: defaults });
  const stale = await kernel.rpc("workflow.improvement.experience", {
    command_id: crypto.randomUUID(),
    project_id: a,
    target: a,
    expected_revision: 1,
    payload: { preferences: defaults },
  });
  expect(stale.error).toMatchObject({ data: { code: "revision_conflict" } });
  const wrong = await kernel.rpc("workflow.improvement.experience", {
    command_id: crypto.randomUUID(),
    project_id: b,
    target: a,
    expected_revision: 1,
    payload: { preferences: defaults },
  });
  expect(wrong.error).toBeDefined();
});

test("个人方法从项目覆盖选择岗位，预填步骤和输出，不会自动授权采用", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "个人方法预填");
  const empty = await kernel.rpc("query.workflow_improvement", {
    project_id: project,
    view: "coverage",
  });
  expect(empty.error).toBeUndefined();
  expect(empty.result?.roles).toEqual([]);
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    if (
      call.method !== "query.workflow_improvement" ||
      call.params?.project_id !== project
    )
      return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.params.view === "methods") return reply({ methods: [] });
    if (call.params.view !== "coverage") return route.fallback();
    const role = {
      agent: "分析师",
      role: "业务分析",
      agent_ref: "analyst:4",
      model_ref: "model:2",
      harness_ref: "dsh:3",
      runtime_override: true,
      rsi: { mode: "inherit" },
      steps: [{ step: "assess", name: "分析", port: "response" }],
    };
    return reply({
      roles: [
        role,
        {
          ...role,
          agent: "已禁用",
          agent_ref: "other:1",
          rsi: { mode: "disabled" },
        },
      ],
      workflow_ref: "flow:3",
      reviewers: [{ id: "independent:1", name: "评审" }],
    });
  });
  const panel = await advanced(await settings(page, project));
  await panel.getByText("配置改进策略").click();
  await panel.getByLabel("改进目标").selectOption("skill");
  await panel.getByLabel("个人工作方法（使用内核提案与反馈流程）").check();
  const picker = panel.getByLabel("从项目岗位填入目标与评测步骤");
  await expect(picker.locator('option[value="1"]')).toBeDisabled();
  await picker.selectOption("0");
  await expect(panel.getByLabel("目标业务 Agent", { exact: true })).toHaveValue(
    "analyst:4",
  );
  await expect(panel.getByLabel("基线流程", { exact: true })).toHaveValue(
    "flow:3",
  );
  await expect(panel.getByLabel("触发步骤")).toHaveValue("assess");
  await expect(panel).toContainText("项目覆盖 · model:2 · dsh:3");
  expect(
    JSON.parse(await panel.locator("textarea[name=target]").inputValue()),
  ).toEqual({ evaluation_step: "assess", evaluation_port: "response" });
  await expect(
    panel.getByLabel("独立验收通过后自动采用此方法"),
  ).not.toBeChecked();
});

test("等您处理：一句话说明问题，证据按需展开，改判按读到的修订提交", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "问题发现");
  const empty = await kernel.rpc("query.workflow_improvement", {
    project_id: project,
    view: "findings",
    status: "observing",
  });
  expect(empty.error).toBeUndefined();
  expect(empty.result).toMatchObject({ observing: true, items: [] });

  const id = "improvement_finding:" + "f".repeat(64);
  const seen = {
    signal: "call_refused",
    place: "domain.install",
    form: "缺少输入 <n> 的说明",
    count: 6,
    first: 1764547200000,
    last: 1764550800000,
  };
  const sent: Record<string, unknown>[] = [];
  let judged = false;
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (params.project_id !== project) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "workflow.improvement.experience") {
      sent.push(params);
      judged = true;
      return reply({ id, revision: 5 });
    }
    if (call.method !== "query.workflow_improvement") return route.fallback();
    if (params.view === "finding")
      return reply({
        id,
        revision: 4,
        evidence: [{ id: "e1", at: seen.last, evidence: "event:41" }],
      });
    if (params.view !== "findings") return route.fallback();
    if (!["waiting", "classified"].includes(params.status))
      return reply({ observing: true, items: [] });
    return reply({
      observing: true,
      items: [
        {
          id,
          revision: judged ? 5 : 4,
          data: {
            ...seen,
            status: "classified",
            category: judged ? "process" : "platform",
            disposition: "repair",
            cause: judged ? "流程没有要求先填说明" : "拒绝信息没有说明缺哪一项",
            proposal: "在拒绝信息里写出字段名",
            judged: { by: judged ? "operator" : "diagnosis" },
          },
        },
      ],
    });
  });

  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "等您处理" });
  await expect(list).toContainText("等您处理（1）");
  await expect(list).toContainText("平台 拒绝信息没有说明缺哪一项");
  await expect(list).toContainText("出现 6 次 · domain.install");
  await expect(
    list.getByRole("button", { name: "交给源码项目修复" }),
  ).toBeVisible();
  await captureWorkbench(page, "improvement");
  // The rest is read when it is asked for.
  await expect(list).not.toContainText("平台拒绝调用");
  await list.getByRole("button", { name: "查看证据" }).click();
  await expect(list).toContainText("平台拒绝调用：缺少输入 <n> 的说明");
  await expect(list).toContainText("平台 · 需要修复 · 只读诊断");
  await expect(list).not.toContainText("GPT 只读诊断");
  await expect(list).toContainText("在拒绝信息里写出字段名");
  await expect(list).toContainText("记录 event:41");
  expect(await fits(panel)).toBe(true);

  await list.getByText("改判或重新诊断", { exact: true }).click();
  await list.getByLabel("类别").selectOption("process");
  await list.getByLabel("理由").fill("流程没有要求先填说明");
  expect(sent).toEqual([]);
  await list.getByRole("button", { name: "保存判断" }).click();
  await expect(list).toContainText("流程 · 需要修复 · 操作员判断");
  await expect(list).toContainText("流程 流程没有要求先填说明");
  expect(sent).toHaveLength(1);
  expect(sent[0]).toMatchObject({
    target: id,
    expected_revision: 4,
    payload: {
      finding: {
        action: "judge",
        category: "process",
        disposition: "repair",
        reason: "流程没有要求先填说明",
      },
    },
  });
});

test("转交修复：源码项目按仓库自动找到，接收设置由平台填写并随确认保存，上线后观察复发", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "发现方");
  const owner = await create(kernel, "源码方");
  const id = "improvement_finding:" + "c".repeat(64);
  const digest = "d".repeat(64);
  const issue = { schema_version: 1, place: "tool:spec.lint", cause: "缺说明" };
  const data: Record<string, unknown> = {
    signal: "call_refused",
    place: "tool:spec.lint",
    form: "缺少底稿",
    count: 4,
    first: 1764547200000,
    last: 1764550800000,
    status: "classified",
    category: "platform",
    disposition: "repair",
    cause: "拒绝时没有说明如何获得底稿",
    judged: { by: "diagnosis" },
  };
  const sent: Record<string, unknown>[] = [];
  const preferences: Record<string, unknown> = {
    provide: true,
    receive: false,
    observe: true,
    diagnose: true,
  };
  let stopped = false;
  let configured = 0;
  let sources: object = {
    platform: { repository: "o/platform", reason: "没有项目连接 o/platform" },
    process: { reason: "本项目所属的包没有声明源码仓库" },
  };
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (![project, owner].includes(params.project_id)) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "workflow.improvement.configure") {
      sent.push(params);
      configured = 1;
      return reply({ revision: 1 });
    }
    if (call.method === "workflow.improvement.experience") {
      if (params.payload.preferences) {
        Object.assign(preferences, params.payload.preferences);
        return reply({ revision: 2, data: preferences });
      }
      sent.push(params);
      if (params.payload.repair)
        return reply({ request_id: "workflow_improvement_request:9", digest });
      const step = params.payload.finding;
      if (step.action === "hand_over") {
        data.status = "repairing";
        data.repair = { round: 1, ...step };
      } else if (step.action === "return") {
        const returned = { at: 1764555000000, reason: step.reason };
        data.repairs = [{ ...(data.repair as object), returned }];
        data.status = "classified";
        delete data.repair;
        stopped = false;
      } else {
        data.status = "watching";
        data.repair = {
          ...(data.repair as object),
          version: step.version,
          deployed_at: 1764560000000,
          clean: 2,
        };
      }
      return reply({ id, revision: 2 });
    }
    if (call.method !== "query.workflow_improvement") return route.fallback();
    if (params.view === "experience")
      return reply({ revision: 1, data: preferences });
    if (params.view === "source_projects") return reply(sources);
    if (params.id === "workflow_improvement_request:9")
      return reply({
        data: stopped
          ? { status: "blocked", reason: "项目选择已改变" }
          : { status: "delivering" },
      });
    if (params.view === "receiver")
      return reply({
        policy_id: "finding-repairs",
        revision: configured,
        wait: { state: "waiting_credentials", reason: "请先登录 Codex" },
        ready: configured === 1,
        title: params.project_id === owner ? "平台源码" : "业务项目",
        ...(params.project_id === owner
          ? { policy: { policy_id: "finding-repairs", enabled: true } }
          : { reason: "本项目当前的流程不能承接平台改进" }),
      });
    if (params.view === "finding")
      return reply({
        id,
        revision: 1,
        evidence: [],
        repair: { issue, digest },
      });
    if (params.view !== "findings") return route.fallback();
    const shown =
      params.status === "waiting"
        ? ["classified", "repairing"].includes(String(data.status))
        : params.status === data.status;
    const items = shown ? [{ id, revision: 1, data }] : [];
    return reply({ observing: true, items });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "等您处理" });
  const next = list.getByRole("button", { name: "交给源码项目修复" });
  await next.click();
  await expect(list.getByRole("alert")).toHaveText("没有项目连接 o/platform");
  const confirm = list.getByRole("button", { name: "确认转交" });
  await expect(confirm).toBeDisabled();
  // Nobody chooses the project. The page says which one it is, or why there is none.
  await expect(panel.getByLabel("平台和流程问题交给")).toHaveCount(0);
  const shown = panel.getByRole("region", { name: "源码项目" });
  await expect(shown).toContainText(
    "流程问题 · 本项目所属的包没有声明源码仓库",
  );
  sources = {
    platform: { repository: "o/platform", project_id: project, title: "业务" },
    process: { reason: "本项目所属的包没有声明源码仓库" },
  };
  await page.reload();
  await next.click();
  await expect(list.getByRole("alert")).toHaveText(
    "本项目当前的流程不能承接平台改进",
  );
  await expect(confirm).toBeDisabled();
  sources = {
    platform: { repository: "o/platform", project_id: owner, title: "源码方" },
    process: { reason: "本项目所属的包没有声明源码仓库" },
  };
  await page.reload();
  await next.click();
  await expect(shown).toContainText("o/platform · 由项目 源码方 修复");
  await expect(list).toContainText("接收项目：平台源码（o/platform）");
  // A missing login is told with the way to it. It does not hold the hand-over back.
  await expect(list).toContainText("等待登录凭据 · 请先登录 Codex");
  await list.getByRole("button", { name: "去登录" }).click();
  await expect(
    page.getByRole("region", { name: "默认 Agent Harness 配置" }),
  ).toBeInViewport();
  await list.getByText("核对转交内容").click();
  await expect(list).toContainText('"cause": "缺说明"');
  await expect(confirm).toBeEnabled();
  expect(await fits(panel)).toBe(true);
  expect(sent).toEqual([]);
  await confirm.click();
  // The person confirmed once: the grant and the hand-over follow from it.
  await expect(list).toContainText("修复中");
  expect(sent[0]).toMatchObject({
    project_id: owner,
    target: owner,
    expected_revision: 0,
    payload: { policy_id: "finding-repairs", enabled: true },
  });
  expect(sent[1]).toMatchObject({
    project_id: owner,
    target: "finding-repairs",
    expected_revision: 1,
    payload: { repair: { issue, digest } },
  });
  expect(sent[2]).toMatchObject({
    project_id: project,
    target: id,
    payload: {
      finding: {
        action: "hand_over",
        project_id: owner,
        request_id: "workflow_improvement_request:9",
        digest,
      },
    },
  });
  // The request stops without a repair: the finding can be handed over again.
  stopped = true;
  await page.reload();
  await list.getByRole("button", { name: "查看证据" }).click();
  await expect(list).toContainText("修复请求已停止：项目选择已改变");
  await list.getByRole("button", { name: "退回待处理，重新转交" }).click();
  await list.getByRole("button", { name: "查看证据" }).click();
  await expect(list).toContainText("第 1 次转交没有完成");
  expect(sent.at(-1)).toMatchObject({
    target: id,
    payload: {
      finding: { action: "return", reason: "修复请求已停止：项目选择已改变" },
    },
  });
  await next.click();
  await confirm.click();
  await expect(list).toContainText("修复中");
  await list.getByRole("button", { name: "修复已上线" }).click();
  await list.getByLabel("修复所在的版本或提交").fill("abc123");
  await list.getByRole("button", { name: "开始观察是否复发" }).click();
  await expect(list).toContainText("目前没有需要您处理的问题");
  await panel.getByText("全部问题", { exact: true }).click();
  const all = panel.getByRole("region", { name: "全部问题" });
  await expect(all).toContainText("没有这类问题");
  await all.getByLabel("状态").selectOption("watching");
  await all.getByRole("button", { name: "查看证据" }).click();
  await expect(all).toContainText("之后正常 2 次");
  data.repairs = [{ round: 1, version: "abc123", recurred_at: 1764570000000 }];
  data.status = "classified";
  delete data.repair;
  await page.reload();
  await expect(list).toContainText("修过但又出现");
  await list.getByRole("button", { name: "查看证据" }).click();
  await expect(list).toContainText("第 1 次修复（abc123）没有根治");
  // Corrected in the source this time, without another hand-over.
  await list.getByText("标记为已修复", { exact: true }).click();
  await list.getByLabel("修复所在的版本或提交").fill("def456");
  await list.getByRole("button", { name: "开始观察是否复发" }).click();
  await expect(list).toContainText("目前没有需要您处理的问题");
  expect(sent.at(-1)).toMatchObject({
    target: id,
    payload: { finding: { action: "deployed", version: "def456" } },
  });
  await panel.getByText("全部问题", { exact: true }).click();
  await all.getByLabel("状态").selectOption("watching");
  await expect(all).toContainText("已修复，观察是否复发");
  await all.getByRole("button", { name: "查看证据" }).click();
  await expect(all).toContainText("直接在源码修复 · 版本 def456");
});

test("同因、触发和更正显示在问题上，各阶段写明执行者，重新归因逐条送回诊断", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "归因");
  const key = (letter: string) => "improvement_finding:" + letter.repeat(64);
  const [lead, twin, old, told] = ["a", "b", "c", "e"].map(key);
  const base = {
    signal: "call_refused",
    place: "tool:spec.lint",
    form: "缺少底稿",
    count: 3,
    first: 1764547200000,
    last: 1764550800000,
    status: "classified",
    category: "platform",
    disposition: "repair",
  };
  const rows = new Map<string, { revision: number; data: object }>(
    Object.entries({
      [lead]: {
        ...base,
        number: 12,
        cause: "拒绝时没有说明底稿从哪来",
        same_cause: [twin],
        judged: { by: "diagnosis" },
      },
      [twin]: {
        ...base,
        number: 13,
        cause: "同一处校验只报第一项",
        same_cause: [lead],
        judged: { by: "diagnosis", finding_id: lead },
      },
      [told]: { ...base, cause: "人工写的结论", judged: { by: "operator" } },
      [old]: {
        ...base,
        status: "ignored",
        cause: "岗位没有读说明",
        category: "agent",
        judged: { by: "diagnosis" },
        corrected: { by: lead, reason: "说明里没有写", at: 1764550800000 },
      },
    }).map(([id, data]) => [id, { revision: 1, data }]),
  );
  const accepted = {
    status: "delivering",
    delivery_execution_id: "run-7",
    policy: { proposer_ref: "platform-agent:4" },
  };
  const linked = [
    {
      finding_id: twin,
      number: 13,
      relation: "same_cause",
      reason: "同一处校验",
      cause: "同一处校验只报第一项",
      category: "platform",
      place: "tool:spec.lint",
      status: "classified",
    },
    {
      finding_id: old,
      number: 7,
      relation: "triggers",
      reason: "先出错的是这里",
      cause: "岗位没有读说明",
      category: "agent",
      place: "step:draft",
      status: "ignored",
      corrected: true,
    },
  ];
  const sent: { target: string; expected_revision: number }[] = [];
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (params.project_id !== project) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "workflow.improvement.experience") {
      sent.push(params);
      const row = rows.get(params.target)!;
      expect(params.expected_revision).toBe(row.revision);
      rows.set(params.target, {
        revision: row.revision + 1,
        data: { ...base, status: "observing" },
      });
      // Leaving the cause changes the twin as well.
      const other = rows.get(twin)!;
      if (params.target === lead)
        rows.set(twin, { ...other, revision: other.revision + 1 });
      return reply({ revision: row.revision + 1 });
    }
    if (call.method !== "query.workflow_improvement") return route.fallback();
    if (params.id === "workflow_improvement_request:9")
      return reply({ id: params.id, revision: 3, data: accepted });
    if (params.view === "finding")
      return reply({
        id: params.id,
        ...rows.get(params.id)!,
        evidence: [],
        linked: params.id === lead ? linked : [],
      });
    if (params.view === "source_projects")
      return reply({
        platform: {
          repository: "o/platform",
          project_id: project,
          title: "平台源码",
        },
        process: { reason: "没有声明" },
      });
    if (params.view !== "findings") return route.fallback();
    const items = [...rows]
      .map(([id, row]) => ({ id, ...row, linked: id === lead ? linked : [] }))
      .filter(({ data }) => {
        const { status } = data as typeof base;
        return params.status === "waiting"
          ? ["classified", "repairing"].includes(status)
          : status === params.status;
      });
    return reply({ observing: true, items });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "等您处理" });
  const first = list.locator(".finding").first();
  await expect(first).toContainText("同一根因还有 1 条");
  await expect(first.locator(".finding-title")).toContainText("#12");
  await expect(first).toContainText("关联问题：#13 同一根因、#7 由本问题引起");
  await first.getByRole("button", { name: "打开问题 #13" }).click();
  await expect(page).toHaveURL(/settings_finding=improvement_finding%3Ab{64}/);
  await first.getByRole("button", { name: "查看证据" }).click();
  const related = first.getByRole("region", { name: "关联问题" });
  await expect(related).toContainText("同一根因 · 同一处校验只报第一项");
  await expect(related).toContainText("由本问题引起 · 岗位没有读说明");
  await expect(related).toContainText("诊断已更正，不需要处理");
  const stages = first.getByRole("region", { name: "修复进度" });
  const now = stages.locator("[aria-current=step]");
  await expect(now).toContainText("确定源码项目 · 进行中 · 程序");
  await expect(now).toContainText("等您转交");
  expect(await fits(panel)).toBe(true);

  await panel.getByText("全部问题", { exact: true }).click();
  const all = panel.getByRole("region", { name: "全部问题" });
  await all.getByLabel("状态").selectOption("ignored");
  await expect(all).toContainText("诊断已更正");
  await all.getByRole("button", { name: "查看证据" }).click();
  await expect(all).toContainText("原来的诊断已更正：说明里没有写");

  // The request in the source project says how far the repair has come.
  const row = rows.get(lead)!;
  rows.set(lead, {
    revision: 2,
    data: {
      ...row.data,
      status: "repairing",
      repair: {
        round: 1,
        project_id: project,
        request_id: "workflow_improvement_request:9",
      },
    },
  });
  await page.reload();
  await first.getByRole("button", { name: "查看证据" }).click();
  await expect(now).toContainText(
    "修改与独立评审 · 进行中 · 源码项目的研发流程",
  );
  await expect(stages).toContainText(
    "提案立项 · 已完成 · DevDesk 管家（平台改进） · platform-agent:4",
  );
  await expect(stages).toContainText("修复请求：正在交付");
  await expect(stages).toContainText(
    "确定源码项目 · 已完成 · 程序 · 平台源码（o/platform）",
  );

  rows.set(lead, { ...row, revision: 3 });
  await page.reload();
  await list.getByRole("button", { name: "重新归因", exact: true }).click();
  await expect(list).toContainText("2 条问题会回到诊断队列");
  expect(sent).toEqual([]);
  await list.getByRole("button", { name: "确认重新归因" }).click();
  await expect.poll(() => sent.length).toBe(2);
  expect(sent.map(({ target }) => target)).toEqual([lead, twin]);
  await expect(list).toContainText("等您处理（1）");
  await expect(list).toContainText("人工写的结论");
});

test("经验教训：草稿由人改写后才启用，列表显示用后的好坏并可停用", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "经验教训");
  const id = "improvement_finding:" + "e".repeat(64);
  const sent: Record<string, unknown>[] = [];
  const lessons: Record<string, unknown>[] = [];
  let status = "classified";
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (params.project_id !== project) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "workflow.improvement.experience") {
      sent.push(params);
      if (params.payload.finding) {
        status = "watching";
        lessons.push({
          id: "lesson-1",
          revision: 1,
          data: { ...params.payload.finding, status: "active" },
          stats: { used: 5, helpful: 2, harmful: 3 },
        });
      } else
        lessons[0].data = {
          ...(lessons[0].data as object),
          status: "suspended",
        };
      return reply({ revision: 2 });
    }
    if (call.method !== "query.workflow_improvement") return route.fallback();
    if (params.view === "lessons") return reply({ items: lessons });
    if (params.view === "replay")
      return reply({
        replayable: false,
        reason: "这一步要读写工作区，冻结输入不足以还原当时的环境",
      });
    if (params.view === "finding")
      return reply({
        id,
        revision: 1,
        evidence: [],
        lesson: { agent_ref: "engineer:3", title: "漏填", lesson: "补齐字段" },
      });
    if (params.view !== "findings") return route.fallback();
    const data = {
      signal: "rework",
      place: "step:implement",
      form: "rework · E3",
      count: 2,
      status,
      category: "agent",
      disposition: "repair",
      cause: "漏填字段",
      judged: { by: "operator" },
    };
    const shown = params.status === "waiting" && status === "classified";
    const items = shown ? [{ id, revision: 1, data }] : [];
    return reply({ observing: true, items });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "等您处理" });
  const kept = panel.getByRole("region", { name: "经验教训" });
  await expect(kept).toContainText("还没有经您确认的经验教训");
  await expect(list).toContainText("步骤 implement");
  await expect(
    list.getByRole("button", { name: "交给源码项目修复" }),
  ).toHaveCount(0);
  await list.getByRole("button", { name: "查看证据" }).click();
  await list.getByText("只重放这一步", { exact: true }).click();
  await expect(list).toContainText("不能重放：这一步要读写工作区");
  await list.getByRole("button", { name: "写成经验教训" }).click();
  await list.locator("textarea[name=lesson]").fill("提交前逐项核对必填字段");
  expect(sent).toEqual([]);
  await list.getByRole("button", { name: "确认启用" }).click();
  await expect(list).toContainText("目前没有需要您处理的问题");
  expect(sent[0]).toMatchObject({
    target: id,
    payload: {
      finding: {
        action: "learn",
        title: "漏填",
        lesson: "提交前逐项核对必填字段",
      },
    },
  });
  await expect(kept).toContainText("生效中的经验教训（1）");
  await expect(kept).toContainText("用过 5 次，有用 2，有害 3");
  expect(await fits(panel)).toBe(true);
  await kept.getByRole("button", { name: "停用" }).click();
  await expect(kept).toContainText("生效中的经验教训（0）");
  await kept.getByText("未生效（1）").click();
  await expect(kept).toContainText("已停用");
  expect(sent[1]).toMatchObject({
    target: "lesson-1",
    expected_revision: 1,
    payload: { lesson: "suspend" },
  });
});

test("跨项目发布只确认服务器预览的正文、适用条件和摘要", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "方法导出");
  const id = "workflow_improvement_request:" + crypto.randomUUID();
  const candidate = "a".repeat(64);
  const exported = {
    body: "验证重试后的回执",
    applies_when: "网络间歇中断",
    digest: "b".repeat(64),
  };
  let published = false;
  const actions: string[] = [];
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const p = call.params || {};
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (p.project_id !== project) return route.fallback();
    if (call.method === "query.workflow_improvement" && p.id === id) {
      if (p.view === "experience")
        return reply(
          published
            ? { revision: 1, data: { status: "published", ...exported } }
            : { revision: 0, data: { status: "unpublished" } },
        );
      return reply({
        id,
        revision: 7,
        data: {
          status: "finished",
          attempt: 1,
          asset: "skill",
          origin: { kind: "discussion" },
          policy: { skill: { personal: { method_id: "method" } } },
          candidate_digest: candidate,
          candidate: {
            classification: "general",
            body: "本地项目说明",
            applies_when: "本地适用条件",
          },
          adoption: { skill_ref: "revision:2", agent_ref: "daily:2" },
          independent_review: { receipt: { approve: true, portable: true } },
        },
      });
    }
    if (call.method === "workflow.improvement.experience" && p.target === id) {
      expect(p.expected_revision).toBe(0);
      expect(p.payload.candidate_digest).toBe(candidate);
      actions.push(p.payload.publication);
      if (p.payload.publication === "preview")
        return reply({
          revision: actions.length === 1 ? 1 : 0,
          export: exported,
        });
      expect(p.payload).toEqual({
        publication: "publish",
        candidate_digest: candidate,
        export_digest: exported.digest,
      });
      published = true;
      return reply({ revision: 1, data: { status: "published", ...exported } });
    }
    return route.fallback();
  });
  const panel = await settings(page, project);
  await advanced(panel);
  await panel.getByLabel("改进请求 ID").fill(id);
  await panel.getByRole("button", { name: "打开请求" }).click();
  await panel.getByText("跨项目发布 · 未发布").click();
  const confirm = panel.getByRole("button", { name: "确认发布此版本" });
  await expect(confirm).toHaveCount(0);
  const requestPreview = panel.getByRole("button", { name: "预览共享内容" });
  await requestPreview.click();
  await expect(panel.getByText(/预览无效，请重新核对版本/)).toBeVisible();
  await expect(confirm).toHaveCount(0);
  await requestPreview.click();
  const preview = panel.getByRole("region", { name: "共享内容预览" });
  for (const value of Object.values(exported))
    await expect(preview).toContainText(value);
  await expect(preview).not.toContainText("本地项目说明");
  expect(actions).toEqual(["preview", "preview"]);
  await confirm.click();
  await expect(panel.getByText("跨项目发布 · 已发布")).toBeVisible();
  expect(actions).toEqual(["preview", "preview", "publish"]);
});

test.describe("属于领域包的项目", () => {
  // Both built-in packages are installed before a test starts.
  test.describe.configure({ timeout: 300_000 });
  test.use({
    forceDomainIframe: true,
    offlineDocker: true,
    domainPackages: [softwarePackage, onboardingPackage],
  });

  async function owned(kernel: Kernel, domain: string, title: string) {
    const active = await kernel.rpc("query.domain.active", {
      domain_id: domain,
    });
    const { epoch } = (
      active.result as { domains: { id: string; epoch: number }[] }
    ).domains.find((entry) => entry.id === domain)!;
    const { result, error } = await kernel.rpc("domain.project.create", {
      domain_id: domain,
      epoch,
      title,
      command_id: crypto.randomUUID(),
    });
    expect(error).toBeUndefined();
    return { id: String(result!.id), domain_id: domain, domain_epoch: epoch };
  }

  test("从包页面点转交，直接到设置里的那条问题，并跨包完成转交", async ({
    page,
    kernel,
  }) => {
    const from = await owned(kernel, "domain-onboarding", "接入项目");
    const source = await owned(kernel, "software-development", "平台源码");
    const scope = ({ domain_id, domain_epoch }: typeof from) => ({
      domain_id,
      domain_epoch,
    });
    const wanted = "improvement_finding:" + "b".repeat(64);
    const finding = (id: string, cause: string) => ({
      id,
      revision: 1,
      data: {
        signal: "call_refused",
        place: "tool:spec.lint",
        form: "缺少底稿",
        count: 4,
        first: 1764547200000,
        last: 1764550800000,
        status: "classified",
        category: "platform",
        disposition: "repair",
        cause,
        judged: { by: "diagnosis" },
      },
    });
    const others = [..."0123456789"].map((n) =>
      finding("improvement_finding:" + n.repeat(64), "另一条问题 " + n),
    );
    const items = [...others, finding(wanted, "要转交的那条问题")];
    const issue = { schema_version: 1, cause: "要转交的那条问题" };
    const digest = "d".repeat(64);
    const sent: Record<string, unknown>[] = [];
    await page.route("**/rpc", async (route) => {
      const call = operationCall(route.request());
      const params = call.params || {};
      const reply = (result: object) =>
        route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
      if (call.method === "workflow.improvement.experience") {
        sent.push(params);
        return params.payload.repair
          ? reply({ request_id: "workflow_improvement_request:9" })
          : reply({ id: wanted, revision: 2 });
      }
      if (call.method !== "query.workflow_improvement") return route.fallback();
      if (params.view === "findings" && params.project_id === from.id)
        return reply({ observing: true, items });
      if (params.view === "finding")
        return reply({
          ...items.find(({ id }) => id === params.id),
          evidence: [],
          repair: { issue, digest },
        });
      if (params.view === "source_projects")
        return reply({
          platform: {
            repository: "xfork24/devdesk",
            project_id: source.id,
            title: "平台源码",
          },
          process: { reason: "没有项目连接" },
        });
      if (params.view === "receiver" && params.project_id === source.id)
        return reply({
          policy_id: "finding-repairs",
          revision: 1,
          ready: true,
          title: "平台源码",
        });
      return route.fallback();
    });

    await page.goto(
      `/?domain=domain-onboarding&view=domain-onboarding.home&tab=improvement&project_id=${from.id}`,
    );
    const inside = page
      .frameLocator("iframe.domain-sandbox-frame")
      .getByRole("listitem")
      .filter({ hasText: "要转交的那条问题" });
    await inside
      .getByRole("button", { name: "到“设置”里转交修复" })
      .first()
      .click();

    const panel = page.getByRole("region", { name: "项目改进" });
    await expect(panel).toBeVisible();
    await expect(page.getByText("已选项目不可用")).toHaveCount(0);
    const target = panel
      .getByRole("listitem")
      .filter({ hasText: "要转交的那条问题" });
    const confirm = target.getByRole("button", { name: "确认转交" });
    await expect(confirm).toBeVisible();
    await expect(target).toBeInViewport();
    await expect(panel.getByRole("button", { name: "确认转交" })).toHaveCount(
      1,
    );
    await expect(confirm).toBeEnabled();
    await confirm.click();
    await expect.poll(() => sent.length).toBe(2);
    // Each side is written under the package that owns it.
    expect(sent[0]).toMatchObject({ project_id: source.id, ...scope(source) });
    expect(sent[1]).toMatchObject({ project_id: from.id, ...scope(from) });
  });

  test("设置页列出各包的项目，读写都带所属包，授权块刷新后仍只有一份", async ({
    page,
    kernel,
  }) => {
    const errors: string[] = [];
    page.on("console", (message) => {
      if (message.type() === "error") errors.push(message.text());
    });
    const project = await owned(kernel, "domain-onboarding", "接入项目");
    const panel = await settings(page, project.id);
    const observe = panel.getByLabel("自动发现问题");
    for (const on of [false, true, false, true]) {
      await observe.click();
      await expect(observe).toBeChecked({ checked: on });
    }
    await expect(panel.getByRole("alert")).toHaveCount(0);
    await expect(panel.getByText("三类改进的授权与验证范围")).toHaveCount(1);
    expect(errors.filter((text) => text.includes("same key"))).toEqual([]);
  });
});
