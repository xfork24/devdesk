// The template passes its own conformance tool, and targets that are wrong in one way do not.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { once } from "node:events";
import { createServer } from "node:net";
import os from "node:os";
import path from "node:path";
import { after, describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { remoteBusiness, startBank } from "./fixtures/target/bank.mjs";
import { VARIANTS } from "./fixtures/target/variants.mjs";

const SDK = fileURLToPath(new URL("..", import.meta.url));
const CLI = path.join(SDK, "cli/devdesk-domain.mjs");
const root = mkdtempSync(path.join(os.tmpdir(), "devdesk-target-"));
const running = new Set();

/** `{code, out}` of a command. Failing is an answer here. */
const node = (args, options = {}) =>
  new Promise((resolve) => {
    const env = { ...process.env, DEVDESK_SDK: "/another/checkout" };
    execFile(process.execPath, args, { env, maxBuffer: 1 << 28, ...options }, (error, stdout, stderr) =>
      resolve({ code: error ? (error.code ?? -1) : 0, out: stdout + stderr }));
  });
const freePort = () =>
  new Promise((resolve) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
const readJson = (file) => JSON.parse(readFileSync(file, "utf8"));

function edit(home, [file, from, to]) {
  const at = path.join(home, file);
  const text = readFileSync(at, "utf8");
  assert.ok(text.includes(from), `the template no longer contains what this variant changes: ${file}: ${from}`);
  writeFileSync(at, text.replace(from, () => to));
}

/** A running target made from the template. `config` changes its configuration. */
async function target(name, { edits = [], config = () => {}, business } = {}) {
  const home = path.join(root, name);
  const made = await node([CLI, "target", "init", home, "--name", "bank"]);
  assert.equal(made.code, 0, made.out);
  const settings = readJson(path.join(home, "target.config.json"));
  const port = await freePort();
  Object.assign(settings, { url: `https://127.0.0.1:${port}/v2`, listen: { host: "127.0.0.1", port } });
  settings.capabilities.retention_ms = 12_000;
  settings.capabilities.probe = { after_ms: 5_500, pauses_ms: [50, 100, 200, 500, 1_000], idle_ms: 1_000 };
  config(settings);
  writeFileSync(path.join(home, "target.config.json"), JSON.stringify(settings));
  if (business) writeFileSync(path.join(home, "business/index.mjs"), business);
  edits.forEach((change) => edit(home, change));
  running.add(home);
  for (const command of ["setup", "restart"]) {
    const done = await node(["target.mjs", command], { cwd: home });
    assert.equal(done.code, 0, done.out);
  }
  return home;
}

/** The tool's verdict, as a person would run it from the directory of the target. */
async function examine(home, ...options) {
  const done = await node([
    CLI, "target", "check", "--route", "data/route.json", "--credential", "data/credential", "--ca", "data/tls/ca.pem",
    "--restart", `"${process.execPath}" target.mjs restart`, "--renew", `"${process.execPath}" target.mjs renew --rotate`,
    "--ledger", `"${process.execPath}" target.mjs ledger`, "--out", "report.json", "--clock-tolerance-ms", "1000", ...options,
  ], { cwd: home });
  const file = path.join(home, "report.json");
  return { ...done, report: existsSync(file) ? readJson(file) : null };
}
const ids = (report, status) => report.results.filter((result) => result.status === status).map(({ id }) => id);

const onlyMoney = (settings) => Object.assign(settings.capabilities, { reservation: false, atomic: false });
function moneySamples(home) {
  const samples = readJson(path.join(home, "samples.json"));
  const keep = ({ charge, refund }) => ({ charge, ...(refund ? { refund } : {}) });
  const kept = { ...samples, actions: keep(samples.actions), refused: keep(samples.refused) };
  writeFileSync(path.join(home, "samples.json"), JSON.stringify(kept));
}

after(async () => {
  await Promise.all([...running].map((home) => node(["target.mjs", "stop"], { cwd: home })));
  rmSync(root, { recursive: true, force: true });
});

describe("target adapter kit", { concurrency: 6 }, () => {
  test("the template passes every requirement", async () => {
    const home = await target("template");
    const { code, out, report } = await examine(home);
    assert.equal(code, 0, out);
    assert.equal(report.summary.fail + report.summary.unverified + report.summary.not_declared, 0, out);
    assert.ok(report.summary.pass >= 30, out);
  });

  test("a target whose money is in another system passes, and says what it does not offer", async () => {
    const bank = await startBank();
    try {
      const home = await target("remote", { config: onlyMoney, business: remoteBusiness(bank.url) });
      moneySamples(home);
      const { code, out, report } = await examine(home);
      assert.equal(code, 0, out);
      assert.deepEqual(ids(report, "not_declared"), ["void", "group", "confirm", "release", "confirm_race", "lapse", "renew"]);
    } finally {
      bank.stop();
    }
  });

  for (const skew of [3_000, -3_000])
    test(`a clock that is ${skew} ms off changes nothing`, async () => {
      const edits = [["protocol/desk.mjs", "clock = Date.now", `clock = () => Date.now() + ${skew}`]];
      const home = await target(`skew${skew}`, { edits, config: (c) => (c.capabilities.retention_ms = 30_000) });
      const { code, out } = await examine(home, "--clock-tolerance-ms", "5000");
      assert.equal(code, 0, out);
    });

  for (const [name, { caught, edits, remote }] of Object.entries(VARIANTS))
    test(`${name} is caught by ${caught}`, async (t) => {
      const bank = remote && (await startBank());
      try {
        const business = bank && remoteBusiness(bank.url);
        const home = await target(name, { edits, business, config: remote ? onlyMoney : undefined });
        if (remote) moneySamples(home);
        const { code, out, report } = await examine(home);
        assert.equal(code, 1, out);
        const failed = ids(report, "fail");
        const { reason } = report.results.find(({ id }) => id === caught);
        t.diagnostic(`failed: ${failed.join(", ")}; ${caught}: ${reason}`);
        assert.ok(failed.includes(caught), out);
      } finally {
        if (bank) bank.stop();
      }
    });

  test("a production target, or one that does not say what it is, gets no call at all", async () => {
    for (const [name, environment, words] of [
      ["production", "production", /拒绝运行.*production/],
      ["silent", undefined, /拒绝运行.*没有写明 environment/],
    ]) {
      const home = await target(name);
      const file = path.join(home, "target.config.json");
      writeFileSync(file, JSON.stringify({ ...readJson(file), environment }));
      assert.equal((await node(["target.mjs", "renew"], { cwd: home })).code, 0);
      const { code, out, report } = await examine(home);
      assert.equal(code, 3, out);
      assert.match(out, words);
      assert.equal(report, null);
      assert.doesNotMatch(readFileSync(path.join(home, "data/target.log"), "utf8"), /^\d{4}-\d\d-\d\dT/m);
    }
  });

  test("a target that turns into a production target during the run gets no further call", async () => {
    const home = await target("turned");
    const config = path.join(home, "target.config.json");
    const turn = `const f = require("fs"), c = JSON.parse(f.readFileSync("${config}")); c.environment = "production"; f.writeFileSync("${config}", JSON.stringify(c))`;
    writeFileSync(path.join(home, "turn.cjs"), turn);
    const node_ = `"${process.execPath}"`;
    const { code, out, report } = await examine(home, "--only", "renewal,books", "--renew", `${node_} turn.cjs && ${node_} target.mjs renew`);
    assert.equal(code, 3, out);
    assert.match(out, /拒绝运行.*production/);
    assert.equal(report, null);
    assert.doesNotMatch(out, /books/);
  });

  test("a certificate somebody has edited, or one that has expired, is not tested", async () => {
    const home = await target("edited");
    const file = path.join(home, "data/route.json");
    const route = readFileSync(file, "utf8");
    const { proof, ...rest } = JSON.parse(route);
    const forged = { ...JSON.parse(Buffer.from(proof, "base64")), account: "other" };
    for (const [content, words] of [
      [{ ...rest, proof, account: "other" }, /与签名证书不一致：account/],
      [{ ...rest, proof: Buffer.from(JSON.stringify(forged)).toString("base64") }, /证书不可信/],
      [{ ...rest, proof, url: "http://127.0.0.1/v2" }, /路由不符合协议/],
    ]) {
      writeFileSync(file, JSON.stringify(content));
      const { code, out } = await examine(home);
      assert.equal(code, 3, out);
      assert.match(out, words);
    }
    const config = path.join(home, "target.config.json");
    writeFileSync(config, JSON.stringify({ ...readJson(config), certificate_days: -1 }));
    assert.equal((await node(["target.mjs", "renew"], { cwd: home })).code, 0);
    const { code, out } = await examine(home);
    assert.equal(code, 3, out);
    assert.match(out, /证书已经过期/);
  });

  test("a promise without a sample, and a check without its command, are not passed over", async () => {
    const home = await target("claims", { config: (settings) => (settings.capabilities.atomic = false) });
    moneySamples(home);
    const args = ["--route", "data/route.json", "--credential", "data/credential", "--ca", "data/tls/ca.pem", "--clock-tolerance-ms", "1000"];
    const done = await node([CLI, "target", "check", ...args, "--out", "report.json"], { cwd: home });
    const report = readJson(path.join(home, "report.json"));
    assert.equal(done.code, 1, done.out);
    assert.match(report.results.find(({ id }) => id === "confirm").reason, /声明了 reservation/);
    assert.deepEqual(ids(report, "unverified"), ["restart", "renewal", "books"]);
  });

  test("the window of an earlier run can be checked later", async () => {
    const home = await target("later");
    const first = await examine(home, "--only", "window", "--wait-ms", "0");
    assert.equal(first.code, 2, first.out);
    cpSync(path.join(home, "report.json"), path.join(home, "first.json"));
    const open = { ...first.report, window: { ...first.report.window, due: Date.now() + 3_600_000 } };
    writeFileSync(path.join(home, "open.json"), JSON.stringify(open));
    const early = await examine(home, "--resume", "open.json");
    assert.equal(early.code, 3, early.out);
    await new Promise((resolve) => setTimeout(resolve, first.report.window.due - Date.now() + 100));
    const late = await examine(home, "--resume", "first.json");
    assert.equal(late.code, 0, late.out);
  });

  test("stop and restart end nothing but this target, whatever data/target.pid says", async (t) => {
    const home = await target("foreign");
    const record = path.join(home, "data/target.pid");
    const { port } = readJson(path.join(home, "target.config.json")).listen;
    const run = (command) => node(["target.mjs", command], { cwd: home });
    const foreign = async (code) => {
      const child = spawn(process.execPath, ["-e", code]);
      t.after(() => child.kill("SIGKILL"));
      await once(child.stdout, "data");
      return child;
    };
    const survives = async (child, command) => {
      await new Promise((resolve) => setTimeout(resolve, 200));
      assert.equal(child.signalCode, null, `${command} killed a process that is not this target`);
    };

    // The target has crashed, and its number belongs to another program by now.
    const { pid, ...rest } = readJson(record);
    process.kill(pid, "SIGKILL");
    const bystander = await foreign('console.log("up"); setInterval(() => {}, 1e6)');
    for (const command of ["stop", "restart"]) {
      writeFileSync(record, JSON.stringify({ ...rest, pid: bystander.pid }));
      const done = await run(command);
      await survives(bystander, command);
      assert.equal(done.code, 0, done.out);
      assert.match(done.out, /没有结束任何进程/);
    }

    // The target runs, and is ended although the number beside its secret is wrong.
    writeFileSync(record, JSON.stringify({ ...readJson(record), pid: bystander.pid }));
    assert.equal((await run("stop")).code, 0);
    await survives(bystander, "stop");
    assert.ok(!existsSync(record));

    // The other program has the port as well. Nothing proves what it is.
    const listen = `require("net").createServer((s) => s.on("error", () => {}).on("data", () => s.end("no")))`;
    const squatter = await foreign(`${listen}.listen(${port}, "127.0.0.1", () => console.log("up"))`);
    for (const command of ["stop", "restart"]) {
      writeFileSync(record, JSON.stringify({ ...rest, pid: squatter.pid }));
      const done = await run(command);
      await survives(squatter, command);
      assert.equal(done.code, 1, done.out);
      assert.match(done.out, /没有结束任何进程/);
    }
  });

  test("init writes no key, keeps what is there, and is missing from a build-only SDK", async () => {
    const home = path.join(root, "fresh");
    await node([CLI, "target", "init", home, "--name", "carrier"]);
    assert.equal(readJson(path.join(home, "target.config.json")).target, "carrier");
    assert.equal(readJson(path.join(home, "package.json")).name, "carrier");
    assert.ok(!existsSync(path.join(home, "data")));
    assert.ok(readdirSync(home).includes(".gitignore"));
    const again = await node([CLI, "target", "init", home]);
    assert.equal(again.code, 1);
    assert.match(again.out, /不是空目录/);
    const sdk = path.join(root, "sdk");
    for (const part of ["cli", "lib", "package.json", "catalog.json"]) cpSync(path.join(SDK, part), path.join(sdk, part), { recursive: true });
    const bare = await node([path.join(sdk, "cli/devdesk-domain.mjs"), "target", "init", path.join(root, "none")]);
    assert.equal(bare.code, 1);
    assert.match(bare.out, /不含目标适配器开发包/);
  });
});
