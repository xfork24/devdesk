import assert from "node:assert/strict";
import test from "node:test";
import { runMaterialBatch } from "../../web/src/kit/material-batch.ts";

test("批次有界执行，保留原序和失败位置", async () => {
  const items = Array.from({ length: 200 }, (_, i) => i);
  let live = 0,
    peak = 0;
  const progress = [];
  const results = await runMaterialBatch({
    items,
    concurrency: 4,
    processItem: async (index) => {
      live++;
      peak = Math.max(peak, live);
      await new Promise((resolve) => setTimeout(resolve, index % 3));
      live--;
      if (index === 64) throw new Error("unreadable");
      return index;
    },
    onProgress: (p) => progress.push(p),
  });
  assert.equal(peak, 4);
  assert.equal(results[64].status, "rejected");
  assert.deepEqual(results[199], { status: "fulfilled", value: 199 });
  assert.deepEqual(progress.at(-1), { completed: 200, total: 200, failed: 1 });
  await assert.rejects(
    runMaterialBatch({ items, concurrency: 0, processItem: async () => 1 }),
    RangeError,
  );
});

test("取消后等待已派发项的回执，未派发项可以恢复", async () => {
  const controller = new AbortController();
  const result = await runMaterialBatch({
    items: [1, 2, 3],
    signal: controller.signal,
    concurrency: 1,
    processItem: async (value) => {
      controller.abort();
      return value;
    },
  });
  assert.deepEqual(result, [
    { status: "fulfilled", value: 1 },
    { status: "cancelled" },
    { status: "cancelled" },
  ]);
});
