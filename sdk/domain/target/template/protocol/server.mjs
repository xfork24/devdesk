// The HTTPS entrance. A call without a known credential or in another shape is answered with a
// plain status and never with a signed statement, so nobody can take it for a business outcome.
import { randomUUID } from "node:crypto";
import { createServer } from "node:https";
import { same } from "./instance.mjs";
import { Conflict } from "./journal.mjs";
import { signed } from "./statement.mjs";

// Protects the memory of this process. No business payload comes near it.
const LARGEST_CALL = 16 * 1024 * 1024;

class Declined extends Error {
  constructor(status, message, problems) {
    super(message);
    Object.assign(this, { status, problems });
  }
}

async function bodyOf(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > LARGEST_CALL) throw new Declined(413, "请求过大");
    chunks.push(chunk);
  }
  // An amount this language cannot hold exactly must not be rounded.
  const exact = (_, value) => {
    if (Number.isInteger(value) && !Number.isSafeInteger(value)) throw new Declined(400, "数字超出可精确表示的范围");
    return value;
  };
  try {
    return JSON.parse(Buffer.concat(chunks), exact);
  } catch (error) {
    throw error instanceof Declined ? error : new Declined(400, "请求不是 JSON");
  }
}

/**
 * `credentials()` and `signer()` are read for every call, so both can be changed while it runs.
 * `stopping(request)`: the operator of this machine ends this process, as a crash would.
 */
export function serve({ target, path, tls, check, desk, credentials, signer, stopping, log = console.log }) {
  async function answer(request) {
    if (request.url !== path) throw new Declined(404, "没有这个地址");
    const [, token = ""] = /^Bearer (\S+)$/.exec(request.headers.authorization ?? "") ?? [];
    if (!credentials().some((known) => same(known, token))) throw new Declined(401, "凭据无效");
    if (request.method !== "POST") throw new Declined(405, "只接受 POST");
    const call = await bodyOf(request);
    const problems = check("Call", call);
    if (!problems.length && call.target !== target) problems.push("/target 不是本目标");
    const { args } = call;
    if (!problems.length && args && (args.key !== call.key || args.target !== target || args.digest !== call.digest))
      problems.push("/args 与外层字段不一致");
    if (problems.length) throw new Declined(400, "请求不符合协议", problems);
    const { evidence, body } = await desk.handle(call);
    log(`${new Date().toISOString()} ${call.op} ${call.action} ${call.key} #${call.attempt} ${evidence.verdict}`);
    return signed(
      { version: 2, target, key: call.key, request: call.request, message_id: randomUUID(), evidence, ...(body === null ? {} : { body }) },
      signer(),
    );
  }

  return createServer(tls, async (request, response) => {
    if (stopping(request)) return process.kill(process.pid, "SIGKILL");
    const send = (status, value) =>
      response.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify(value));
    try {
      send(200, await answer(request));
    } catch (error) {
      const status = error instanceof Conflict ? 409 : (error.status ?? 500);
      log(`${new Date().toISOString()} ${status} ${error.message} ${error.problems?.join("；") ?? ""}`);
      if (status === 500) log(error.stack);
      send(status, { error: status === 500 ? "内部错误" : error.message, problems: error.problems });
    }
  });
}
