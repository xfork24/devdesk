// Kernel-owned bootstrap of a domain worker. It runs inside the read-only, network-isolated
// sandbox. In default single-shot mode it reads one JSON-RPC request from stdin and writes one
// reply. When invoked with `--serve`, it loads the package entry once and serves newline-delimited
// JSON-RPC requests over stdin/stdout for the persistent worker pool.
//
// A package entry only exports its handlers and does no I/O of its own:
//
//   export const handlers = { "package.handler": (input, core) => value };
//
// A handler refuses work by throwing an Error that carries a `code` of its own. The Host
// answers the caller with that code and message as `domain_handler_rejected`. Anything else
// that goes wrong here is a worker failure, which the Host reports as `domain_worker_failed`.
import { readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const serve = args.includes("--serve");
const entry = args.find((arg) => !arg.startsWith("--")) ?? "/entry.mjs";
const API = 2;
const CODE = /^[a-z][a-z0-9_]{0,63}$/;
const describe = (error) =>
  error instanceof Error ? error.message : String(error);
const reply = (id, result) => JSON.stringify({ jsonrpc: "2.0", id, result });
const failure = (id, code, message, refused = false) =>
  JSON.stringify({
    jsonrpc: "2.0",
    id,
    error: {
      code: -32000,
      message,
      data: { code, ...(refused ? { refused: true } : {}) },
    },
  });

async function loadHandlers() {
  const { handlers } = await import(entry);
  if (
    handlers === null ||
    typeof handlers !== "object" ||
    Array.isArray(handlers)
  ) {
    throw new Error("the entry does not export a handlers table");
  }
  return handlers;
}

async function handleRequest(request, handlers) {
  if (request.method === "ping") {
    return reply(request.id, { api: API, ok: true });
  }
  if (request.method === "describe") {
    return reply(request.id, {
      api: API,
      handlers: Object.keys(handlers).sort(),
    });
  }
  if (request.method === "invoke") {
    const { handler, input, core } = request.params ?? {};
    if (!Object.hasOwn(handlers, handler))
      throw new Error(`the entry has no handler ${handler}`);
    if (typeof handlers[handler] !== "function") {
      throw new Error(`handler ${handler} is not a function`);
    }
    try {
      return reply(request.id, await handlers[handler](input, core));
    } catch (error) {
      return failure(
        request.id,
        CODE.test(error?.code ?? "") ? error.code : "handler_failed",
        describe(error),
        true,
      );
    }
  }
  throw new Error(`unknown method ${request.method}`);
}

if (!serve) {
  let request = null;
  let output;
  try {
    request = JSON.parse(readFileSync(0, "utf8"));
    const handlers = await loadHandlers();
    output = await handleRequest(request, handlers);
  } catch (error) {
    output = failure(request?.id, "worker_failed", describe(error));
  }
  process.stdout.write(output);
} else {
  let handlers = null;
  let loadError = null;
  try {
    handlers = await loadHandlers();
  } catch (error) {
    loadError = error;
  }
  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
  for await (const line of rl) {
    if (!line.trim()) continue;
    let request = null;
    let output;
    try {
      request = JSON.parse(line);
      if (loadError) throw loadError;
      output = await handleRequest(request, handlers);
    } catch (error) {
      output = failure(request?.id, "worker_failed", describe(error));
    }
    process.stdout.write(`${output}\n`);
    if (loadError) break;
  }
}
