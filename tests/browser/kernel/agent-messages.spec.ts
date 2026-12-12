import { test, expect } from "../support/kernel";

test("V20/V21 · 项目讨论授权、信件来源和撤权", async ({ page, kernel }) => {
  const { result, error } = await kernel.rpc("project.create", {
    command_id: crypto.randomUUID(),
    payload: { title: "双向通信演示" },
  });
  expect(error).toBeUndefined();
  const project = result!.id as string;
  // The formal Host rejects invented users and a raw call outside a live lease.
  const empty = await kernel.rpc("query.agent_messages", {
    project_id: project,
    session_id: "a",
  });
  expect(empty.result?.revision).toBe(0);
  expect(
    (
      await kernel.rpc("agent.message", {
        project_id: project,
        command_id: crypto.randomUUID(),
        payload: {},
      })
    ).error,
  ).toBeDefined();
  const payload = {
    peer_session_id: "b",
    expires_at: Date.now() + 3600000,
    budget: {
      max_messages: 16,
      max_turns: 8,
      max_bytes: 16384,
      allow_delegation: true,
    },
  };
  expect(
    (
      await kernel.rpc("agent.channel.configure", {
        project_id: project,
        command_id: crypto.randomUUID(),
        target: "a",
        expected_revision: 0,
        payload,
      })
    ).error,
  ).toBeDefined();

  // Replay the same response shapes as the native two-worker test. These
  // display fixtures provide no runtime, credentials or execution authority.
  const peers = ["Analyst", "Architect"].map((agent, i) => ({
    session_id: i ? "b" : "a",
    agent_revision_id: agent,
    agent_instance_id: agent.toLowerCase(),
    project_id: project,
    host: "local",
  }));
  const sessions = peers.map((p) => ({
    id: p.session_id,
    project_id: project,
    owner_id: project,
    revision: 1,
    agent: p.agent_revision_id,
    lifecycle: "prepared",
    scope: "project",
    runtime_binding: {
      installation: { key: { provider: "codex" } },
      agent_configuration: {
        ...p,
        tool_revisions: ["builtin-tool-agent-message:1"],
      },
    },
  }));
  const sent_at = Date.now();
  const material = {
    project_id: project,
    session_id: "b",
    turn_id: "original",
    input_digest: "0".repeat(64),
  };
  const receipts = [
    {
      id: "r01",
      sender: "a",
      recipient: "b",
      turn_id: "first",
      sent_at,
      admitted_turn: "read",
      admitted_at: sent_at,
      message: {
        kind: "delegate",
        message_id: "q",
        text: "请检查约束",
        materials: [],
      },
    },
    {
      id: "r02",
      sender: "b",
      recipient: "a",
      turn_id: "read",
      sent_at,
      message: {
        kind: "reject",
        message_id: "no",
        text: "缺少可验证的材料",
        reply_to: "r01",
        materials: [material],
      },
    },
  ];
  let issued = false;
  let revoked = false;
  await page.route("**/rpc", async (route) => {
    const c = route.request().postDataJSON();
    const reply = (result: unknown) =>
      route.fulfill({ json: { jsonrpc: "2.0", id: c.id, result } });
    if (c.params?.project_id !== project) return route.fallback();
    switch (c.method) {
      case "query.sessions":
        return reply({ sessions, total: 2 });
      case "query.session":
        return reply({
          session: sessions.find((s) => s.id === c.params.id),
          turns: [],
          executions: [],
          interactions: [],
          proposals: [],
          events:
            issued && c.params.id === "b"
              ? [
                  {
                    kind: "user",
                    id: "incoming",
                    turn_id: "original",
                    deduplication_key: "input:agent-mail:r01",
                    mode: "full",
                    time: sent_at,
                    content: JSON.stringify({
                      source: "agent",
                      sender_agent: "Analyst",
                      message: receipts[0].message,
                    }),
                  },
                ]
              : [],
          next_cursor: 0,
        });
      case "query.agent_messages":
        return reply(
          !issued
            ? { revision: 0 }
            : {
                revision: revoked ? 3 : 2,
                data: {
                  channel: {
                    ...payload,
                    peers,
                    messages: receipts,
                    revoked_at: revoked ? Date.now() : null,
                  },
                },
              },
        );
      case "agent.channel.configure": {
        if (issued) {
          expect(c.params.expected_revision).toBe(2);
          expect(c.params.payload).toEqual({ revoke: true });
          revoked = true;
        } else {
          expect(c.params.target).toBe("a");
          expect(c.params.payload.budget).toEqual(payload.budget);
          expect(c.params.payload.peer_session_id).toBe("b");
          issued = true;
        }
        return reply({ revision: revoked ? 3 : 1 });
      }
      default:
        return route.fallback();
    }
  });
  await page.goto(
    "/?view=core&tab=discussion&discussion_project=" +
      project +
      "&session_id=a",
  );
  await expect(page.getByLabel("讨论范围")).toHaveValue(project);
  await page.getByText("Agent 双向通信", { exact: true }).click();
  await page.getByLabel("对端会话").selectOption("b");
  await page.getByLabel("允许双方委托只读任务").check();
  await page.getByRole("button", { name: "授权双向通信" }).click();
  const list = page.getByRole("list", { name: "双方通信记录" });
  await expect(list).toContainText("Architect → Analyst · 拒绝");
  await expect(list).toContainText("缺少可验证的材料");
  await page.getByRole("button", { name: "撤销通信授权" }).click();
  await expect(page.getByText(/已撤销/)).toBeVisible();
  await list.getByRole("button", { name: /引用材料/ }).click();
  await expect(page).toHaveURL(/session_id=b.*turn_id=original/);
  await expect(page.getByLabel("讨论轮次", { exact: true })).toHaveValue(
    "original",
  );
  const dialogue = page.getByRole("log", { name: "讨论记录" });
  await expect(dialogue).toContainText("Analyst →");
  await expect(dialogue).toContainText("请检查约束");
  await expect(dialogue).not.toContainText("用户 →");
});
