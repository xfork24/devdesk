// Kernel-owned bootstrap of a domain worker. It runs inside the read-only, network-isolated
// sandbox. In default single-shot mode it reads one JSON-RPC request from stdin and writes one
// reply. The pool reuses only the sandbox and transport. A fresh JS isolate owns
// the complete module graph for each invocation, including its globals and timers.
//
// A package entry only exports its handlers and does no I/O of its own:
//
//   export const handlers = { "package.handler": (input, core) => value };
//
// A handler refuses work by throwing an Error that carries a `code` of its own. The Host
// answers the caller with that code and message as `domain_handler_rejected`. Anything else
// that goes wrong here is a worker failure, which the Host reports as `domain_worker_failed`.
import { readFileSync } from "node:fs";
import { isMainThread, parentPort, Worker } from "node:worker_threads";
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

async function processRequest(request, handlers) {
  try {
    return await handleRequest(request, handlers);
  } catch (error) {
    return failure(request?.id, "worker_failed", describe(error));
  }
}

// Describe and invoke share the same isolate. The package is never imported by
// the long-lived process. Stop the isolate before admitting the next input.
function isolate() {
  const worker = new Worker(new URL(import.meta.url), {
    argv: [entry], stdout: true, stderr: true,
  });
  worker.stdout.resume();
  worker.stderr.resume();
  let pending, stopped;
  const fail = (error) => {
    stopped = error;
    pending?.reject(error);
    pending = undefined;
  };
  worker.on("error", fail);
  worker.on("exit", () => fail(new Error("handler exited without a reply")));
  worker.on("message", (output) => {
    pending?.resolve(output);
    pending = undefined;
  });
  return {
    ask(request) {
      if (stopped) throw stopped;
      return new Promise((resolve, reject) => {
        pending = { resolve, reject };
        worker.postMessage(request);
      });
    },
    close: () => worker.terminate(),
  };
}

if (!isMainThread) {
  const handlers = await loadHandlers();
  parentPort.on("message", async (request) => {
    parentPort.postMessage(await processRequest(request, handlers));
  });
} else if (!serve) {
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
  let current;
  const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
  for await (const line of rl) {
    if (!line.trim()) continue;
    let request, output;
    try {
      request = JSON.parse(line);
      current ??= isolate();
      output = await current.ask(request);
    } catch (error) {
      output = failure(request?.id, "worker_failed", describe(error));
    }
    if (request?.method !== "describe" || !output) {
      await current?.close();
      current = undefined;
    }
    process.stdout.write(`${output}\n`);
  }
  await current?.close();
}
