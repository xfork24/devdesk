// Isolated Web Core + Host. Idle polling is measured on real pages; for the burst,
// only the fixture query transport is replaced. This is not a page latency SLO.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";
import { createRequire } from "node:module";
const { chromium } = createRequire(
  new URL("../../web/package.json", import.meta.url),
)("playwright");

const directory = mkdtempSync(resolve(tmpdir(), "devdesk-cache-"));
const token = randomUUID() + randomUUID();
const host = spawn(
  resolve(process.argv[2] || "target/debug/devdesk-host"),
  [
    "--data",
    directory,
    "--host",
    "127.0.0.1",
    "--port",
    "0",
    "--web-dir",
    resolve(process.argv[3] || "web/dist/core"),
  ],
  {
    cwd: directory,
    env: {
      PATH: process.env.PATH,
      HOME: directory,
      DEVDESK_ACCESS_TOKEN: token,
      DEVDESK_PERF_LOG: "1",
    },
  },
);
let origin,
  scans = 0,
  failures = 0;
const trace = (data) => {
  const line = String(data);
  origin ??= line.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
  for (const row of line.split("\n")) {
    if (!row.includes('"events_configuration_clock"')) continue;
    scans++;
    if (row.includes('"success":false')) failures++;
  }
};
for (const input of [host.stdout, host.stderr])
  createInterface({ input }).on("line", trace);
let browser;
try {
  for (let n = 0; !origin && n < 200 && host.exitCode === null; n++)
    await delay(100);
  assert.ok(origin, "Host did not start");
  browser = await chromium.launch();
  const context = await browser.newContext();
  const auth = await context.request.post(origin + "/session", {
    data: { access_token: token },
  });
  assert.equal(auth.status(), 200);
  let reads = 0;
  context.on("request", (req) => {
    if (req.url().endsWith("/rpc")) reads++;
  });
  const pages = [];
  const data = [];
  for (const count of [1, 3]) {
    while (pages.length < count) {
      const page = await context.newPage();
      await page.goto(origin);
      await page
        .getByRole("button", { name: "基础组件" })
        .first()
        .waitFor({ timeout: 15000 });
      pages.push(page);
    }
    // Separate navigation/bootstrap traffic from the idle window. Bound the wait to
    // avoid silently sampling only quiet pages when a new poller never stops.
    const warm = { reads, time: Date.now() };
    let lastRead = reads;
    for (let n = 0; n < 4; n++) {
      await delay(3000);
      if (lastRead === reads) break;
      lastRead = reads;
    }
    const before = { scans, reads, time: Date.now() };
    await delay(4000);
    data.push({
      pages: count,
      warm_ms: before.time - warm.time,
      warm_rpcs: before.reads - warm.reads,
      idle_ms: Date.now() - before.time,
      version_scans: scans - before.scans,
      rpcs: reads - before.reads,
    });
  }
  assert.ok(data.every((sample) => sample.version_scans > 0));
  assert.equal(failures, 0);
  const bursts = await Promise.all(
    pages.map((page) =>
      page.evaluate(async () => {
        const { standaloneRequest: request } =
          await import("/assets/devdesk-ui.mjs");
        const long = [];
        const observer = new PerformanceObserver((list) =>
          long.push(...list.getEntries().map((entry) => entry.duration)),
        );
        observer.observe({ type: "longtask" });
        const original = window.fetch;
        const serialize = JSON.stringify;
        const encoding = [];
        JSON.stringify = function (value, ...rest) {
          if (value?.key !== "large") return serialize(value, ...rest);
          const start = performance.now();
          const text = serialize(value, ...rest);
          encoding.push(performance.now() - start);
          return text;
        };
        let peak = 0,
          started = 0,
          loads = 0;
        window.fetch = async (input, init) => {
          if (
            typeof init?.body !== "string" ||
            !init.body.includes("cache_sample")
          )
            return original(input, init);
          const { params } = JSON.parse(init.body);
          loads++;
          peak = Math.max(peak, ++started);
          await new Promise((resolve) => setTimeout(resolve, 10));
          started--;
          return {
            ok: true,
            json: async () => ({
              result: {
                key: params.cache_sample,
                body: "x".repeat(params.size || 0),
              },
            }),
          };
        };
        try {
          const read = (cache_sample, size = 0) =>
            request("query.configuration_index", { cache_sample, size });
          const results = await Promise.all(
            Array.from({ length: 256 }, (_, i) => read(i % 96)),
          );
          if (results.some((r, i) => r.key !== i % 96))
            throw Error("stale key");
          const burst = { peak, loads };
          const start = performance.now();
          const value = await read("large", 2 * 1024 * 1024);
          const fill = performance.now();
          const hit = await read("large", 2 * 1024 * 1024);
          const end = performance.now();
          await new Promise((resolve) => setTimeout(resolve, 100));
          return {
            ...burst,
            serialization_ms: encoding,
            first_ms: fill - start,
            hit_ms: end - fill,
            same: value === hit,
            large_loads: loads - burst.loads,
            long_ms: long,
          };
        } finally {
          JSON.stringify = serialize;
          window.fetch = original;
          observer.disconnect();
        }
      }),
    ),
  );
  console.log(JSON.stringify({ data, bursts }, null, 2));
  for (const burst of bursts) {
    assert.equal(burst.loads, 96);
    assert.equal(burst.peak, 64);
    assert.equal(burst.large_loads, 1);
    assert.equal(burst.serialization_ms.length, 1);
    assert.ok(burst.same);
  }
} finally {
  await browser?.close();
  if (host.exitCode === null && !host.signalCode) {
    const closed = once(host, "exit");
    host.kill("SIGTERM");
    await closed;
  }
  rmSync(directory, { recursive: true, force: true });
}
