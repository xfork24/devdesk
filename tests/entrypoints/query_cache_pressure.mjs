// Synthetic foreground burst, followed by one oversized response. First round warms up V8.
import { QueryCache } from "../../web/src/sdk/query-cache.ts";
for (let round = 0; round < 6; round++) {
  const cache = new QueryCache(64);
  const pending = [];
  let loads = 0, peak = 0, completed = 0;
  const batch = Array.from({length: 256}, (_, index) =>
    cache.read(String(index % 96), () => new Promise((resolve) => {
      loads++;
      pending.push(() => resolve(index % 96));
      peak = Math.max(peak, pending.length);
    })).then((value) => {
      if (value !== index % 96) throw new Error("wrong cache key");
      completed++;
    }));
  while (completed < batch.length) {
    await new Promise((resolve) => setImmediate(resolve));
    if (!pending.length && completed < batch.length) throw new Error("queue stalled");
    for (const finish of pending.splice(0)) finish();
  }
  await Promise.all(batch);
  const body = "A".repeat(6 * 1024 * 1024);
  const start = performance.now();
  await cache.read("large", async () => body);
  console.log(JSON.stringify({round, loads, peak, large_ms: performance.now() - start}));
}
