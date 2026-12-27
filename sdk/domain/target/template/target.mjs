#!/usr/bin/env node
// A target of the DevDesk Adapter. Your part is target.config.json, business/ and samples.json.
//
//   node target.mjs setup          keys, credential, test certificate and data/route.json
//   node target.mjs start          serve in the foreground
//   node target.mjs restart        kill the running one, as a crash would, and start in the background
//   node target.mjs stop           stop the one in the background
//   node target.mjs renew [--rotate | --compromised]   issue data/route.json again, with a new key
//   node target.mjs adopt-key      sign receipts with the new key, once every deployment knows it
//   node target.mjs ledger         every entry of the business as JSON
import { spawn } from "node:child_process";
import { closeSync, existsSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as business from "./business/index.mjs";
import { Desk } from "./protocol/desk.mjs";
import { Keys } from "./protocol/keys.mjs";
import { checker } from "./protocol/schema.mjs";
import { serve } from "./protocol/server.mjs";

const home = fileURLToPath(new URL(".", import.meta.url));
const read = (name) => JSON.parse(readFileSync(join(home, name), "utf8"));
const config = read("target.config.json");
const data = resolve(home, config.data);
const inside = (path) => resolve(home, path);
config.tls = { key: inside(config.tls.key), cert: inside(config.tls.cert) };
const keys = new Keys(data);
const check = checker(read("protocol/target-protocol.schema.json"));
const pidFile = join(data, "target.pid");

function issue() {
  const route = keys.issue(config);
  const statement = JSON.parse(Buffer.from(route.proof, "base64"));
  const problems = [
    ...check("Route", route).map((problem) => `route${problem}`),
    ...check("Certificate", statement).map((problem) => `证书${problem}`),
  ];
  if (problems.length) throw new Error(`target.config.json 不符合协议：\n  ${problems.join("\n  ")}`);
  console.log(`已写入 ${join(data, "route.json")}，有效期至 ${new Date(statement.valid_until).toISOString()}`);
}

function desk() {
  const wait = Math.max(config.capabilities.probe?.after_ms ?? 5_500, 5_000);
  const made = new Desk({
    file: join(data, "target.db"),
    actions: business.actions,
    historyComplete: config.history_complete === true,
    patience: wait * 0.8,
  });
  business.prepare(made.journal.db);
  return made;
}

function start() {
  if (!existsSync(join(data, "route.json"))) throw new Error("请先运行 node target.mjs setup");
  const { host, port } = config.listen;
  const tls = { key: readFileSync(config.tls.key), cert: readFileSync(config.tls.cert) };
  const server = serve({
    target: config.target,
    path: new URL(config.url).pathname,
    tls,
    check,
    desk: desk(),
    credentials: keys.credentials,
    signer: keys.signer,
  });
  server.listen(port, host, () => {
    writeFileSync(pidFile, String(process.pid));
    console.log(`目标 ${config.target}（${config.environment}）已在 ${config.url} 提供服务`);
  });
}

const reachable = () =>
  new Promise((done) => {
    const socket = connect(config.listen.port, config.listen.host);
    socket.once("connect", () => (socket.destroy(), done(true))).once("error", () => done(false));
  });

async function until(wanted) {
  while ((await reachable()) !== wanted) await new Promise((next) => setTimeout(next, 50));
}

async function stop() {
  if (!existsSync(pidFile)) return;
  try {
    process.kill(Number(readFileSync(pidFile, "utf8")), "SIGKILL");
    await until(false);
  } catch (error) {
    if (error.code !== "ESRCH") throw error;
  }
  rmSync(pidFile);
}

async function restart() {
  await stop();
  if (await reachable()) throw new Error(`端口 ${config.listen.port} 已被其他进程占用`);
  const log = openSync(join(data, "target.log"), "a", 0o600);
  const child = spawn(process.execPath, [fileURLToPath(import.meta.url), "start"], { cwd: home, detached: true, stdio: ["ignore", log, log] });
  closeSync(log);
  const ended = new Promise((_, fail) => child.once("exit", () => fail(new Error(`启动失败，见 ${join(data, "target.log")}`))));
  await Promise.race([until(true), ended]);
  child.unref();
  child.removeAllListeners();
  console.log(`目标 ${config.target} 已在后台运行，日志在 ${join(data, "target.log")}`);
}

const [command = "start", ...options] = process.argv.slice(2);
const commands = {
  setup() {
    keys.setup(config);
    issue();
    console.log(`调用凭据在 ${join(data, "credential")}`);
  },
  start,
  restart,
  stop,
  renew() {
    const compromised = options.includes("--compromised");
    if (compromised || options.includes("--rotate")) keys.rotate({ compromised });
    issue();
  },
  "adopt-key": () => keys.adopt(),
  ledger: async () => console.log(JSON.stringify(await business.ledger(desk().journal.db))),
};
try {
  if (!commands[command]) throw new Error(`未知命令 ${command}，可用 ${Object.keys(commands).join("、")}`);
  await commands[command]();
} catch (error) {
  console.error(`target: ${error.message}`);
  process.exitCode = 1;
}
