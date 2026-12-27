// Read-only Host discovery. Observations never contain a session, a dataset or raw CLI output.
import { execFileSync } from "node:child_process";
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, realpathSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export const hash = (bytes) => createHash("sha256").update(bytes).digest("hex");
export const digest = (file) => hash(readFileSync(file));
export const need = (ok, reason) => {
  if (!ok) throw new Error(reason);
};
export function directory(path) {
  const st = statSync(path);
  need(
    st.isDirectory() &&
      st.uid === process.getuid() &&
      !(st.mode & 0o077) &&
      realpathSync(path) === path,
    "Private canonical service directory required",
  );
  return path;
}
const run = (file, args) =>
  execFileSync(file, args, {
    env: { PATH: "/usr/bin:/bin:/usr/sbin:/sbin" },
    timeout: 30000,
    maxBuffer: 8388608,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
  });
export function listener(port, binary, data) {
  const lsof =
    process.platform === "darwin" ? "/usr/sbin/lsof" : "/usr/bin/lsof";
  const pid = Number(
    run(lsof, ["-nP", "-iTCP:" + port, "-sTCP:LISTEN", "-t"]).trim(),
  );
  need(Number.isSafeInteger(pid) && pid > 1, "A single listener is required");
  const open = run(lsof, ["-a", "-p", String(pid), "-Fn"]).split("\n");
  need(
    open.includes("n" + binary) &&
      open.includes("n" + join(data, "core", ".devdesk.lock")),
    "Unexpected service or dataset",
  );
  return pid;
}
export async function connection(port) {
  const res = await fetch("http://127.0.0.1:" + port + "/connection", {
    redirect: "error",
    signal: AbortSignal.timeout(4000),
  });
  const info = await res.json();
  need(
    res.ok &&
      info.authentication_required === true &&
      info.product === "devdesk",
    "Not a protected DevDesk endpoint",
  );
  return info;
}

// The only CLI operations in this profile are fixed, non-mutating commands.
// A case specifies a capability name, never an executable, URL or argument list.
export async function inspect(binary, port, inputs) {
  const { group, name } = inputs;
  need(
    ["rpc", "handlers"].includes(group) &&
      typeof name === "string" &&
      /^[a-zA-Z][a-zA-Z0-9_-]*(?:[.][a-zA-Z0-9_-]+)*$/.test(name) &&
      name.length < 160,
    "Unsupported discovery case",
  );
  const started = performance.now();
  const catalog = JSON.parse(run(binary, ["capabilities", "--describe"]));
  const abbreviated = JSON.parse(run(binary, ["capabilities", "--print"]));
  const split = performance.now();
  const info = await connection(port);
  const end = performance.now();
  const entry = catalog.discovery?.[group]?.[name];
  const names = group === "rpc" ? "rpc" : "platform_handlers";
  const provides = (doc) =>
    [...doc[names], ...doc.extensions.flatMap((e) => e[group] ?? [])].includes(
      name,
    );
  const result = {
    available: provides(catalog) && provides(abbreviated),
    described: Boolean(entry?.layer),
    protected: info.authentication_required,
    protocol: info.protocol_version,
  };
  if (group === "rpc")
    Object.assign(result, {
      access: entry?.access ?? null,
      scope: entry?.scope ?? null,
      precondition: entry?.precondition ?? null,
    });
  return {
    outputs: { discovery: { result } },
    metrics: {
      cli_ms: Math.ceil(split - started),
      http_ms: Math.ceil(end - split),
    },
  };
}

export async function reconcile(config, action, input) {
  const root = directory(config.directory);
  const file = join(root, input.operation_id + ".json");
  need(/^[a-f0-9]{64}$/.test(input.operation_id), "Invalid operation");
  const { report, signature } = JSON.parse(
    readFileSync(
      action === "measure" ? join(process.cwd(), "sample.json") : file,
    ),
  );
  const publicKey = createPublicKey({
    format: "der",
    type: "spki",
    key: Buffer.concat([
      Buffer.from("302a300506032b6570032100", "hex"),
      Buffer.from(config.publisher_key, "base64"),
    ]),
  });
  need(
    verify(
      null,
      Buffer.from("devdesk-source-observation-v1\n" + JSON.stringify(report)),
      publicKey,
      Buffer.from(signature, "base64"),
    ),
    "Altered source observation",
  );
  need(
    report.action === action &&
      report.operation_id === input.operation_id &&
      report.request_id === input.request_id,
    "Unrelated operation",
  );
  if (action === "measure") {
    need(
      report.value.run_id === input.run_id &&
        report.value.subject === digest(input.binary) &&
        report.inputs === hash(JSON.stringify(input.inputs)),
      "Unrelated measurement",
    );
  } else if (action === "build") {
    need(
      report.value.source === input.revision &&
        report.value.sha256 === digest(input.binary),
      "Build changed",
    );
  } else if (["adopt", "rollback", "rerun"].includes(action)) {
    const pid = listener(input.port, input.binary, input.data);
    const { outputs } = await inspect(input.binary, input.port, input.inputs);
    need(
      report.value.pid === pid &&
        JSON.stringify(report.value.outputs) === JSON.stringify(outputs),
      "Service changed",
    );
  } else need(action === "assess", "Unsupported operation");
  return report.value;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const { config, input } = JSON.parse(readFileSync(0, "utf8"));
  console.log(JSON.stringify(await reconcile(config, process.argv[2], input)));
}
