// devdesk-domain target init | check
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import path from "node:path";
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { Failure, loadSdk } from "../lib/sdk.mjs";
import { pause } from "./conformance/client.mjs";
import { admit, examine, resume, Unfit } from "./conformance/run.mjs";
import { checker } from "./template/protocol/schema.mjs";

const SCHEMA = "target-protocol.schema.json";
const TEMPLATE = fileURLToPath(new URL("./template/", import.meta.url));
// Schema, tool and template belong together, whatever other SDK `DEVDESK_SDK` points to.
const SDK = fileURLToPath(new URL("..", import.meta.url));
const RESTART_MS = 30_000;

export const USAGE = `用法：
  devdesk-domain target init <目录> [--name <目标名>]
  devdesk-domain target check --route FILE --credential FILE [--ca FILE] [--samples FILE]
      [--restart CMD] [--renew CMD] [--ledger CMD] [--only id,id] [--out FILE]
      [--wait-ms N] [--clock-tolerance-ms N] [--resume REPORT]
退出码：0 全部通过，1 有不符合项，2 没有不符合项但有未验证项，3 没有运行`;

const json = (file, what) => {
  try {
    return JSON.parse(readFileSync(file, "utf8"));
  } catch (error) {
    throw new Failure(`读不到${what} ${file}：${error.message}`);
  }
};
const sdkVersion = (sdk) => json(path.join(sdk.root, "package.json"), "SDK 清单").version;

function init(directory, name, sdk) {
  if (!directory) throw new Failure(USAGE);
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,139}$/.test(name)) throw new Failure("--name 只能用字母、数字与 . _ -");
  const home = path.resolve(directory);
  if (existsSync(home) && readdirSync(home).length) throw new Failure(`${home} 不是空目录`);
  mkdirSync(home, { recursive: true });
  cpSync(TEMPLATE, home, { recursive: true });
  renameSync(path.join(home, "_gitignore"), path.join(home, ".gitignore"));
  cpSync(path.join(sdk.schemas, SCHEMA), path.join(home, "protocol", SCHEMA));
  const edit = (file, changes) => {
    const at = path.join(home, file);
    const change = (text, [from, to]) => text.replace(from, () => to);
    writeFileSync(at, changes.reduce(change, readFileSync(at, "utf8")));
  };
  edit("target.config.json", [
    ['"target": "bank"', `"target": "${name}"`],
    ['"binding": "bank-adapter"', `"binding": "${name}-adapter"`],
  ]);
  edit("package.json", [
    ['"name": "devdesk-target"', `"name": "${name.toLowerCase()}"`],
    ['"private": true,', `"private": true,\n  "devdeskSdk": "${sdkVersion(sdk)}",`],
  ]);
  console.log(`devdesk-domain: 已生成 ${home}，下一步在该目录运行 node target.mjs setup`);
}

function shell(command) {
  const done = spawnSync(command, { shell: true, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  if (done.error || done.status !== 0)
    throw new Error(`命令失败：${command}\n${done.error?.message ?? `${done.stdout}${done.stderr}`.trim()}`);
  return done.stdout;
}

/** The command of the developer, or `ask`: a person does it and says so. */
async function carryOut(command, task) {
  if (command !== "ask") return shell(command);
  if (!process.stdin.isTTY) throw new Error("ask 需要在终端里运行");
  const terminal = createInterface({ input: process.stdin, output: process.stderr });
  await terminal.question(`${task}，完成后按回车：`);
  return terminal.close();
}

async function reachable(url) {
  const { hostname, port } = new URL(url);
  const once = () =>
    new Promise((resolve) => {
      const socket = connect(Number(port || 443), hostname);
      socket.once("connect", () => (socket.destroy(), resolve(true))).once("error", () => resolve(false));
    });
  for (const start = Date.now(); Date.now() - start < RESTART_MS; await pause(100)) if (await once()) return;
  throw new Error(`重启后 ${RESTART_MS / 1000} 秒内连不上 ${url}`);
}

const MARKS = { pass: "通过", fail: "不符合", unverified: "未验证", not_declared: "未声明" };

function tell({ id, title, status, reason, expected, calls }) {
  console.log(`[${MARKS[status]}] ${title}（${id}）${reason && status !== "fail" ? `：${reason}` : ""}`);
  if (status !== "fail") return;
  console.log(`    原因：${reason}\n    应当：${expected}`);
  for (const call of calls ?? [])
    console.log(`    ${call.op} ${call.action ?? ""} ${String(call.key).slice(0, 12)} #${call.attempt} -> ${call.answer}`);
}

function commandsOf({ restart, renew, ledger }, routeFile, check) {
  const commands = {
    async restart() {
      await carryOut(restart, "请重启目标");
      await reachable(json(routeFile, "路由").url);
    },
    async renew() {
      await carryOut(renew, `请续发证书并更新 ${routeFile}`);
      const route = json(routeFile, "路由");
      admit(route, check);
      return route;
    },
    ledger: async () => JSON.parse(shell(ledger)),
  };
  const given = { restart, renew, ledger };
  return Object.fromEntries(Object.entries(commands).filter(([name]) => given[name]));
}

const number = (values, name, fallback) => {
  const value = Number(values[name] ?? fallback);
  if (!Number.isInteger(value) || value < 0) throw new Failure(`--${name} 需要毫秒数`);
  return value;
};

function credentialOf(file) {
  const [first] = readFileSync(file, "utf8").trim().split("\n");
  if (!/^[!-~]{32,512}$/.test(first.trim()))
    throw new Failure("凭据应为 32 到 512 个可见 ASCII 字符，适配器只接受这样的凭据");
  return first.trim();
}

async function check(values, sdk) {
  for (const name of ["route", "credential"]) if (!values[name]) throw new Failure(`缺少 --${name}\n${USAGE}`);
  const rules = checker(json(path.join(sdk.schemas, SCHEMA), "协议 Schema"));
  const routeFile = path.resolve(values.route);
  const started = new Date().toISOString();
  const common = {
    route: json(routeFile, "路由"),
    credential: credentialOf(values.credential),
    ca: values.ca && readFileSync(values.ca),
    check: rules,
    tell,
  };
  const report = values.resume
    ? await resume({ ...common, file: values.resume })
    : await examine({
        ...common,
        samples: json(values.samples ?? "samples.json", "样例"),
        commands: commandsOf(values, routeFile, rules),
        only: values.only?.split(","),
        patience: number(values, "wait-ms", 60_000),
        tolerance: number(values, "clock-tolerance-ms", 5_000),
      });
  const { pass, fail, unverified, not_declared } = report.summary;
  console.log(`\n${report.target.target}：通过 ${pass}，不符合 ${fail}，未验证 ${unverified}，未声明 ${not_declared}`);
  if (values.out) {
    const facts = { sdk: sdkVersion(sdk), started, ended: new Date().toISOString(), ...report };
    writeFileSync(values.out, `${JSON.stringify(facts, null, 2)}\n`);
  }
  process.exitCode = fail ? 1 : unverified ? 2 : 0;
}

const NAMES = ["name", "route", "credential", "ca", "samples", "restart", "renew", "ledger", "only", "out", "wait-ms", "clock-tolerance-ms", "resume"];
const OPTIONS = {
  ...Object.fromEntries(NAMES.map((name) => [name, { type: "string" }])),
  help: { type: "boolean", short: "h" },
};

export async function run(args) {
  let parsed;
  try {
    parsed = parseArgs({ args, options: OPTIONS, allowPositionals: true });
  } catch (error) {
    throw new Failure(`${error.message}\n${USAGE}`);
  }
  const { values, positionals } = parsed;
  if (values.help) return console.log(USAGE);
  const [command, directory] = positionals;
  if (command === "init") return init(directory, values.name ?? "bank", loadSdk({ flag: SDK }));
  if (command !== "check") throw new Failure(USAGE);
  try {
    await check(values, loadSdk({ flag: SDK }));
  } catch (error) {
    if (!(error instanceof Unfit)) throw error;
    console.error(`devdesk-domain: ${error.message}`);
    process.exitCode = 3;
  }
}
