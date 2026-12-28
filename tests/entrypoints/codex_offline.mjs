// Run on stdin in the managed Codex image with --network none. All model
// traffic is served on the container loopback. No native commands, no OAuth.
// The temporary home is unique even if the image sets a default CODEX_HOME.
import assert from "node:assert/strict";
import * as fs from "node:fs";
import http from "node:http";
import { once } from "node:events";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { setTimeout as wait } from "node:timers/promises";
setTimeout(() => process.exit(2), 120000).unref();
let count = 0,
  interrupt = false,
  receivedTool = false;
const result = "本地验收回执" + "测试段🚚".repeat(1510);
const server = http.createServer(async (req, res) => {
  let text = "";
  for await (const buf of req) text += buf;
  if (!req.url.includes("responses")) {
    res.writeHead(404);
    res.end();
    return;
  }
  const body = JSON.parse(text);
  const n = ++count;
  const id = "resp_" + n;
  console.log(req.method, req.url, n, body.model);
  res.writeHead(200, {
    "Content-Type": "text/event-stream",
    "Cache-Control": "no-cache",
  });
  const send = (type, value) =>
    res.write(
      "event: " +
        type +
        "\ndata: " +
        JSON.stringify({ type, ...value }) +
        "\n\n",
    );
  send("response.created", {
    response: { id, status: "in_progress", output: [] },
  });
  if (interrupt) return;
  const tool = n === 1;
  if (tool) assert(body.tools.some((t) => t.name === "check_delivery"));
  if (n === 2) {
    assert(text.includes("TEST_TOOL_RECEIPT"));
    receivedTool = true;
  }
  if (n === 3) assert(text.includes("本地验收回执"));
  const msg = n === 2 ? result : "RESUMED";
  const item = tool
    ? {
        id: "fc_1",
        type: "function_call",
        call_id: "call_1",
        name: "check_delivery",
        arguments: "{}",
        status: "completed",
      }
    : {
        id: "msg_" + n,
        type: "message",
        role: "assistant",
        status: "completed",
        content: [{ type: "output_text", text: msg, annotations: [] }],
      };
  send("response.output_item.added", {
    output_index: 0,
    item: tool ? { ...item, arguments: "" } : { ...item, content: [] },
  });
  if (!tool)
    send("response.output_text.delta", {
      item_id: item.id,
      output_index: 0,
      content_index: 0,
      delta: msg,
    });
  send("response.output_item.done", { output_index: 0, item });
  send("response.completed", {
    response: {
      id,
      model: body.model,
      status: "completed",
      output: [item],
      usage: { input_tokens: 20, output_tokens: 9, total_tokens: 29 },
    },
  });
  res.end();
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const home = fs.mkdtempSync("/tmp/devdesk-codex-check-");
process.env.CODEX_HOME = home;
assert(
  fs.existsSync("/.dockerenv") && process.cwd() === "/work",
  "Use the isolated container command from tests/README.md",
);
fs.writeFileSync(
  process.env.CODEX_HOME + "/config.toml",
  `model_provider = "fixture"
model = "fixture"
[model_providers.fixture]
name = "Local fixture"
base_url = "http://127.0.0.1:${server.address().port}/v1"
wire_api = "responses"
requires_openai_auth = false
`,
);
let tid;
for (let run = 0; run < 2; run++) {
  const p = spawn("codex", ["app-server"], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  let next = 0,
    events = [],
    byId = new Map();
  const send = (v) => p.stdin.write(JSON.stringify(v) + "\n");
  const rpc = (method, params) =>
    new Promise((resolve, reject) => {
      byId.set(++next, { resolve, reject });
      send({ id: next, method, params });
    });
  createInterface({ input: p.stdout }).on("line", (s) => {
    const f = JSON.parse(s);
    if (!f.method) {
      const r = byId.get(f.id);
      if (f.error) r.reject(f.error);
      else r.resolve(f.result);
      return;
    }
    if (f.method === "item/tool/call") {
      assert.equal(f.params.tool, "check_delivery");
      send({
        id: f.id,
        result: {
          success: true,
          contentItems: [{ type: "inputText", text: "TEST_TOOL_RECEIPT" }],
        },
      });
    } else if (f.id != null) throw new Error(f.method);
    events.push(f);
    if (f.method === "error") console.log(JSON.stringify(f).slice(0, 260));
  });
  await rpc("initialize", {
    clientInfo: { name: "devdesk", version: "0.6.0" },
    capabilities: { experimentalApi: true },
  });
  send({ method: "initialized", params: {} });
  const settings = {
    cwd: "/work",
    model: "fixture",
    modelProvider: "fixture",
    approvalPolicy: "never",
    sandbox: "read-only",
  };
  const t = run
    ? await rpc("thread/resume", {
        ...settings,
        threadId: tid,
        excludeTurns: true,
      })
    : await rpc("thread/start", {
        ...settings,
        dynamicTools: [
          {
            name: "check_delivery",
            description: "Local test receipt",
            inputSchema: {
              type: "object",
              properties: {},
              additionalProperties: false,
            },
          },
        ],
      });
  if (run) assert.equal(t.thread.id, tid);
  tid = t.thread.id;
  async function turn(s, stop = false) {
    events = [];
    interrupt = stop;
    const { turn } = await rpc("turn/start", {
      threadId: tid,
      input: [{ type: "text", text: s }],
    });
    if (stop) {
      while (count < 4) await wait(25);
      await rpc("turn/interrupt", { threadId: tid, turnId: turn.id });
    }
    while (
      !events.some(
        (e) => e.method === "turn/completed" && e.params.turn.id === turn.id,
      )
    )
      await wait(25);
    const completed = events.find(
      (e) => e.method === "turn/completed" && e.params.turn.id === turn.id,
    );
    assert.equal(
      completed.params.turn.status,
      stop ? "interrupted" : "completed",
    );
    if (stop) return;
    const texts = events
      .filter(
        (e) =>
          e.method === "item/completed" &&
          e.params.item.type === "agentMessage",
      )
      .map((e) => e.params.item.text);
    assert.equal(texts.length, 1);
    assert(texts[0] === (run ? "RESUMED" : result));
    assert(receivedTool);
  }
  await turn(run ? "Resume" : "Run the test");
  console.log(
    run
      ? "PASS resume"
      : "PASS dynamic tool and long reply " + Buffer.byteLength(result),
  );
  if (run) {
    await turn("Cancel", true);
    console.log("PASS interrupt");
  }
  const exited = once(p, "exit");
  p.stdin.end();
  await exited;
}
server.close();
fs.rmSync(home, { recursive: true, force: true });
