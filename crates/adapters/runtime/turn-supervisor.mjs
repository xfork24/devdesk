// First process of the container of one agent turn. It has no network and no mounts: everything
// comes and goes over its standard streams, one JSON value per line. Its source follows
// node-check.mjs in the same module, so both tell the same about the sandbox.
import * as fs from "node:fs";
import * as http from "node:http";
import { spawn } from "node:child_process";
import { dirname } from "node:path";

const say = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);

// Only \n ends a line. Node's readline also splits at U+2028, which a text may contain.
function lines(stream, take) {
  let rest = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    const parts = (rest + chunk).split("\n");
    rest = parts.pop();
    for (const line of parts) if (line.trim()) take(line);
  });
}

let begun = false;
let child;
// What arrives for the agent before it has started.
const early = [];
const waiting = new Map();

function gateway(port) {
  let serial = 0;
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const id = ++serial;
      waiting.set(id, response);
      const body = Buffer.concat(chunks).toString("utf8");
      say({ type: "devdesk.model.request", id, method: request.method, path: request.url, body });
    });
  });
  server.requestTimeout = 0;
  return new Promise((ready) => server.listen(port, "127.0.0.1", ready));
}

function reply({ id, status, content_type, body }) {
  const response = waiting.get(id);
  waiting.delete(id);
  response?.writeHead(status, { "content-type": content_type }).end(body);
}

async function start(setup) {
  // An end that depends on nobody: the node may be gone and the engine may keep the stream open.
  setTimeout(() => process.exit(3), setup.lifetime_ms);
  for (const [path, content] of Object.entries(setup.files)) {
    fs.mkdirSync(dirname(path), { recursive: true });
    fs.writeFileSync(path, content, { mode: 0o600 });
  }
  await gateway(setup.port);
  const [program, ...args] = setup.command;
  const env = { PATH: process.env.PATH, ...setup.env };
  child = spawn(program, args, { cwd: "/work", env, stdio: ["pipe", "pipe", "pipe"] });
  let last = "";
  child.stderr.on("data", (chunk) => (last = (last + chunk).slice(-600)));
  child.stdin.on("error", () => {});
  for (const line of early) child.stdin.write(`${line}\n`);
  lines(child.stdout, (line) => process.stdout.write(`${line}\n`));
  child.on("error", (error) => (last = String(error)));
  child.on("close", (code) => {
    // The rest may quote what the agent was working on, and this ends up in a log.
    const kind = last.match(/\b[A-Z]\w*Error\b(?: \[\w+\])?/)?.[0] ?? "";
    say({ type: "devdesk.agent.exited", detail: `${code} ${kind}`.trim() });
    setTimeout(() => process.exit(4), 200);
  });
}

lines(process.stdin, (line) => {
  const frame = JSON.parse(line);
  if (frame.type === "devdesk.agent.setup") {
    if (!begun) start(frame);
    begun = true;
  } else if (frame.type === "devdesk.model.reply") reply(frame);
  else if (child) child.stdin.write(`${line}\n`);
  else early.push(line);
});
process.stdin.on("end", () => process.exit(0));
say({ type: "devdesk.agent.sandbox", found: handlers["node.check"]() });
