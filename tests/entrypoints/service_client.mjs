// @devdesk/service-client against a fake Host: retry, resumable upload, SSE resume, feed.
import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import http from "node:http";
import test from "node:test";
import { execFileSync } from "node:child_process";
import {
  ServiceError,
  createServiceClient,
  parseSse,
  verifyWebhook,
} from "../../sdk/service-client/index.mjs";

const scope = { project_id: "p", service: "svc", version: 1 };
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");

async function host(handler) {
  const seen = [];
  const failures = [];
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const body = Buffer.concat(chunks);
    const url = new URL(req.url, "http://x");
    seen.push({
      method: req.method,
      path: url.pathname,
      query: url.searchParams,
      headers: req.headers,
      body,
    });
    try {
      await handler(req, res, { url, body, seen });
    } catch (error) {
      failures.push(error);
      res.writeHead(500).end();
    }
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  const client = (extra = {}) =>
    createServiceClient({
      baseUrl: `http://127.0.0.1:${server.address().port}`,
      token: "ds_test",
      scope,
      sleep: async () => {},
      ...extra,
    });
  return {
    client,
    seen,
    close: () => {
      server.closeAllConnections();
      server.close();
      assert.deepEqual(
        failures,
        [],
        "the fake Host saw something it did not expect",
      );
    },
  };
}
const json = (res, status, body, headers = {}) => {
  res.writeHead(status, { "content-type": "application/json", ...headers });
  res.end(JSON.stringify(body));
};

test("rpc sends the scope, the bearer token and the v2 error header", async () => {
  const h = await host((req, res, { body }) => {
    const rpc = JSON.parse(body);
    json(res, 200, {
      jsonrpc: "2.0",
      id: rpc.id,
      result: { echoed: rpc.params },
    });
  });
  const out = await h.client().call("get", { request_id: "r1" });
  assert.deepEqual(out.echoed, { request_id: "r1", ...scope });
  const [seen] = h.seen;
  assert.equal(seen.headers.authorization, "Bearer ds_test");
  assert.equal(seen.headers["x-devdesk-error-version"], "2");
  assert.equal(JSON.parse(seen.body).method, "service.get");
  h.close();
});

test("a 503 and a 429 are retried with the server's wait, a 403 is not", async () => {
  let n = 0;
  const waits = [];
  const h = await host((req, res, { body }) => {
    const id = JSON.parse(body).id;
    n++;
    if (n === 1)
      return json(
        res,
        503,
        { code: -32000, message: "busy", data: { code: "storage_busy" } },
        { "retry-after": "1" },
      );
    if (n === 2)
      return json(
        res,
        429,
        { code: -32000, message: "slow", data: { code: "rate_limited" } },
        { "retry-after": "60" },
      );
    if (n === 3)
      return json(res, 200, { jsonrpc: "2.0", id, result: { ok: true } });
    json(res, 403, {
      code: -32000,
      message: "no",
      data: { code: "permission_denied" },
    });
  });
  const client = h.client({
    sleep: async (ms) => waits.push(ms),
    retry: { baseDelayMs: 1 },
  });
  assert.deepEqual(await client.call("get", {}), { ok: true });
  assert.deepEqual(
    waits,
    [1000, 60000],
    "waits at least what Retry-After says",
  );
  const denied = await client.call("get", {}).catch((e) => e);
  assert.ok(denied instanceof ServiceError);
  assert.equal(denied.code, "permission_denied");
  assert.equal(denied.status, 403);
  assert.equal(n, 4, "a 403 was sent once");
  h.close();
});

test("retries stop at the configured attempts", async () => {
  let n = 0;
  const h = await host((req, res) => {
    n++;
    json(res, 503, { message: "busy", data: { code: "storage_busy" } });
  });
  const error = await h
    .client({ retry: { attempts: 3 } })
    .call("get", {})
    .catch((e) => e);
  assert.equal(error.code, "storage_busy");
  assert.equal(n, 3);
  h.close();
});

test("an upload resumes from the offset the Host holds after a dropped chunk", async () => {
  const content = Buffer.from("0123456789abcdef"); // 16 bytes, chunks of 6
  let stored = Buffer.alloc(0);
  let dropped = false;
  const h = await host((req, res, { url, body }) => {
    if (url.pathname === "/service/chunk") {
      const offset = Number(url.searchParams.get("offset"));
      assert.equal(url.searchParams.get("sha256"), sha(body), "chunk digest");
      if (offset < stored.length) {
        // A replay of bytes the Host already holds must match them, like the real Host.
        assert.equal(
          stored.subarray(offset, offset + body.length).toString(),
          body.toString(),
        );
        return json(res, 200, { offset: stored.length });
      }
      assert.equal(offset, stored.length, "no gap");
      stored = Buffer.concat([stored, body]);
      if (offset === 6 && !dropped) {
        dropped = true; // the Host kept the chunk but the answer was lost
        return req.socket.destroy();
      }
      return json(res, 200, { offset: stored.length });
    }
    const rpc = JSON.parse(body);
    if (rpc.method === "service.upload.begin") {
      assert.equal(rpc.params.sha256, sha(content));
      return json(res, 200, {
        jsonrpc: "2.0",
        id: rpc.id,
        result: { upload_id: "u1", offset: stored.length, chunk_size: 6 },
      });
    }
    assert.equal(rpc.method, "service.upload.commit");
    assert.equal(
      stored.toString(),
      content.toString(),
      "everything arrived before commit",
    );
    json(res, 200, { jsonrpc: "2.0", id: rpc.id, result: { file_id: "f1" } });
  });
  const id = await h
    .client({ retry: { attempts: 3 } })
    .upload({ name: "a.bin", bytes: new Uint8Array(content), commandId: "c1" });
  assert.equal(id, "f1");
  assert.equal(stored.toString(), content.toString());
  h.close();
});

test("a download is rejected when it does not match the registered digest", async () => {
  const h = await host((req, res) => res.end("tampered"));
  const file = { file_id: "f", revision: 1, sha256: sha("original") };
  const error = await h
    .client()
    .download("r1", file)
    .catch((e) => e);
  assert.equal(error.code, "digest_mismatch");
  const ok = await createServiceClient({
    baseUrl: "http://x",
    token: "t",
    scope,
    fetch: async () => new Response("original"),
  }).download("r1", file);
  assert.equal(Buffer.from(ok).toString(), "original");
  h.close();
});

const event = (seq, type) =>
  `id: ${seq}\nevent: ${type}\ndata: ${JSON.stringify({ request_id: "r1", seq, type })}\n\n`;

test("events resume after a dropped stream without repeats and end at the terminal event", async () => {
  const lastIds = [];
  const h = await host((req, res) => {
    lastIds.push(req.headers["last-event-id"]);
    res.writeHead(200, { "content-type": "text/event-stream" });
    if (lastIds.length === 1) {
      res.write(event(1, "request.started") + event(2, "progress"));
      return res.end(); // drop without a terminal event
    }
    res.write(event(2, "progress")); // a replay the client must not repeat
    res.end(event(3, "request.completed"));
  });
  const seen = [];
  for await (const e of h.client().events("r1")) seen.push(e.seq);
  assert.deepEqual(seen, [1, 2, 3]);
  assert.deepEqual(lastIds, ["0", "2"]);
  h.close();
});

test("the SSE parser handles split chunks, comments and multi-line data", async () => {
  async function* chunks() {
    yield ": keep-alive\n\nid: 7\nev";
    yield "ent: x\ndata: a\ndata: b\n";
    yield "\n";
  }
  const out = [];
  for await (const e of parseSse(chunks())) out.push(e);
  assert.deepEqual(out, [{ id: "7", event: "x", data: "a\nb" }]);
});

test("the feed pages by the global cursor and sends wait", async () => {
  const cursors = [];
  const h = await host((req, res, { url }) => {
    cursors.push([
      url.searchParams.get("cursor"),
      url.searchParams.get("wait"),
    ]);
    const next =
      cursors.length === 1
        ? { items: [{ seq: 1 }, { seq: 2 }], next_cursor: 9 }
        : { items: [{ seq: 3 }], next_cursor: 12 };
    json(res, 200, next);
  });
  const controller = new AbortController();
  const got = [];
  for await (const { event, cursor } of h
    .client()
    .feed({ cursor: 4, waitSeconds: 15, signal: controller.signal })) {
    got.push([event.seq, cursor]);
    if (got.length === 3) controller.abort();
  }
  assert.deepEqual(got, [
    [1, 4],
    [2, 9],
    [3, 12],
  ]);
  assert.deepEqual(cursors, [
    ["4", "15"],
    ["9", "15"],
  ]);
  h.close();
});

test("types.d.ts is generated from the published schema", () => {
  execFileSync("node", ["sdk/service-client/generate-types.mjs", "--check"], {
    stdio: "pipe",
  });
});

test("a webhook verifies with the Host's signature and fails on a tampered body, a wrong secret or a stale timestamp", async () => {
  const secret = "whsec_test";
  const body = JSON.stringify({ id: "wh:1", type: "request.completed" });
  const stamp = 1_800_000_000;
  // The Host signs HMAC-SHA256(secret, "<timestamp>.<body>").
  const { createHmac } = await import("node:crypto");
  const sign = (s, b = body) =>
    `v1=${createHmac("sha256", s).update(`${stamp}.${b}`).digest("hex")}`;
  const headers = {
    "x-devdesk-timestamp": String(stamp),
    "x-devdesk-signature": sign(secret),
  };
  const now = () => stamp * 1000 + 60_000;
  assert.equal(
    (await verifyWebhook({ secret, headers, body, now })).id,
    "wh:1",
  );
  for (const bad of [
    { secret: "whsec_other" },
    { body: body.replace("completed", "failed") },
    { now: () => stamp * 1000 + 3_600_000 },
    { headers: { ...headers, "x-devdesk-signature": "v1=00" } },
    { headers: {} },
  ]) {
    await assert.rejects(
      verifyWebhook({ secret, headers, body, now, ...bad }),
      ServiceError,
    );
  }
});

function fake(fetch, extra = {}) {
  return createServiceClient({
    baseUrl: "http://test",
    token: "ds_test",
    scope,
    fetch,
    retry: { attempts: 2, baseDelayMs: 0 },
    ...extra,
  });
}

test("resume after each visible feed event, including equal seq and hidden rows", async () => {
  const rows = [
    [5, "a"],
    [8, "b"],
    [12, "c"],
  ];
  const client = fake(async (url) => {
    const from = Number(new URL(url).searchParams.get("cursor"));
    const visible = rows.filter(([pos]) => pos > from).slice(0, 2);
    return Response.json({
      items: visible.map(([, request_id]) => ({ request_id, seq: 1 })),
      item_cursors: visible.map(([pos]) => pos),
      next_cursor: visible.at(-1)[0],
    });
  });
  let cursor = 4;
  for (const [position, id] of rows) {
    const it = client.feed({ cursor });
    const { value } = await it.next();
    await it.return();
    assert.equal(value.event.request_id, id);
    cursor = value.cursor;
    assert.equal(cursor, position);
  }
});

test("an empty compacted page still reports the gap before polling again", async () => {
  const client = fake(async () =>
    Response.json({ items: [], next_cursor: 9, compacted_through: 9 }),
  );
  await assert.rejects(
    client.feed().next(),
    (e) => e.code === "resync_required" && e.data.compacted_through === 9,
  );
});

test("bad frames resume from the last parsed id and no-progress EOF is bounded", async () => {
  const from = [];
  const client = fake(async (_, init) => {
    from.push(init.headers["last-event-id"]);
    return new Response(
      from.length === 1
        ? event(1, "progress") + "id: 2\ndata: {\n\n"
        : event(2, "request.completed"),
    );
  });
  assert.deepEqual(
    (await Array.fromAsync(client.events("r1"))).map((e) => e.seq),
    [1, 2],
  );
  assert.deepEqual(from, ["0", "1"]);
  let calls = 0;
  const empty = fake(async () => {
    if (++calls > 3) throw new Error("too many");
    return new Response("");
  });
  await assert.rejects(empty.events("r1").next(), {
    code: "stream_interrupted",
  });
  assert.equal(calls, 2);
  const ended = fake(async () => new Response(null, { status: 204 }));
  assert.deepEqual(await Array.fromAsync(ended.events("r1")), []);
});

test("chunks share one retry budget and permanent errors are final", async () => {
  for (const status of [400, 503]) {
    let calls = 0;
    const client = fake(async (url, init) => {
      if (url.endsWith("/rpc"))
        return Response.json({
          jsonrpc: "2.0",
          id: JSON.parse(init.body).id,
          result: { offset: 0, chunk_size: 2, upload_id: "u" },
        });
      calls++;
      return new Response(null, { status });
    });
    await assert.rejects(
      client.upload({ name: "a", bytes: new Uint8Array([1]) }),
      { status },
    );
    assert.equal(calls, status === 400 ? 1 : 2);
  }
});

test("unknown RPC is sent once, invalid replies cannot confirm a write", async () => {
  let calls = 0;
  const client = fake(async () => {
    calls++;
    throw new Error("disconnected");
  });
  await assert.rejects(client.call("custom.write"), { code: "result_unknown" });
  assert.equal(calls, 1);
  await assert.rejects(client.call("custom.write", { input: 1n }), {
    code: "invalid_params",
  });
  assert.equal(calls, 1);
  for (const invalid of [
    { id: "wrong", result: {} },
    { jsonrpc: "1.0", result: {} },
    {},
    { result: null },
    { result: {}, error: {} },
  ]) {
    const malformed = fake(async (_, init) =>
      Response.json({
        jsonrpc: "2.0",
        id: JSON.parse(init.body).id,
        ...invalid,
      }),
    );
    await assert.rejects(malformed.call("get"), { code: "invalid_response" });
  }
});

test("backoff removes listeners and cancellation prevents subsequent attempts", async () => {
  const { getEventListeners } = await import("node:events");
  const stop = new AbortController();
  const signal = stop.signal;
  let calls = 0;
  const client = fake(async () => {
    calls++;
    return new Response(null, { status: 503 });
  });
  await assert.rejects(client.call("get", {}, { signal }));
  assert.equal(getEventListeners(signal, "abort").length, 0);
  stop.abort();
  await assert.rejects(client.call("get", {}, { signal }), {
    name: "AbortError",
  });
  assert.equal(calls, 2);
});
