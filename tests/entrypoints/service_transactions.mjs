import assert from "node:assert/strict";
import test from "node:test";
import { createTransactionClient } from "../../sdk/service-client/transactions.mjs";
import { ServiceError } from "../../sdk/service-client/index.mjs";

const dispatch = {
  command_id: "test",
  command: { kind: "dispatch", key: "logical", attempt: 1 },
};

function client(fetch) {
  return createTransactionClient({
    baseUrl: "http://127.0.0.1:4321",
    token: "test-only",
    fetch,
  });
}

test("lease supplied only on the caller's command and no redirect", async () => {
  const seen = [];
  const tx = client(async (url, options) => {
    seen.push({ url, ...options });
    return Response.json({ attempt: 1, replay: true });
  });
  const out = await tx.execute("test-123", dispatch, { lease: "current" });
  assert.deepEqual(out, { attempt: 1, replay: true });
  await tx.openapi();
  assert.equal(seen.length, 2);
  assert.equal(seen[0].url, "http://127.0.0.1:4321/transactions/test-123");
  assert.equal(seen[0].headers.authorization, "Bearer test-only");
  assert.equal(seen[0].headers["x-lease"], "current");
  assert.equal(seen[0].redirect, "error");
  assert.deepEqual(JSON.parse(seen[0].body), dispatch);
  assert.equal(seen[1].method, "GET");
  assert.equal(seen[1].url, "http://127.0.0.1:4321/transactions/openapi.json");
  assert.equal(seen[1].headers["x-lease"], undefined);
});

test("no retry on connection loss, throttling or ambiguous server failure", async () => {
  for (const status of [0, 429, 503]) {
    let attempts = 0;
    const tx = client(async () => {
      attempts++;
      if (!status) throw new Error("lost");
      return Response.json(
        { error: { data: { code: "runtime_storage" } } },
        { status },
      );
    });
    await assert.rejects(tx.execute("id", dispatch), (error) =>
      status
        ? error instanceof ServiceError &&
          error.code === "runtime_storage" &&
          error.status === status
        : error.message === "lost",
    );
    assert.equal(attempts, 1);
  }
});

test("rejects mismatched or replayed dispatch and unsafe integer units", async () => {
  for (const reply of [
    { replay: true, attempt: 1, dispatch: { key: "logical" } },
    { attempt: 2, dispatch: { key: "logical" } },
    { attempt: 1, dispatch: { key: "other" } },
  ]) {
    const tx = client(async () => Response.json(reply));
    await assert.rejects(tx.execute("id", dispatch), {
      code: "invalid_dispatch",
    });
  }
  const tx = client(async () =>
    assert.fail("invalid command reached transport"),
  );
  await assert.rejects(tx.execute("..", dispatch), TypeError);
  await assert.rejects(tx.execute("id", { units: 2 ** 53 }), RangeError);
});

import { transaction } from "../../sdk/domain/lib/transaction.mjs";

test("signed L2 declarations separate target-owned atomic batches from independent keys", () => {
  const first = {
    key: "sale.001",
    units: 2,
    payload: { rows: [1, 2] },
    expires_at: 100000,
  };
  const second = { ...first, key: "sale.002" };
  assert.deepEqual(transaction("settle", first), {
    kind: "transaction",
    operation: "settle",
    ...first,
  });
  assert.deepEqual(transaction("settle", [first, second]).items, [
    first,
    second,
  ]);
  for (const invalid of [
    { ...first, target: "somewhere" },
    { ...first, units: 1.2 },
    [first, first],
    [],
  ])
    assert.throws(() => transaction("settle", invalid));
});
test("transaction RPC binds the same command and lease to the request", async () => {
  const tx = client(async (url, options) => {
    assert.equal(new URL(url).pathname, "/rpc");
    assert.equal(options.headers["x-lease"], "current");
    const envelope = JSON.parse(options.body);
    assert.equal(envelope.method, "service.transaction");
    assert.deepEqual(envelope.params, { request_id: "r", action: dispatch });
    return Response.json({
      jsonrpc: "2.0",
      id: envelope.id,
      result: { attempt: 1, replay: true },
    });
  });
  assert.deepEqual(
    await tx.execute("r", dispatch, { rpc: true, lease: "current" }),
    { attempt: 1, replay: true },
  );
});
