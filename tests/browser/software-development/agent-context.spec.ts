import { operationCall } from "../support/service-operation";
import { expect, type Page } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { test } from "./fixtures";
import { softwarePackage } from "../support/artifacts";
import { workbenchCall, domainDefaults, domainEpoch } from "../support/domain";
import {
  openLoadedPackages,
  openPackageDiscussion,
  sharedEntry,
} from "../support/workbench-nav";

async function rpc(page: Page, method: string, params: object = {}) {
  const response = await page.request.post("/rpc", {
    data: await workbenchCall(page, method, params),
  });
  const value = await response.json();
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}

test("没有项目时可以选择 Agent 并查看完整能力和经验入口", async ({
  page,
}, info) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const agent =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  await page.reload();
  await openPackageDiscussion(page, "SD · 不指定项目");
  await expect(page.getByLabel("讨论角色", { exact: true })).toBeEnabled();
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await page.getByLabel("Agent", { exact: true }).selectOption(agent);
  await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
    "global",
  );
  await expect(
    page.getByRole("button", { name: "开始 / 续用讨论", exact: true }),
  ).toBeEnabled();
  const information = page.getByLabel("Agent信息", { exact: true });
  await expect(information.getByText("Agent定义", { exact: true })).toHaveCount(
    0,
  );
  const capability = information.getByRole("heading", {
    name: "Agent能力",
    exact: true,
  });
  const experience = information.getByText("角色经验", { exact: true });
  await expect(capability).toBeVisible();
  await expect(
    information.getByText("Agent Specs", { exact: true }),
  ).toBeVisible();
  expect((await experience.boundingBox())!.y).toBeGreaterThan(
    (await capability.boundingBox())!.y,
  );
  await page.getByText("角色经验", { exact: true }).click();
  await expect(page.getByText(/0\s*条经验/)).toBeVisible();
  const workspace = await rpc(page, "query.workspace");
  expect(workspace.active_project).toBeNull();
  await page.screenshot({
    path: info.outputPath("detached-agent.png"),
    fullPage: true,
  });
  await page.setViewportSize({ width: 430, height: 932 });
  expect((await experience.boundingBox())!.y).toBeGreaterThan(
    (await capability.boundingBox())!.y,
  );
  await page.screenshot({
    path: info.outputPath("detached-agent-mobile.png"),
    fullPage: true,
  });
});

test("重装领域包后仍可选择引用包内角色的全局 Agent", async ({
  page,
  kernel,
}) => {
  const domainId = "software-development";
  const roleRef = `${domainId}.role-analyst:2`;
  const call = async (method: string, params: object = {}) => {
    const reply = await kernel.rpc(method, params);
    expect(reply.error, JSON.stringify(reply.error)).toBeUndefined();
    return reply.result!;
  };
  const { epoch, active, defaults, targets } = (await call(
    "query.domain.active",
    {
      domain_id: domainId,
    },
  )) as {
    epoch: number;
    active: { digest: string };
    defaults: { role_agent_bindings: Record<string, string> };
    targets?: { isolation?: string }[];
  };
  const binding = defaults.role_agent_bindings[roleRef];
  const { records } = (await call("query.configuration_records", {
    domain_id: domainId,
    domain_epoch: epoch,
    refs: [binding],
  })) as { records: { capability_ref: string }[] };
  const agent = await call("agent.create", {
    domain_id: domainId,
    domain_epoch: epoch,
    command_id: crypto.randomUUID(),
    payload: {
      name: "讨论回归分析师",
      scope: "global",
      role_ref: roleRef,
      capability_ref: records[0].capability_ref,
      data: {},
    },
  });
  const openDiscussion = async () => {
    await page.goto(`/?domain=${domainId}&tab=discussion`);
    const content = targets?.some(({ isolation }) => isolation === "iframe")
      ? page.frameLocator("iframe.domain-sandbox-frame")
      : page;
    await content
      .getByLabel("讨论角色", { exact: true })
      .selectOption(roleRef.split(":")[0]);
    const choice = content.getByLabel("Agent", { exact: true });
    await choice.selectOption(String(agent.id));
    await expect(choice).toHaveValue(String(agent.id));
    await expect(choice.locator(`option[value="${binding}"]`)).toHaveCount(1);
  };
  await openDiscussion();

  const uninstalled = await call("domain.uninstall", {
    domain_id: domainId,
    epoch,
    digest: active.digest,
  });
  const directory = await call("query.configuration_index", { kind: "agent" });
  expect(directory.records).not.toContainEqual(
    expect.objectContaining({ id: agent.id }),
  );
  const installed = await call("domain.install", {
    archive: kernel
      .packageBytes(await readFile(softwarePackage))
      .toString("base64"),
  });
  await call("domain.activate", {
    epoch: uninstalled.epoch,
    digest: installed.digest,
  });

  await openDiscussion();
});

test("全局讨论使用全局 Agent 定义并保留本页项目选择", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const template = defaults.records.find(
    (row: { id: string }) =>
      row.id ===
      defaults.role_agent_bindings["software-development.role-analyst:2"],
  );
  const source = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "经验来源项目" },
  });
  const agent = await rpc(page, "agent.create", {
    project_id: source.id,
    command_id: crypto.randomUUID(),
    payload: {
      name: "项目私有分析师",
      scope: `project:${source.id}`,
      role_ref: template.role_ref,
      capability_ref: template.capability_ref,
      data: {},
    },
  });
  const current = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "本页选择项目", repository: "fixture/current" },
  });
  await page.goto(
    `/?tab=discussion&project_id=${encodeURIComponent(current.id)}`,
  );
  await expect(sharedEntry(page, "角色讨论")).toHaveAttribute(
    "aria-current",
    "page",
  );
  await openPackageDiscussion(page, "SD · 本页选择项目");
  await expect(page.getByLabel("讨论角色", { exact: true })).toBeEnabled();
  await page.getByLabel("讨论范围", { exact: true }).selectOption("global");
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  const choice = page.getByLabel("Agent", { exact: true });
  await choice.selectOption(template.id);
  await expect(choice.locator(`option[value="${agent.id}"]`)).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "开始 / 续用讨论", exact: true }),
  ).toBeEnabled();
  await expect(page.getByLabel("讨论项目", { exact: true })).toHaveValue(
    current.id,
  );
  // Back on the package, it is still on the project the page had chosen.
  await openLoadedPackages(page);
  await page
    .locator("aside.sidebar")
    .getByRole("button", { name: "software-development", exact: true })
    .click();
  await expect(page.getByLabel("当前项目", { exact: true })).toHaveValue(
    current.id,
  );
  expect(
    (await rpc(page, "query.ui_bootstrap", { project_id: current.id }))
      .active_project.id,
  ).toBe(current.id);
  expect((await rpc(page, "query.ui_bootstrap")).active_project).toBeNull();
  const catalog = await page.request
    .post("/rpc", {
      data: await workbenchCall(page, "query.role_experience", {
        scope: "global",
        role_id: "software-development.role-analyst",
      }),
    })
    .then((r) => r.json());
  expect(catalog.result.total).toBe(0);
});

test("来源不可用时明确显示经验目录为历史摘要", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const agent =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  await page.route("**/rpc", async (route) => {
    const call = operationCall(route.request());
    if (call.method !== "query.role_experience") return route.fallback();
    return route.fulfill({
      json: {
        jsonrpc: "2.0",
        id: call.id,
        result: {
          records: [
            {
              project_id: "unavailable-origin",
              project_name: "历史来源项目",
              feature_name: "历史工作",
              snapshot_id: "cached-snapshot",
              session_id: "cached-session",
              captured_at: 1000,
              kind: "conversation_completed",
              metadata_excerpt: true,
              history_more: true,
              snapshot_count: 46,
              availability: "unavailable",
            },
          ],
          total: 1,
          unavailable: [],
          scope: "global",
        },
      },
    });
  });
  await page.reload();
  await openPackageDiscussion(page, "SD · 不指定项目");
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await page.getByLabel("Agent", { exact: true }).selectOption(agent);
  await page.getByText("角色经验", { exact: true }).click();
  await expect(
    page.getByText("来源暂不可用，当前显示缓存的历史摘要。", { exact: true }),
  ).toBeVisible();
});

test("经验分页、引用、展开、删除及来源会话", async ({ page }, info) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const agent =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  const [instance, source, current] = await Promise.all([
    rpc(page, "agent.instance.create", {
      command_id: crypto.randomUUID(),
      payload: {
        name: "经验回归分析师",
        agent_revision_id: agent,
        scope: "global",
      },
    }),
    ...["history", "current"].map((name) =>
      rpc(page, "project.create", {
        command_id: crypto.randomUUID(),
        payload: { title: name, repository: `fixture/${name}` },
      }),
    ),
  ]);
  const records = Array.from({ length: 11 }, (_, i) => ({
    project_id: source.id,
    agent_instance_id: i === 1 ? "other-agent-instance" : instance.id,
    project_name: "历史项目",
    feature_name: i === 2 ? "" : `工作 ${i + 1}`,
    session_id: `source-session-${i + 1}`,
    turn_id: `source-turn-${i + 1}`,
    snapshot_id: `snapshot-${i + 1}`,
    captured_at: 123 + i,
    kind: "conversation_completed",
    ...(i === 0
      ? {
          step_execution_id: "source-execution-1",
          work_owner: { kind: "entity", id: "feature-material" },
          work_name: "Feature 当前名称",
        }
      : {}),
  }));
  const session = (id: string, owner: string) => ({
    id,
    owner_id: owner,
    agent,
    agent_instance_id: instance.id,
    revision: 3,
    lifecycle: "active",
    runtime_binding: {
      model: "fixture",
      installation: { key: { provider: "codex" } },
      agent_configuration: { agent_instance_id: instance.id },
    },
  });
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  let sent: unknown;
  let anchored: unknown;
  const sender = {
    kind: "agent",
    name: "Team Manager · DSH · GLM 5.3 Flash",
    role_name: "Team Manager",
  };
  const sourceAgent = "Requirements Analyst · DSH · GLM 5.3 Flash";
  const sourceRole = "Requirements Analyst";
  const requestLabel = `${sender.name} → ${sourceAgent}`;
  const replyLabel = `${sourceAgent} → ${sender.name}`;
  await page.route("**/rpc", async (route) => {
    const { method, params, id } = operationCall(route.request());
    let result;
    switch (method) {
      case "query.role_experience": {
        expect(params.role_id).toBe("software-development.role-analyst");
        const entry = records.find(
          (row) => row.snapshot_id === params.snapshot_id,
        );
        result = entry
          ? {
              entry: {
                ...entry,
                agent_name: sourceAgent,
                role_name: sourceRole,
              },
              ...(entry.step_execution_id && { dialogue_sender: sender }),
              snapshot: {
                id: entry.snapshot_id,
                content: entry.step_execution_id
                  ? JSON.stringify({
                      messages: [
                        {
                          id: "user",
                          turn_id: entry.turn_id,
                          kind: "user",
                          time: Date.UTC(2026, 11, 4, 10, 56, 45),
                          content: JSON.stringify({
                            task_instructions: "技术任务封装",
                            user_request: {
                              initial_requirement: "这是用户实际输入",
                            },
                            input_sources: {
                              design: {
                                source_output_id: "input-delivery",
                                binding: { source: { step: "design" } },
                              },
                            },
                            inputs: { design: "隐藏的输入材料正文" },
                          }),
                        },
                        {
                          id: "foreign",
                          turn_id: "other-turn",
                          kind: "user",
                          content: "其他轮次的内容",
                        },
                        {
                          id: "delta",
                          turn_id: entry.turn_id,
                          kind: "assistant",
                          time: Date.UTC(2026, 11, 4, 10, 58, 23),
                          provider_item: "assistant",
                          mode: "delta",
                          content: "重复的流式片段",
                        },
                        {
                          id: "full",
                          turn_id: entry.turn_id,
                          kind: "assistant",
                          provider_item: "assistant",
                          mode: "full",
                          content:
                            JSON.stringify({
                              status: "completed",
                              summary: "这是 Agent 的答复",
                              outputs: { result: "隐藏的输出材料正文" },
                            }) + "}",
                        },
                      ],
                    })
                  : "已核对的快照正文",
              },
              integrity: "verified",
            }
          : {
              records: records.slice(
                params.offset,
                params.offset + params.limit,
              ),
              total: records.length,
              unavailable: [],
            };
        break;
      }
      case "query.execution_task":
        if (params.turn_id !== "source-turn-1") return route.fallback();
        result = { input_material_names: { "input-delivery": "设计材料" } };
        break;
      case "query.workflow_materials":
        if (params.execution_id !== "source-execution-1")
          return route.fallback();
        result = {
          records: [
            {
              id: "output-delivery",
              delivery_name: "评审材料",
              turn_id: "source-turn-1",
              session_id: "source-session-1",
            },
            {
              id: "other-delivery",
              delivery_name: "其他轮次的交付",
              turn_id: "other-turn",
              session_id: "source-session-1",
            },
          ],
        };
        break;
      case "experience.delete": {
        expect(params.target).toBe("snapshot-11");
        expect(params.expected_revision).toBe(0);
        expect(params.payload.agent_instance_id).toBe(instance.id);
        records.pop();
        result = { snapshot_id: params.target };
        break;
      }
      case "query.sessions":
        if (params.project_id === source.id)
          anchored = params.workflow_session_id;
        result = {
          sessions: [
            session("newer-session", params.project_id),
            session(
              params.workflow_session_id || "discussion",
              params.project_id,
            ),
          ],
          total: 2,
        };
        break;
      case "query.session":
        result = {
          session: session(params.id, params.project_id),
          agent_name: sourceAgent,
          events:
            params.id === "source-session-1"
              ? [
                  {
                    id: "source-request",
                    turn_id: "source-turn-1",
                    kind: "user",
                    sequence: 1,
                    time: Date.UTC(2026, 11, 4, 10, 56, 45),
                    dialogue_sender: sender,
                    content: "这是用户实际输入",
                  },
                  {
                    id: "source-reply",
                    turn_id: "source-turn-1",
                    kind: "assistant",
                    sequence: 2,
                    time: Date.UTC(2026, 11, 4, 10, 58, 23),
                    content: "这是 Agent 的答复",
                  },
                ]
              : [],
          next_cursor: 0,
          executions: [],
          interactions: [],
          turns:
            params.id === "source-session-1"
              ? [{ id: "source-turn-1", status: "completed" }]
              : [],
          proposals: [],
          experience_reads:
            sent && params.id === "discussion"
              ? [{ id: "read", status: "succeeded", source: records[0] }]
              : [],
        };
        break;
      case "conversation.send":
        sent = params.payload.experience_refs;
        result = { id: "completed-turn" };
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });
  await page.goto(`/?tab=discussion&project_id=${current.id}`);
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption("software-development.role-analyst");
  await page.getByLabel("Agent", { exact: true }).selectOption(agent);
  await page.getByLabel("讨论会话", { exact: true }).selectOption("discussion");
  await page.getByText("角色经验", { exact: true }).click();
  const entries = page.locator(".experience-entry");
  await expect(entries).toHaveCount(10);
  const first = entries.filter({
    has: page.getByText("历史项目 / Feature 当前名称", { exact: true }),
  });
  await expect(entries.getByText("历史项目", { exact: true })).toHaveCount(1);
  await expect(
    entries.getByText("历史项目 / 讨论", { exact: true }),
  ).toHaveCount(0);
  await first.getByRole("button", { name: "展开摘要与快照" }).click();
  const prompt = first.getByRole("article", {
    name: sender.role_name,
    exact: true,
  });
  const answer = first.getByRole("article", { name: sourceRole, exact: true });
  await expect(prompt).toContainText("这是用户实际输入");
  await expect(answer.locator(".markdown-preview")).toHaveText(
    "这是 Agent 的答复",
  );
  for (const [bubble, role, timestamp] of [
    [prompt, sender.role_name, "2026-12-04T10:56:45.000Z"],
    [answer, sourceRole, "2026-12-04T10:58:23.000Z"],
  ] as const) {
    const heading = bubble.locator(".conversation-message-heading");
    const label = heading.getByText(role, { exact: true });
    const time = heading.locator("time");
    await expect(time).toHaveAttribute("datetime", timestamp);
    const [row, name, stamp] = await Promise.all([
      heading.boundingBox(),
      label.boundingBox(),
      time.boundingBox(),
    ]);
    expect(row!.height).toBeLessThan(26);
    expect(stamp!.x).toBeGreaterThan(name!.x + name!.width);
    expect(stamp!.y + stamp!.height).toBeLessThanOrEqual(
      row!.y + row!.height + 1,
    );
  }
  await expect(prompt.getByRole("link", { name: "设计材料" })).toHaveAttribute(
    "href",
    /output_id=input-delivery/,
  );
  await expect(answer.getByRole("link", { name: "评审材料" })).toHaveAttribute(
    "href",
    /output_id=output-delivery/,
  );
  const [left, right] = await Promise.all([
    prompt.boundingBox(),
    answer.boundingBox(),
  ]);
  expect(left!.x).toBeLessThan(right!.x);
  await expect(
    first.getByText(
      /技术任务封装|隐藏的输入材料正文|隐藏的输出材料正文|其他轮次|重复的流式片段|完整快照与证据引用|基于此快照开启新讨论/,
    ),
  ).toHaveCount(0);
  await first.getByRole("button", { name: "引用到当前讨论" }).click();
  await expect(first.getByRole("button", { name: "已引用" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.getByRole("button", { name: "下一页" }).click();
  await expect(entries).toHaveCount(1);
  await entries.getByRole("button", { name: "引用到当前讨论" }).click();
  const references = page.getByRole("region", { name: "当前讨论引用的经验" });
  await expect(references.getByRole("listitem")).toHaveCount(2);
  await references
    .getByRole("button", { name: "清除引用 历史项目 / 工作 11" })
    .click();
  await expect(references.getByRole("listitem")).toHaveCount(1);
  const pins = await references.boundingBox();
  const log = await page.getByRole("log", { name: "讨论记录" }).boundingBox();
  expect(pins!.y + pins!.height).toBeLessThanOrEqual(log!.y);
  await entries.getByRole("button", { name: "引用到当前讨论" }).click();
  await expect(references.getByRole("listitem")).toHaveCount(2);
  page.once("dialog", (dialog) => dialog.accept());
  await entries.getByRole("button", { name: "删除经验" }).click();
  await expect(entries).toHaveCount(10);
  await expect(first).toHaveClass(/referenced/);
  const otherAgent = entries.filter({
    has: page.getByText("历史项目 / 工作 2", { exact: true }),
  });
  await otherAgent.getByRole("button", { name: "引用到当前讨论" }).click();
  await expect(
    otherAgent.getByRole("button", { name: "已引用" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "讨论输入", exact: true }).click();
  await page.getByRole("textbox", { name: "讨论输入" }).fill("读取引用的经验");
  await page.getByRole("button", { name: "发送", exact: true }).click();
  await expect
    .poll(() => sent)
    .toEqual([
      { source_project_id: source.id, snapshot_id: "snapshot-1" },
      {
        source_project_id: source.id,
        snapshot_id: "snapshot-2",
        excerpt: "已核对的快照正文",
      },
    ]);
  await expect(references.getByRole("listitem")).toHaveCount(2);
  await page.getByText("Agent 在本次讨论中读取的经验").click();
  await expect(
    page.getByText("历史项目 / Feature 当前名称 · 已读取", { exact: true }),
  ).toBeVisible();
  await page.screenshot({
    path: info.outputPath("discussion-experience.png"),
    fullPage: true,
  });
  await first.getByRole("button", { name: "定位来源工作" }).click();
  await expect(page.getByLabel("讨论项目", { exact: true })).toHaveValue(
    source.id,
  );
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "source-session-1",
  );
  await expect(page.getByLabel("讨论轮次", { exact: true })).toHaveValue(
    "source-turn-1",
  );
  await expect(page).toHaveURL(/session_id=source-session-1/);
  await expect.poll(() => anchored).toBe("source-session-1");
  const sourceLog = page.getByRole("log", { name: "讨论记录" });
  await expect(
    sourceLog.getByRole("article", { name: requestLabel, exact: true }),
  ).toBeVisible();
  await expect(
    sourceLog.getByRole("article", { name: replyLabel, exact: true }),
  ).toBeVisible();
  await page.reload();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "source-session-1",
  );
  expect(errors).toEqual([]);
});

test("从历史会话切换角色后归档 Agent 退出候选列表", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const current =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  const template = defaults.records.find(
    (row: { id: string }) => row.id === current,
  );
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "归档 Agent 历史讨论", repository: "fixture/history" },
  });
  const historical = {
    ...template,
    id: "historical-reviewer:8",
    definition_id: "historical-reviewer",
    name: "历史评审 Agent",
    version: 8,
    archived: true,
  };
  const session = {
    id: "historical-session",
    owner_id: project.id,
    agent: historical.id,
    revision: 1,
    lifecycle: "closed",
    runtime_binding: {
      model: "fixture",
      installation: { key: { provider: "codex" } },
    },
  };
  await page.route("**/rpc", async (route) => {
    const { id, method, params } = operationCall(route.request());
    let result;
    if (method === "query.agent_revision" && params.id === historical.id) {
      result = historical;
    } else if (method === "query.session" && params.id === session.id) {
      result = {
        session,
        turns: [],
        events: [],
        next_cursor: 0,
        executions: [],
        interactions: [],
        proposals: [],
      };
    } else if (method === "query.sessions") {
      result = { sessions: [session], total: 1 };
    } else {
      return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });
  await page.goto(
    `/?tab=discussion&project_id=${project.id}&session_id=${session.id}`,
  );
  const agents = page.getByLabel("Agent", { exact: true });
  const historicalOption = agents.locator(`option[value="${historical.id}"]`);
  await expect(agents).toHaveValue(historical.id);
  await expect(historicalOption).toHaveCount(1);
  await agents.selectOption(current);
  await expect(agents).toHaveValue(current);
  await expect(historicalOption).toHaveCount(0);
});

test("已结束的会话可继承续聊并可删除历史轮次或会话", async ({ page }, info) => {
  await page.goto("/?domain=software-development");
  const defaults = await domainDefaults(page);
  const agent =
    defaults.role_agent_bindings["software-development.role-analyst:2"];
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "讨论续聊", repository: "fixture/discussion" },
  });
  const instance = await rpc(page, "agent.instance.create", {
    command_id: crypto.randomUUID(),
    payload: { name: "续聊分析师", agent_revision_id: agent, scope: "global" },
  });
  const original = {
    id: "original-session",
    owner_id: project.id,
    agent,
    agent_instance_id: instance.id,
    revision: 7,
    lifecycle: "requires_successor",
    runtime_binding: {
      model: "fixture",
      installation: { key: { provider: "codex" } },
      agent_configuration: { agent_instance_id: instance.id },
    },
  };
  const sessions = [{ ...original }];
  let turns = [
    { id: "earlier-turn", status: "completed", revision: 3 },
    { id: "cancelled-turn", status: "cancelled", revision: 5 },
  ];
  const messages = turns.map((turn, index) => ({
    id: turn.id,
    turn_id: turn.id,
    sequence: index + 1,
    kind: "assistant",
    type: "assistant",
    mode: "full",
    content: index === 0 ? "保留上一轮讨论" : "待删除的轮次正文",
  }));
  const continued: object[] = [];
  const writes: object[] = [];
  let sent: object | undefined;
  await page.route("**/rpc", async (route) => {
    const { method, params, id } = operationCall(route.request());
    let result;
    switch (method) {
      case "query.sessions":
        result = { sessions, total: sessions.length };
        break;
      case "query.session": {
        const session = sessions.find((row) => row.id === params.id);
        result = {
          session,
          turns: params.id === original.id ? turns : [],
          events:
            params.id === original.id
              ? messages.filter(
                  (event) =>
                    turns.some((turn) => turn.id === event.turn_id) &&
                    event.sequence > params.cursor,
                )
              : [],
          next_cursor: params.id === original.id ? 2 : 0,
          executions: [],
          interactions: [],
          proposals: [],
        };
        break;
      }
      case "session.open": {
        continued.push(params);
        const next = {
          ...original,
          id: `continued-session-${continued.length}`,
          predecessor: original.id,
          lifecycle: "prepared",
          revision: 1,
        };
        sessions.unshift(next);
        result = { id: next.id, revision: 1 };
        break;
      }
      case "conversation.send":
        sent = params;
        result = { id: "new-turn" };
        break;
      case "conversation.delete_turn": {
        writes.push(params);
        turns = turns.filter((turn) => turn.id !== params.payload.turn_id);
        const session = sessions.find((row) => row.id === params.target)!;
        session.revision += 1;
        result = { id: session.id, revision: session.revision };
        break;
      }
      case "session.delete": {
        writes.push(params);
        const index = sessions.findIndex((row) => row.id === params.target);
        sessions.splice(index, 1);
        result = { id: params.target };
        break;
      }
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });

  await page.goto(
    `/?tab=discussion&project_id=${project.id}&session_id=${original.id}&turn_id=cancelled-turn`,
  );
  const log = page.getByRole("log", { name: "讨论记录" });
  await expect(log).toContainText("待删除的轮次正文");
  await expect(
    page.getByRole("button", { name: "发送", exact: true }),
  ).toBeDisabled();
  await page.getByRole("button", { name: "讨论输入", exact: true }).click();
  await page
    .getByRole("textbox", { name: "讨论输入", exact: true })
    .fill("续聊草稿");
  await page.getByRole("button", { name: "从此轮次继续" }).click();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "continued-session-1",
  );
  expect(continued[0]).toMatchObject({
    target: project.id,
    expected_revision: 7,
    payload: {
      agent_instance_id: instance.id,
      continue_from: {
        session_id: original.id,
        turn_id: "cancelled-turn",
        turn_revision: 5,
      },
    },
  });
  await expect(
    page.getByRole("button", { name: "讨论输入", exact: true }),
  ).toContainText("续聊草稿");
  await page.getByRole("button", { name: "发送", exact: true }).click();
  await expect
    .poll(() => sent)
    .toMatchObject({
      target: "continued-session-1",
      expected_revision: 1,
      payload: { input: "续聊草稿" },
    });

  await page.getByLabel("讨论会话", { exact: true }).selectOption(original.id);
  await expect(log).toContainText("待删除的轮次正文");
  await page
    .getByLabel("讨论轮次", { exact: true })
    .selectOption("cancelled-turn");
  await page.screenshot({
    path: info.outputPath("discussion-history-actions.png"),
    fullPage: true,
  });
  page.once("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "删除此轮次" }).click();
  await expect(
    page
      .getByLabel("讨论轮次", { exact: true })
      .locator('option[value="cancelled-turn"]'),
  ).toHaveCount(0);
  await expect(log).not.toContainText("待删除的轮次正文");
  expect(writes[0]).toMatchObject({
    target: original.id,
    expected_revision: 7,
    payload: { turn_id: "cancelled-turn", turn_revision: 5 },
  });
  await page.getByRole("button", { name: "继续此会话" }).click();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "continued-session-2",
  );
  expect(continued[1]).toMatchObject({
    target: project.id,
    expected_revision: 8,
    payload: { continue_from: { session_id: original.id } },
  });
  await page.getByLabel("讨论会话", { exact: true }).selectOption(original.id);
  await expect(log).toContainText("保留上一轮讨论");
  page.once("dialog", (dialog) => dialog.accept());
  await page.getByRole("button", { name: "删除会话", exact: true }).click();
  await expect(
    page
      .getByLabel("讨论会话", { exact: true })
      .locator(`option[value="${original.id}"]`),
  ).toHaveCount(0);
  expect(writes[1]).toMatchObject({
    target: original.id,
    expected_revision: 8,
  });
});

test("固定合约下从当前项目经验提交改进反馈，重试复用请求，来源删除后仍可追溯", async ({
  page,
}) => {
  await page.goto("/?domain=software-development");
  const agent = (await domainDefaults(page)).role_agent_bindings[
    "software-development.role-analyst:2"
  ];
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "反馈项目", repository: "fixture/feedback" },
  });
  const instance = await rpc(page, "agent.instance.create", {
    command_id: crypto.randomUUID(),
    payload: { name: "反馈角色", agent_revision_id: agent, scope: "global" },
  });
  const frozen = {
    project_id: project.id,
    project_name: "反馈项目",
    work_name: "本地工作",
    agent_instance_id: instance.id,
    agent_revision_id: agent,
    agent_name: "分析师甲",
    session_id: "history",
    turn_id: "past",
    snapshot_id: "local",
    kind: "conversation_completed",
    captured_at: 123,
  };
  const records = [
    frozen,
    {
      ...frozen,
      project_id: "elsewhere",
      project_name: "其他项目",
      snapshot_id: "foreign",
    },
  ];
  const reference = { source_project_id: project.id, snapshot_id: "local" };
  const proposal = "请统一入口的验收规则";
  const requestId = "frozen-request";
  const session = (id: string) => ({
    id,
    owner_id: project.id,
    agent,
    agent_instance_id: instance.id,
    revision: 3,
    lifecycle: "active",
    runtime_binding: {
      model: "fixture",
      installation: { key: { provider: "codex" } },
      agent_configuration: { agent_instance_id: instance.id },
    },
  });
  const sends: unknown[] = [];
  await page.route("**/rpc", async (route) => {
    const { method, params, id } = operationCall(route.request());
    let result;
    switch (method) {
      case "query.workflow_improvement":
        expect(params.project_id).toBe(project.id);
        if (params.view === "policies") {
          result = {
            items: [
              {
                policy_id: "example",
                enabled: true,
                proposer_ref: agent,
                asset_key: "workflow:sample",
              },
            ],
          };
          break;
        }
        if (params.id) expect(params.id).toBe(requestId);
        result = params.id
          ? {
              id: requestId,
              revision: 2,
              data: {
                status: "finished",
                attempt: 1,
                policy: { proposer_ref: agent },
                origin: {
                  kind: "discussion",
                  input: proposal,
                  experience: [
                    { entry: frozen, reference, digest: "original-digest" },
                  ],
                },
                feedback_output: { summary: "已列入回归" },
              },
            }
          : {
              id: "policy",
              revision: 1,
              data: { enabled: true, proposer_ref: agent },
            };
        break;
      case "query.sessions":
        result = {
          sessions: [session("discussion"), session("history")],
          total: 2,
        };
        break;
      case "query.session":
        result = {
          session: session(params.id),
          agent_name: frozen.agent_name,
          events: [],
          next_cursor: 0,
          executions: [],
          interactions: [],
          turns:
            params.id === "history"
              ? [{ id: "past", status: "completed" }]
              : [],
          proposals: [],
          experience_reads: [],
        };
        break;
      case "query.role_experience":
        result = { records, total: records.length, unavailable: [] };
        break;
      case "conversation.send":
        sends.push(params);
        if (sends.length === 1) return route.abort("failed");
        result = { id: "turn", workflow_improvement_id: requestId };
        break;
      case "experience.delete":
        expect(params.target).toBe("local");
        records.shift();
        result = { snapshot_id: params.target };
        break;
      default:
        return route.fallback();
    }
    await route.fulfill({ json: { jsonrpc: "2.0", id, result } });
  });
  const open = async () => {
    await page.goto("/?tab=discussion&project_id=" + project.id);
    await page
      .getByLabel("讨论角色", { exact: true })
      .selectOption("software-development.role-analyst");
    await page.getByLabel("Agent", { exact: true }).selectOption(agent);
    await page
      .getByLabel("讨论会话", { exact: true })
      .selectOption("discussion");
  };
  await open();
  await page.getByText("角色经验", { exact: true }).click();
  const entries = page.locator(".experience-entry");
  const local = entries.filter({ hasText: "反馈项目" });
  await entries
    .filter({ hasText: "其他项目" })
    .getByRole("button", { name: "引用到当前讨论" })
    .click();
  const send = page.getByRole("button", { name: "发送为流程改进反馈" });
  await expect(page.getByText(/改进反馈只接受当前项目/)).toBeVisible();
  await expect(send).toBeDisabled();
  await page.getByRole("button", { name: /清除引用 其他项目/ }).click();
  await local.getByRole("button", { name: "引用到当前讨论" }).click();
  await page.getByRole("button", { name: "讨论输入", exact: true }).click();
  await page.getByRole("textbox", { name: "讨论输入" }).fill(proposal);
  await send.click();
  await expect.poll(() => sends.length).toBe(1);
  await send.click();
  const detail = page.getByText("已登记改进反馈 · 查看请求详情");
  await expect(detail).toBeVisible();
  expect(sends).toHaveLength(2);
  expect(sends[1]).toEqual(sends[0]);
  expect(sends[0]).toMatchObject({
    command_id: expect.any(String),
    project_id: project.id,
    target: "discussion",
    payload: {
      input: proposal,
      workflow_improvement: true,
      client_message_id: expect.any(String),
      experience_refs: [reference],
    },
  });
  page.once("dialog", (dialog) => dialog.accept());
  await local.getByRole("button", { name: "删除经验" }).click();
  await expect(local).toHaveCount(0);
  await open();
  await detail.click();
  const receipt = page.getByRole("region", { name: "改进请求详情" });
  for (const text of [
    requestId,
    proposal,
    frozen.agent_name,
    agent,
    reference.snapshot_id,
    "original-digest",
  ])
    await expect(receipt).toContainText(text);
  await receipt.getByRole("button", { name: "打开经验来源" }).click();
  await expect(page.getByLabel("讨论会话", { exact: true })).toHaveValue(
    "history",
  );
});

test("未连接仓库的项目打开角色讨论时仍按该项目读取", async ({ page }) => {
  await page.goto("/?domain=software-development");
  const project = await rpc(page, "project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "未连接仓库的项目" },
  });
  const feature = await rpc(page, "domain.entity.put", {
    project_id: project.id,
    epoch: await domainEpoch(page),
    entity_id: crypto.randomUUID(),
    expected_revision: 0,
    type_ref: "software-development.feature:1",
    data: { title: "无仓库需求", initial_requirement: "讨论范围回归" },
    command_id: crypto.randomUUID(),
  });
  // The kernel accepts only a real project id; "global" is a scope, not a project.
  const scopes: unknown[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith("/rpc"))
      scopes.push(request.postDataJSON()?.params?.project_id);
  });
  await page.goto(
    `/?tab=discussion&project_id=${project.id}&feature_id=${feature.id}`,
  );
  await expect(page.getByLabel("讨论角色", { exact: true })).toBeEnabled();
  await expect(page.getByLabel("讨论范围", { exact: true })).toHaveValue(
    feature.id,
  );
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(scopes).toContain(project.id);
  expect(scopes).not.toContain("global");
});
