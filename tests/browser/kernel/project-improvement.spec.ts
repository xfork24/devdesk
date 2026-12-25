import type { Page } from "@playwright/test";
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

test("真实 Host 保存项目改进策略，拒绝越权目标、过期修订和无效启用", async ({
  page,
  kernel,
}) => {
  const project = await create(kernel, "版本控制");
  const other = await create(kernel, "另一项目");
  const panel = await settings(page, project);
  await expect(panel).toContainText("未配置");
  await panel.getByText("配置改进策略").click();
  for (const label of [
    "基线流程修订",
    "触发步骤",
    "失败代码",
    "提案 Agent 修订",
    "提案流程修订",
    "反馈流程修订",
    "必需 Skill 修订",
  ]) {
    await panel.getByLabel(label).fill("disabled-fixture:1");
  }
  const paired = panel.getByLabel("配对评价与独立评审");
  await expect(panel).toContainText("仅试跑");
  await paired.check();
  await panel.getByLabel("独立评审 Agent 修订").fill("reviewer:1");
  await panel.getByLabel("只读评审流程修订").fill("review:1");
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
  await panel.getByLabel("改进请求 ID").fill(id);
  await panel.getByRole("button", { name: "打开请求" }).click();
  await expect(panel).toContainText("架构师");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await page.getByLabel("项目范围", { exact: true }).selectOption(project);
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
  expect(
    await panel.evaluate(
      (element) => element.scrollWidth <= element.clientWidth + 1,
    ),
  ).toBe(true);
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
  const panel = await settings(page, project);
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
    expect(
      await panel.evaluate(
        (element) => element.scrollWidth <= element.clientWidth + 1,
      ),
    ).toBe(true);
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
  await panel.getByText("跨项目经验与新策略默认值").click();
  await panel.getByLabel("参考同一 Agent 在其他项目的通用观察").uncheck();
  await panel.getByLabel("新个人策略默认在匹配失败时反思").check();
  await panel.getByLabel("重试前核对原操作回执").check();
  await panel.getByRole("button", { name: "保存经验设置" }).click();
  await expect
    .poll(() => read(a))
    .toMatchObject({
      revision: 2,
      data: {
        ...defaults,
        receive: false,
        auto_reflect: true,
        blocked: ["retry_effects"],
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
  const panel = await settings(page, project);
  await panel.getByText("配置改进策略").click();
  await panel.getByLabel("改进目标").selectOption("skill");
  await panel.getByLabel("个人工作方法（使用内核提案与反馈流程）").check();
  const picker = panel.getByLabel("从项目岗位填入目标与评测步骤");
  await expect(picker.locator('option[value="1"]')).toBeDisabled();
  await picker.selectOption("0");
  await expect(panel.getByLabel("目标业务 Agent 修订")).toHaveValue(
    "analyst:4",
  );
  await expect(panel.getByLabel("基线流程修订")).toHaveValue("flow:3");
  await expect(panel.getByLabel("触发步骤")).toHaveValue("assess");
  await expect(panel).toContainText("项目覆盖 · model:2 · dsh:3");
  expect(
    JSON.parse(await panel.locator("textarea[name=target]").inputValue()),
  ).toEqual({ evaluation_step: "assess", evaluation_port: "response" });
  await expect(
    panel.getByLabel("独立验收通过后自动采用此方法"),
  ).not.toBeChecked();
});

test("发现的问题：新项目已在观察，列表给出归类和证据，人工判断按读到的修订提交", async ({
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
    if (params.status !== "classified")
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
  const list = panel.getByRole("region", { name: "发现的问题" });
  await expect(list).toContainText("没有这类问题");
  await list.getByLabel("状态").selectOption("classified");
  await expect(list).toContainText("平台拒绝调用 · domain.install");
  await expect(list).toContainText("出现 6 次");
  await expect(list).toContainText("平台 · 需要修复 · GPT 只读诊断");
  await expect(list).toContainText("建议：在拒绝信息里写出字段名");
  await list.getByRole("button", { name: "查看证据" }).click();
  await expect(list).toContainText("记录 event:41");
  expect(
    await panel.evaluate(
      (element) => element.scrollWidth <= element.clientWidth + 1,
    ),
  ).toBe(true);

  await list.getByText("人工判断", { exact: true }).click();
  await list.getByLabel("类别").selectOption("process");
  await list.getByLabel("理由").fill("流程没有要求先填说明");
  expect(sent).toEqual([]);
  await list.getByRole("button", { name: "保存判断" }).click();
  await expect(list).toContainText("流程 · 需要修复 · 操作员判断");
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

test("转交修复：人核对脱敏内容并选定接收策略，上线后观察，再次出现时说明没有根治", async ({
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
  await page.route("**/rpc", async (route) => {
    const call = route.request().postDataJSON();
    const params = call.params || {};
    if (![project, owner].includes(params.project_id)) return route.fallback();
    const reply = (result: object) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: call.id, result } });
    if (call.method === "workflow.improvement.experience") {
      sent.push(params);
      if (params.payload.repair)
        return reply({ request_id: "workflow_improvement_request:9" });
      const step = params.payload.finding;
      if (step.action === "hand_over") {
        data.status = "repairing";
        data.repair = { round: 1, ...step };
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
    if (params.view === "policies")
      return reply({
        items:
          params.project_id === owner
            ? [
                {
                  policy_id: "repairs",
                  revision: 3,
                  enabled: true,
                  matching: { sources: ["finding"] },
                },
                {
                  policy_id: "failures",
                  revision: 1,
                  enabled: true,
                  matching: { sources: ["workflow_failure"] },
                },
              ]
            : [],
      });
    if (params.view === "finding")
      return reply({
        id,
        revision: 1,
        evidence: [],
        repair: { issue, digest },
      });
    if (params.view !== "findings") return route.fallback();
    const items =
      params.status === data.status ? [{ id, revision: 1, data }] : [];
    return reply({ observing: true, items });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "发现的问题" });
  const status = list.getByLabel("状态");
  await status.selectOption("classified");
  await list.getByText("转交修复", { exact: true }).click();
  await expect(list).toContainText("该项目没有启用接收问题的源码交付策略");
  const confirm = list.getByRole("button", { name: "确认转交" });
  await expect(confirm).toBeDisabled();
  await list.getByLabel("持有源码的项目").fill(owner);
  await list.getByLabel("持有源码的项目").blur();
  const policy = list.getByLabel("接收策略");
  await expect(policy.locator("option")).toHaveText(["repairs · 版本 3"]);
  await list.getByText("核对转交内容").click();
  await expect(list).toContainText('"cause": "缺说明"');
  expect(
    await panel.evaluate(
      (element) => element.scrollWidth <= element.clientWidth + 1,
    ),
  ).toBe(true);
  expect(sent).toEqual([]);
  await confirm.click();
  await expect(list).toContainText("没有这类问题");
  expect(sent[0]).toMatchObject({
    project_id: owner,
    target: "repairs",
    expected_revision: 3,
    payload: { repair: { issue, digest } },
  });
  expect(sent[1]).toMatchObject({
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
  await status.selectOption("repairing");
  await list.getByLabel("修复所在的版本或提交").fill("abc123");
  await list.getByRole("button", { name: "已上线，开始观察" }).click();
  await expect(list).toContainText("没有这类问题");
  await status.selectOption("watching");
  await expect(list).toContainText("之后正常 2 次");
  data.repairs = [{ round: 1, version: "abc123", recurred_at: 1764570000000 }];
  data.status = "classified";
  delete data.repair;
  await status.selectOption("classified");
  await expect(list).toContainText("第 1 次修复（abc123）没有根治");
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
    const items = params.status === status ? [{ id, revision: 1, data }] : [];
    return reply({ observing: true, items });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await settings(page, project);
  const list = panel.getByRole("region", { name: "发现的问题" });
  const kept = panel.getByRole("region", { name: "经验教训" });
  await expect(kept).toContainText("还没有经人确认的经验教训");
  await list.getByLabel("状态").selectOption("classified");
  await expect(list.getByText("转交修复", { exact: true })).toHaveCount(0);
  await list.getByText("只重放这一步", { exact: true }).click();
  await expect(list).toContainText("不能重放：这一步要读写工作区");
  await list.getByText("形成经验教训", { exact: true }).click();
  await list.locator("textarea[name=lesson]").fill("提交前逐项核对必填字段");
  expect(sent).toEqual([]);
  await list.getByRole("button", { name: "确认启用" }).click();
  await expect(list).toContainText("没有这类问题");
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
  await page.reload();
  await page.getByLabel("项目范围", { exact: true }).selectOption(project);
  await expect(kept).toContainText("用过 5 次，有用 2，有害 3");
  expect(
    await panel.evaluate(
      (element) => element.scrollWidth <= element.clientWidth + 1,
    ),
  ).toBe(true);
  await kept.getByRole("button", { name: "停用" }).click();
  await expect(kept).toContainText("已停用");
  expect(sent[1]).toMatchObject({
    target: "lesson-1",
    expected_revision: 1,
    payload: { lesson: "suspend" },
  });
});
