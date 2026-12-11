// Local transport diagnostic using the same two packages and actions on each build.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import http2 from "node:http2";
import net from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { chromium } from "../../web/node_modules/@playwright/test/index.mjs";

const [binary, web, output, protocol, variant] = process.argv.slice(2);
assert(
  binary &&
    web &&
    output &&
    ["direct", "h1", "h2"].includes(protocol) &&
    ["baseline", "candidate", "fallback"].includes(variant),
  "Usage: browser-event-capacity.mjs HOST WEB NEW_OUTPUT direct|h1|h2 baseline|candidate|fallback",
);
const direct = protocol === "direct";
const report = resolve(output);
mkdirSync(report);
const fixture = mkdtempSync(join(tmpdir(), "devdesk-event-browser-"));
const commands = join(fixture, "commands");
mkdirSync(commands);
writeFileSync(join(commands, "gh"), "#!/bin/sh\nexit 1\n", { mode: 0o700 });
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([key]) => !/^(DEVDESK_|GH_|GITHUB_)|(_TOKEN|_API_KEY)$/.test(key),
  ),
);
env.PATH = commands + ":" + env.PATH;
env.DEVDESK_PERF_LOG = "1";
const accessToken = randomUUID();
const bootstrapFile = join(fixture, "auth", "operator.token");
const needsLocalKey = direct && variant !== "baseline";
let operatorKey = accessToken;
const tabsWithOperatorKey = new Set();
if (!direct) env.DEVDESK_ACCESS_TOKEN = accessToken;
const history = [];
const requests = [];
const browserErrors = [];
let workerScriptRequests = 0;
const actions = [];
const orders = ["CAPACITY-001", "CAPACITY-002", "CAPACITY-003"].map(
  (action) => ({ action, status: "not_started" }),
);
const active = new Set();
const proxySockets = new Set();
const blocked = new Set();
let peak = 0;
let origin;
let host;
let browser;
let proxy;
const started = performance.now();

const listener = net.createServer().listen(0, "127.0.0.1");
await once(listener, "listening");
const hostPort = listener.address().port;
await new Promise((done) => listener.close(done));

function forward(req, res) {
  const received = performance.now() - started;
  const url = new URL(req.url, origin);
  if (url.pathname.startsWith("/assets/event-worker-")) workerScriptRequests++;
  const stream =
    req.method === "GET" &&
    ["/events", "/domain-events"].includes(url.pathname);
  const project = url.searchParams.get("project_id") || "global";
  const headers = Object.fromEntries(
    Object.entries(req.headers).filter(([name]) => !name.startsWith(":")),
  );
  headers.host = new URL(origin).host;
  delete headers.connection;
  const sample = stream
    ? {
        route: url.pathname,
        project,
        protocol: req.httpVersion,
        bridged: url.searchParams.has("domain_bridge"),
        hint: url.searchParams.has("browser_pool"),
        resume: req.headers["last-event-id"] ?? url.searchParams.get("cursor"),
        opened_ms: performance.now() - started,
        frames: [],
      }
    : undefined;
  if (sample) history.push(sample);
  if (stream && blocked.has(project)) {
    res.writeHead(503);
    res.end();
    return;
  }
  const upstream = http.request(
    {
      host: "127.0.0.1",
      port: hostPort,
      path: req.url,
      method: req.method,
      headers,
    },
    (reply) => {
      if (sample) sample.status = reply.statusCode;
      const requestId = reply.headers["x-devdesk-request-id"];
      if (requestId && url.pathname === "/rpc")
        requests.push({
          request_id: Number(requestId),
          received_ms: received,
          headers_ms: performance.now() - started,
          status: reply.statusCode,
        });
      const responseHeaders = { ...reply.headers };
      delete responseHeaders["transfer-encoding"];
      delete responseHeaders.connection;
      delete responseHeaders["keep-alive"];
      res.writeHead(reply.statusCode, responseHeaders);
      if (
        sample &&
        reply.headers["content-type"]?.startsWith("text/event-stream")
      ) {
        const item = { upstream, res, sample };
        active.add(item);
        peak = Math.max(peak, active.size);
        let pending = "";
        reply.setEncoding("utf8");
        reply.on("data", (data) => {
          pending += data;
          let end;
          while ((end = pending.indexOf("\n\n")) >= 0) {
            const frame = pending.slice(0, end);
            pending = pending.slice(end + 2);
            const kind = frame.match(/^event: (.+)$/m)?.[1];
            const id = frame.match(/^id: (.+)$/m)?.[1];
            if (kind || id)
              sample.frames.push({
                kind,
                id,
                received_ms: performance.now() - started,
              });
          }
        });
        res.once("close", () => {
          active.delete(item);
          sample.closed_ms = performance.now() - started;
        });
      }
      reply.pipe(res);
    },
  );
  upstream.on("error", () => {
    if (!res.headersSent) res.writeHead(502);
    res.end();
  });
  res.on("close", () => upstream.destroy());
  req.pipe(upstream);
}

async function startHost() {
  host = spawn(
    resolve(binary),
    [
      "--data",
      join(fixture, "dataset"),
      "--host",
      "127.0.0.1",
      "--port",
      String(hostPort),
      ...(direct ? [] : ["--public-url", origin]),
      ...(needsLocalKey ? ["--bootstrap-file", bootstrapFile] : []),
      "--web-dir",
      resolve(web),
    ],
    { cwd: fixture, env, stdio: ["ignore", "ignore", "pipe"] },
  );
  host.stderr.on("data", (data) =>
    writeFileSync(join(report, "host.log"), data, { flag: "a" }),
  );
  for (let attempt = 0; attempt < 300; attempt++) {
    const response = await fetch(origin + "/connection").catch(() => undefined);
    if (response?.ok) {
      if (needsLocalKey)
        operatorKey = readFileSync(bootstrapFile, "utf8").trim();
      return;
    }
    assert.equal(host.exitCode, null, "isolated Host exited");
    await delay(75);
  }
  throw new Error("isolated Host did not start");
}

async function stopHost() {
  if (!host || host.exitCode !== null) return;
  const done = once(host, "exit");
  const kill = setTimeout(() => host.kill("SIGKILL"), 8000);
  host.kill("SIGINT");
  try {
    await done;
  } finally {
    clearTimeout(kill);
  }
}

async function rpcClient() {
  const session = await fetch(origin + "/session", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ access_token: operatorKey }),
  });
  assert.equal(session.status, 200);
  const cookie = session.headers.get("set-cookie").split(";", 1)[0];
  return async (method, params = {}) => {
    const reply = await fetch(origin + "/rpc", {
      method: "POST",
      headers: { "content-type": "application/json", cookie },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: randomUUID(),
        method,
        params,
      }),
    });
    const result = await reply.json();
    assert(!result.error, JSON.stringify({ method, error: result.error }));
    return result.result;
  };
}

async function login(page) {
  await page.getByLabel("连接密钥", { exact: true }).fill(operatorKey);
  await page.getByRole("button", { name: "验证并连接", exact: true }).click();
  tabsWithOperatorKey.add(page);
}

async function ready(page, path, heading, needsLogin = false) {
  const start = performance.now();
  await page.goto(origin + path, { waitUntil: "domcontentloaded" });
  if (needsLogin) await login(page);
  const frame = page.frameLocator("iframe.domain-sandbox-frame");
  await frame.getByRole("heading", { name: heading, exact: true }).waitFor();
  actions.push({ action: "navigate", elapsed_ms: performance.now() - start });
  return frame;
}

function capture() {
  return [...active]
    .filter(
      ({ sample }) =>
        !sample.frames.some(({ kind }) => kind === "stream-deferred"),
    )
    .map(({ sample }) => ({
      project: sample.project,
      route: sample.route,
      protocol: sample.protocol,
      bridged: sample.bridged,
    }));
}

if (protocol === "h2") {
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-keyout",
      join(fixture, "key"),
      "-out",
      join(fixture, "cert"),
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=IP:127.0.0.1",
      "-days",
      "1",
    ],
    { stdio: "ignore" },
  );
  // Trust only this fixture certificate for the Node setup client.
  const { setDefaultCACertificates } = await import("node:tls");
  setDefaultCACertificates([readFileSync(join(fixture, "cert"), "utf8")]);
}
let held;
let failure;
try {
  if (protocol === "h2") {
    proxy = http2.createSecureServer(
      {
        allowHTTP1: true,
        key: readFileSync(join(fixture, "key")),
        cert: readFileSync(join(fixture, "cert")),
      },
      forward,
    );
  } else if (!direct) proxy = http.createServer(forward);
  if (proxy) {
    proxy.on("connection", (socket) => {
      proxySockets.add(socket);
      socket.once("close", () => proxySockets.delete(socket));
    });
    proxy.listen(0, "127.0.0.1");
    await once(proxy, "listening");
  }
  origin = `${protocol === "h2" ? "https" : "http"}://127.0.0.1:${proxy?.address().port ?? hostPort}`;
  await startHost();
  const rpc = await rpcClient();
  for (const name of ["ecommerce-outbound", "software-development"]) {
    const active = await rpc("query.domain.active");
    const archive = readFileSync(resolve(`target/web/${name}.zip`)).toString(
      "base64",
    );
    const installed = await rpc("domain.install", { archive });
    await rpc("domain.activate", {
      digest: installed.digest,
      epoch: active.epoch,
    });
  }
  async function project(domain_id, title) {
    const { epoch } = await rpc("query.domain.active", { domain_id });
    const row = await rpc("domain.project.create", {
      domain_id,
      epoch,
      command_id: randomUUID(),
      title,
    });
    const { id } = row;
    assert(id);
    return { id, path: `/?domain=${domain_id}&project_id=${id}` };
  }
  const a = await project("ecommerce-outbound", "Capacity A");
  const b = await project("ecommerce-outbound", "Capacity B");
  const software = await project("software-development", "Capacity Software");
  browser = await chromium.launch({ channel: "chromium" });
  const first = await browser.newContext({ ignoreHTTPSErrors: true });
  const second = await browser.newContext({ ignoreHTTPSErrors: true });
  if (!needsLocalKey) {
    for (const context of [first, second]) {
      const session = await context.request.post(origin + "/session", {
        data: { access_token: operatorKey },
      });
      assert(session.ok());
    }
  }
  if (variant === "fallback") {
    for (const context of [first, second])
      await context.addInitScript(() =>
        Object.defineProperty(window, "SharedWorker", { value: undefined }),
      );
  }
  const pages = await Promise.all([
    first.newPage(),
    first.newPage(),
    first.newPage(),
    first.newPage(),
    second.newPage(),
  ]);
  for (const page of pages) {
    page.on("pageerror", (error) => browserErrors.push(error.message));
    page.on("console", (message) => {
      if (
        message.type() === "error" &&
        /worker|content security policy/i.test(message.text())
      ) {
        browserErrors.push(
          message.text().replaceAll(operatorKey, "[redacted]"),
        );
      }
    });
  }
  const writer = await ready(pages[0], a.path, "订单列表", needsLocalKey);
  const observer = await ready(pages[1], a.path, "订单列表");
  const unrelated = await ready(pages[2], b.path, "订单列表");
  await ready(pages[3], software.path, "工作总览");
  const independent = await ready(pages[4], a.path, "订单列表", needsLocalKey);
  for (let i = 0; i < 50 && variant === "candidate" && !direct; i++) {
    if (capture().filter(({ project }) => project === a.id).length === 2) break;
    await delay(200);
  }
  held = capture();
  if (variant === "candidate" && !direct) {
    assert(
      held.every((connection) => !connection.bridged),
      JSON.stringify(held),
    );
    assert.equal(
      held.filter(({ project }) => project === a.id).length,
      2,
      JSON.stringify(held),
    );
    assert(
      held.filter(({ project }) => project === "global").length <= 2,
      JSON.stringify(held),
    );
  }

  async function order(name, interrupted = false) {
    const heading = writer.getByRole("heading", {
      name: "新建订单",
      exact: true,
    });
    const input = writer.getByLabel("订单号", { exact: true });
    if (!(await input.isVisible())) await heading.click();
    await input.fill(name);
    const button = writer.getByRole("button", {
      name: "录入订单",
      exact: true,
    });
    await button.evaluate((element) => {
      element.addEventListener(
        "click",
        () => performance.mark("capacity-order-click"),
        { once: true },
      );
    });
    const before = performance.now();
    const planned = Date.now();
    const sample = orders.find(({ action }) => action === name);
    sample.started_ms = before - started;
    sample.status = "timeout";
    await button.click();
    sample.driver_to_click_ms = await writer
      .locator("body")
      .evaluate((_, scheduled) => {
        const clicked = performance
          .getEntriesByName("capacity-order-click")
          .at(-1);
        return clicked
          ? performance.timeOrigin + clicked.startTime - scheduled
          : null;
      }, planned);
    await writer.getByRole("button", { name, exact: true }).waitFor();
    sample.writer_visible_ms = performance.now() - before;
    if (interrupted) {
      blocked.delete(a.id);
      if (direct) await second.setOffline(false);
    }
    await Promise.all(
      [observer, independent].map(async (frame, index) => {
        const target = frame.getByRole("button", { name, exact: true });
        await target.waitFor({ timeout: 35_000 });
        assert(await target.isEnabled());
        sample[
          index === 0 ? "same_context_usable_ms" : "other_context_usable_ms"
        ] = performance.now() - before;
      }),
    );
    assert.equal(
      await unrelated.getByRole("button", { name, exact: true }).count(),
      0,
    );
    sample.status = "passed";
  }

  await order("CAPACITY-001");
  blocked.add(a.id);
  if (direct) await second.setOffline(true);
  for (const connection of active)
    if (connection.sample.project === a.id) {
      connection.upstream.destroy();
      connection.res.destroy();
    }
  await order("CAPACITY-002", true);
  const iframe = (page) => page.locator("iframe.domain-sandbox-frame");
  const beforeRestart = await Promise.all(
    pages.map((page) => iframe(page).getAttribute("src")),
  );
  await stopHost();
  await startHost();
  // The proxied Host requires its test credential when it rotates the session.
  for (const [index, page] of pages.entries()) {
    await page.bringToFront();
    const recovered = (previous) => {
      const element = document.querySelector("iframe.domain-sandbox-frame");
      return !!element && element.getAttribute("src") !== previous;
    };
    const key = page.getByLabel("连接密钥", { exact: true });
    await Promise.race([
      key.waitFor(),
      page.waitForFunction(recovered, beforeRestart[index]),
    ]);
    if (await key.isVisible()) {
      assert(
        !tabsWithOperatorKey.has(page),
        "A tab holding the operator key must restore its session",
      );
      await login(page);
    }
    await page.waitForFunction(recovered, beforeRestart[index]);
  }
  await observer
    .getByRole("button", { name: "CAPACITY-002", exact: true })
    .waitFor();
  await order("CAPACITY-003");
  for (const page of pages) await page.close();
  for (let i = 0; i < 50 && active.size; i++) await delay(100);
  if (variant === "candidate") assert.equal(active.size, 0);
} catch (error) {
  failure = String(error);
  process.exitCode = 1;
} finally {
  writeFileSync(
    join(report, "result.json"),
    JSON.stringify(
      {
        variant,
        protocol,
        held,
        peak,
        connection_requests: history.length,
        worker_script_requests: workerScriptRequests,
        browser_errors: browserErrors,
        deferred: history.filter(({ frames }) =>
          frames.some(({ kind }) => kind === "stream-deferred"),
        ).length,
        actions: [...actions, ...orders],
        remaining_before_cleanup: active.size,
        failure,
        formal_capacity: false,
      },
      null,
      2,
    ),
  );
  writeFileSync(join(report, "streams.json"), JSON.stringify(history, null, 2));
  writeFileSync(
    join(report, "rpc-timing.json"),
    JSON.stringify(requests, null, 2),
  );
  await browser?.close();
  for (const connection of active) connection.upstream.destroy();
  await stopHost();
  for (const socket of proxySockets) socket.destroy();
  if (proxy?.listening) await new Promise((done) => proxy.close(done));
  rmSync(fixture, { recursive: true, force: true });
}
