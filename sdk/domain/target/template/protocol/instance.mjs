// Which process is this target? Never the number in data/target.pid: after a crash it may belong
// to another program. `stop` signals nobody. It shows the port the secret of the record, and only
// the process that wrote the record knows it and ends itself.
import { createHash, randomBytes, timingSafeEqual } from "node:crypto";
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { request } from "node:https";
import { connect } from "node:net";

const HEADER = "x-target-stop";
const PATIENCE_MS = 5_000;
const NOBODY = "没有结束任何进程";

/** Compares two secrets without telling by the time where they differ. */
export const same = (left, right) => {
  const hash = (text) => createHash("sha256").update(text).digest();
  return timingSafeEqual(hash(left), hash(right));
};

export const reachable = ({ host, port }) =>
  new Promise((done) => {
    const socket = connect(port, host);
    socket.once("connect", () => (socket.destroy(), done(true))).once("error", () => done(false));
  });

/** Shows the secret to whoever has the port. Its answer proves nothing, only the closed port does. */
const ask = ({ host, port, secret }) =>
  new Promise((done) => {
    const options = { host, port, headers: { [HEADER]: secret }, rejectUnauthorized: false, timeout: PATIENCE_MS };
    const call = request(options, (response) => response.resume().once("close", done));
    call.once("timeout", () => call.destroy()).once("error", done).once("close", done).end();
  });

/** Once the target listens: writes the record, and returns whether a request is its own `stop`. */
export function claim(file, { host, port }) {
  const secret = randomBytes(32).toString("hex");
  writeFileSync(`${file}.new`, JSON.stringify({ pid: process.pid, host, port, secret }), { mode: 0o600 });
  renameSync(`${file}.new`, file);
  return ({ headers, socket }) =>
    socket.remoteAddress === socket.localAddress && same(headers[HEADER] ?? "", secret);
}

/** Ends the target that wrote `file`, as a crash would. Throws if somebody else has its port. */
export async function stop(file) {
  if (!existsSync(file)) return;
  const record = JSON.parse(readFileSync(file, "utf8"));
  if (!(await reachable(record))) {
    console.log(`目标没有在运行，端口 ${record.port} 无人应答。清除上次的记录，${NOBODY}`);
    return rmSync(file);
  }
  await ask(record);
  for (const end = Date.now() + PATIENCE_MS; await reachable(record); await new Promise((next) => setTimeout(next, 50)))
    if (Date.now() > end)
      throw new Error(`不能证明端口 ${record.port} 上的程序是本目标，${NOBODY}。上次记录的进程号是 ${record.pid}，请核对后自行处理`);
  rmSync(file);
}
