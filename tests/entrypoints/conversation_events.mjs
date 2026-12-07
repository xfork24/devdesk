import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith(".") && !/\.[a-z]+$/i.test(specifier)) {
      const candidate = new URL(`${specifier}.ts`, context.parentURL);
      if (existsSync(fileURLToPath(candidate))) {
        return nextResolve(candidate.href, context);
      }
    }
    return nextResolve(specifier, context);
  },
});

const { conversationTimeline } = await import(
  "../../web/src/kit/conversation-events.ts"
);

test("ACP tool_call requests inherit deliverable names from matching tool_call_update frames", () => {
  const turn = "turn-1";
  const execution = "exec-1";
  const events = [
    {
      id: "user-1",
      turn_id: turn,
      kind: "user",
      sequence: 1,
      time: 1000,
      content: JSON.stringify({
        inputs: {
          requirements: { file: "requirements.md", name: "PRD" },
          workspace: { file: "workspace.json", name: "Workspace Snapshot" },
          plan: { file: "plan.json", name: "Task Plan" },
        },
        input_sources: {
          requirements: {
            source_output_id: "out-prd",
            evidence_source_ref: `execution-input:${execution}:requirements`,
          },
          workspace: {
            source_output_id: "out-ws",
            evidence_source_ref: `execution-input:${execution}:workspace`,
          },
          plan: {
            source_output_id: "out-plan",
            evidence_source_ref: `execution-input:${execution}:plan`,
          },
        },
      }),
    },
    {
      id: "req-1",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-prd",
      sequence: 2,
      time: 2000,
      content: JSON.stringify({
        sessionUpdate: "tool_call",
        toolCallId: "call-prd",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "pending",
        rawInput: {},
      }),
    },
    {
      id: "req-2",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-ws",
      sequence: 3,
      time: 2001,
      content: JSON.stringify({
        sessionUpdate: "tool_call",
        toolCallId: "call-ws",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "pending",
        rawInput: {},
      }),
    },
    {
      id: "req-3",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-plan",
      sequence: 4,
      time: 2002,
      content: JSON.stringify({
        sessionUpdate: "tool_call",
        toolCallId: "call-plan",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "pending",
        rawInput: {},
      }),
    },
    {
      id: "res-1",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-prd",
      sequence: 5,
      time: 3000,
      content: JSON.stringify({
        sessionUpdate: "tool_call_update",
        toolCallId: "call-prd",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "completed",
        rawInput: { ids: [`execution-input:${execution}:requirements`] },
      }),
    },
    {
      id: "res-2",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-ws",
      sequence: 6,
      time: 3001,
      content: JSON.stringify({
        sessionUpdate: "tool_call_update",
        toolCallId: "call-ws",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "completed",
        rawInput: { ids: [`execution-input:${execution}:workspace`] },
      }),
    },
    {
      id: "res-3",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-plan",
      sequence: 7,
      time: 3002,
      content: JSON.stringify({
        sessionUpdate: "tool_call_update",
        toolCallId: "call-plan",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "completed",
        rawInput: { ids: [`execution-input:${execution}:plan`] },
      }),
    },
  ];

  const items = conversationTimeline(events).filter(
    (item) => item.kind === "message" && item.event.controller_message?.action === "tool",
  );
  assert.deepEqual(
    items.map((item) => item.event.content),
    [
      "请求查看「PRD」。",
      "请求查看「Workspace Snapshot」。",
      "请求查看「Task Plan」。",
      "已返回「PRD」。",
      "已返回「Workspace Snapshot」。",
      "已返回「Task Plan」。",
    ],
  );
  assert.deepEqual(
    items.slice(0, 3).map((item) => item.event.controller_message.requested_files.map((f) => f.name)),
    [["PRD"], ["Workspace Snapshot"], ["Task Plan"]],
  );
});

test("request bubble resolves frozen input names from rawOutput and tool/call+tool/result pairs", () => {
  const turn = "turn-2";
  const events = [
    {
      id: "acp-req",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-output-only",
      sequence: 1,
      time: 1000,
      content: JSON.stringify({
        sessionUpdate: "tool_call",
        toolCallId: "call-output-only",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "pending",
      }),
    },
    {
      id: "acp-res",
      turn_id: turn,
      kind: "tool",
      provider_item: "call-output-only",
      sequence: 2,
      time: 2000,
      content: JSON.stringify({
        sessionUpdate: "tool_call_update",
        toolCallId: "call-output-only",
        title: "mcp__devdesk__devdesk_workflow_outputs_read",
        status: "completed",
        rawOutput: JSON.stringify({
          outputs: [{ id: "execution-input:exec-2:plan", content: "{}" }],
        }),
      }),
    },
    {
      id: "pair-req",
      turn_id: turn,
      kind: "tool",
      provider_item: "tool/call:pair-1",
      sequence: 3,
      time: 3000,
      content: JSON.stringify({
        name: "devdesk_workflow_outputs_read",
      }),
    },
    {
      id: "pair-res",
      turn_id: turn,
      kind: "tool",
      provider_item: "tool/result:pair-1",
      delivery_read_ids: ["execution-input:exec-2:design"],
      sequence: 4,
      time: 4000,
      content: JSON.stringify({
        name: "devdesk_workflow_outputs_read",
        status: "completed",
      }),
    },
  ];

  const items = conversationTimeline(events).filter(
    (item) => item.kind === "message" && item.event.controller_message?.action === "tool",
  );
  assert.deepEqual(
    items.map((item) => item.event.content),
    [
      "请求查看「Task Plan」。",
      "已返回「Task Plan」。",
      "请求查看「Design Document」。",
      "已返回「Design Document」。",
    ],
  );
});
