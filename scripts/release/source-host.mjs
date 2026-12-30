// Foreground supervisor for a dedicated local source deployment. It owns the
// Host child. The release worker has no access to the supervisor's in-memory
// operator session or publisher key through the socket protocol.
import { execFileSync, spawn } from "node:child_process";
import {
  createPrivateKey,
  createPublicKey,
  generateKeyPairSync,
  randomBytes,
  sign,
} from "node:crypto";
import { once } from "node:events";
import {
  closeSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  realpathSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:net";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { check, grant, proof, releaseClient } from "./platform-release.mjs";
import {
  connection,
  digest,
  directory,
  hash,
  inspect,
  listener,
  need,
} from "./source-inspect.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const save = (file, value) =>
  writeFileSync(file, JSON.stringify(value), {
    flag: "wx",
    mode: 0o600,
    flush: true,
  });
const load = (file) => JSON.parse(readFileSync(file, "utf8"));
const stable = (file) => {
  need(realpathSync(file) === file, "Canonical path required");
  return file;
};
// Directory agreement does not prove that configuration can fix a failed call.
export function assessDiscovery(checks, result) {
  need(
    checks.length > 0 &&
      checks.every(
        (c) =>
          c.step === "discovery" &&
          c.port === "result" &&
          (c.op === undefined || c.op === "equals") &&
          ["string", "boolean", "number"].includes(typeof c.equals) &&
          /^\/[a-z_]+$/.test(c.pointer) &&
          Object.hasOwn(result, c.pointer.slice(1)),
      ),
    "Unknown discovery predicate",
  );
  return checks.some((c) => result[c.pointer.slice(1)] !== c.equals)
    ? {
        route: "platform",
        reason: "独立进程重现已授权的 Host 能力目录与接口契约不一致。",
      }
    : {
        route: "not_reproduced",
        reason:
          "能力目录符合已授权的检查条件。未验证调用参数和实际行为，无法判定原问题可通过配置解决。",
      };
}
const env = () => ({
  HOME: homedir(),
  PATH: process.env.PATH,
  USER: process.env.USER,
  LANG: "en_US.UTF-8",
});
const git = (repo, ...args) =>
  execFileSync("git", ["-C", repo, ...args], {
    encoding: "utf8",
    timeout: 90000,
    env: { ...env(), GIT_TERMINAL_PROMPT: "0" },
    stdio: ["ignore", "pipe", "ignore"],
  }).trim();
function key(root, name, create = false) {
  const file = join(root, name + ".pem");
  if (create)
    writeFileSync(
      file,
      generateKeyPairSync("ed25519").privateKey.export({
        format: "pem",
        type: "pkcs8",
      }),
      { mode: 0o600, flag: "wx", flush: true },
    );
  const s = statSync(stable(file));
  need(
    s.isFile() && s.uid === process.getuid() && !(s.mode & 0o077),
    "Private signing key required",
  );
  return createPrivateKey(readFileSync(file));
}
export function initialize(spec) {
  const root = directory(spec.directory);
  const {
    project_id,
    domain_epoch,
    port,
    data,
    repository,
    branch,
    previous,
    checkout,
    web,
    packages,
  } = spec;
  for (const path of [data, previous, checkout, web, packages]) stable(path);
  need(
    /^[-.\w]+\/[-.\w]+$/.test(repository) &&
      !branch.startsWith("-") &&
      !["main", "master"].includes(branch),
    "Use a dedicated release branch",
  );
  git(checkout, "check-ref-format", "refs/heads/" + branch);
  need(
    !git(checkout, "status", "--porcelain") &&
      Number.isSafeInteger(domain_epoch) &&
      domain_epoch > 0,
    "A clean source tree and active domain epoch are required",
  );
  const commit = git(checkout, "rev-parse", "HEAD");
  need(
    spec.source === commit,
    "Verify the installed baseline source before enrolling",
  );
  const publisher = key(root, "publisher", true),
    executor = key(root, "executor", true);
  const publisher_key = createPublicKey(publisher)
    .export({ type: "spki", format: "der" })
    .subarray(-32)
    .toString("base64");
  const adapter = (name) => {
    const file = join(here, name + ".mjs");
    return { file, sha256: digest(file), directory: root, publisher_key };
  };
  const modules = join(root, "modules");
  writeFileSync(
    modules,
    readFileSync(join(checkout, "crates/host/Cargo.toml")),
    { flag: "wx", mode: 0o600 },
  );
  const recipe = {
    project_id,
    domain_epoch,
    port,
    data,
    repository,
    branch,
    previous,
    candidate: join(root, "candidate", "devdesk-host"),
    baseline: proof(previous, commit, publisher),
    publisher_key,
    modules,
    modules_digest: digest(modules),
    capabilities: [
      "host_version",
      "package_format",
      "domain_protocol",
      "agent_improvement",
    ],
    limits: { http_ms: 5000, cli_ms: 30000 },
    driver: adapter("source-client"),
    inspector: adapter("source-inspect"),
    source_host: {
      directory: root,
      checkout,
      web,
      packages,
      controller: digest(fileURLToPath(import.meta.url)),
    },
  };
  const result = grant(JSON.stringify(recipe), executor);
  mkdirSync(join(root, "journal"), { mode: 0o700 });
  provisionPrincipals(root, project_id);
  save(join(root, "recipe.json"), recipe);
  save(join(root, "grant.json"), result);
  return result;
}

export function provisionPrincipals(root, project_id) {
  const credential = randomBytes(32).toString("hex");
  writeFileSync(join(root, "worker.token"), credential, {
    mode: 0o600,
    flag: "wx",
    flush: true,
  });
  // Decisions are signed in a distinct project session. The supervisor
  // never receives this credential when submitting a release receipt.
  const approver = randomBytes(32).toString("hex");
  writeFileSync(join(root, "approver.token"), approver, {
    mode: 0o600,
    flag: "wx",
    flush: true,
  });
  save(join(root, "principals.json"), {
    revision: 1,
    subjects: [
      {
        subject_id: "source-project-approver",
        key_sha256: hash(approver),
        grant: { project_id, role: "approver", version: 1 },
      },
      {
        subject_id: "source-release-worker",
        key_sha256: hash(credential),
        grant: { project_id, role: "release_executor", version: 1 },
      },
    ],
  });
}

function build(r, revision, publisher) {
  const { checkout, directory: root } = r.source_host;
  need(/^[0-9a-f]{40}$/.test(revision), "Invalid source revision");
  const remote = "https://github.com/" + r.repository + ".git",
    ref = "refs/heads/" + r.branch;
  need(
    git(checkout, "ls-remote", "--exit-code", remote, ref) ===
      revision + "\t" + ref,
    "Remote branch changed",
  );
  git(checkout, "fetch", "--no-tags", remote, ref);
  need(
    git(checkout, "rev-parse", "FETCH_HEAD") === revision,
    "Fetched another revision",
  );
  git(checkout, "merge-base", "--is-ancestor", r.baseline.source, revision);
  const changes = git(
    checkout,
    "diff",
    "--no-renames",
    "--name-only",
    r.baseline.source,
    revision,
  ).split("\n");
  need(
    changes.every((p) =>
      /^crates\/(host|core|domain|spi|adapters)\/(src|tests)\/[\w./-]+\.rs$/.test(
        p,
      ),
    ),
    "Change exceeds the trusted Rust source profile",
  );
  const source = join(root, "source"),
    out = join(root, "target");
  need(
    !existsSync(source) && !existsSync(out) && !existsSync(r.candidate),
    "A build already exists",
  );
  git(
    checkout,
    "-c",
    "core.hooksPath=/dev/null",
    "worktree",
    "add",
    "--detach",
    source,
    revision,
  );
  const fd = openSync(join(root, "build.log"), "wx", 0o600);
  try {
    execFileSync(
      "cargo",
      ["build", "--frozen", "--release", "-p", "devdesk-host"],
      {
        cwd: source,
        env: { ...env(), CARGO_TARGET_DIR: out },
        stdio: ["ignore", fd, fd],
        timeout: 780000,
      },
    );
    need(
      git(source, "rev-parse", "HEAD") === revision &&
        !git(source, "status", "--porcelain"),
      "Build changed its source",
    );
    mkdirSync(dirname(r.candidate), { mode: 0o700 });
    const temp = r.candidate + ".tmp";
    copyFileSync(join(out, "release", "devdesk-host"), temp);
    if (process.platform === "darwin") {
      const identity = readFileSync(
        join(
          homedir(),
          "Library/Application Support/DevDesk/signing/identity.txt",
        ),
        "utf8",
      ).trim();
      need(
        identity && identity !== "-",
        "Stable local signing identity required",
      );
      execFileSync(
        "/usr/bin/codesign",
        [
          "--force",
          "--sign",
          identity,
          "--identifier",
          "dev.devdesk.host",
          "--timestamp=none",
          temp,
        ],
        { stdio: ["ignore", fd, fd] },
      );
      execFileSync("/usr/bin/codesign", ["--verify", "--strict", temp], {
        stdio: ["ignore", fd, fd],
      });
    }
    renameSync(temp, r.candidate);
    return proof(r.candidate, revision, publisher);
  } finally {
    closeSync(fd);
  }
}

async function stop(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  const finished = once(child, "exit");
  need(child.kill("SIGUSR1"), "Cannot drain owned Host");
  const controller = new AbortController();
  try {
    const result = await Promise.race([
      finished,
      delay(120000, null, { signal: controller.signal }),
    ]);
    need(result && result[0] === 0, "Host did not drain cleanly");
  } finally {
    controller.abort();
  }
}

export async function trial(binary, sandbox, inputs) {
  const started = performance.now();
  const child = spawn(
    binary,
    ["--port", "0", "--data", join(sandbox, "data")],
    {
      cwd: sandbox,
      env: {
        ...env(),
        HOME: sandbox,
        DEVDESK_ACCESS_TOKEN: randomBytes(32).toString("hex"),
      },
      stdio: ["ignore", "pipe", "ignore"],
    },
  );
  const timer = setTimeout(() => child.kill("SIGTERM"), 90000);
  try {
    for await (const line of createInterface({ input: child.stdout })) {
      const match = /^http:\/\/127\.0\.0\.1:(\d+)\/?$/.exec(line.trim());
      if (!match) continue;
      const port = Number(match[1]);
      need(
        listener(port, binary, join(sandbox, "data")) === child.pid,
        "Wrong trial listener",
      );
      const observed = await inspect(binary, port, inputs);
      await stop(child);
      return {
        ...observed,
        elapsed_ms: Math.ceil(performance.now() - started),
        tokens: 0,
        cost_micros: 0,
        interventions: 0,
        environment_digest: hash(
          JSON.stringify([
            process.platform,
            process.arch,
            process.versions.node,
            digest(join(here, "source-inspect.mjs")),
          ]),
        ),
      };
    }
    throw new Error("No trial endpoint");
  } finally {
    clearTimeout(timer);
    if (child.exitCode === null && child.signalCode === null)
      child.kill("SIGTERM");
  }
}

export function authorized(r, raw, row, action, input) {
  const {
    policy,
    release,
    adoption_decision: a,
    adoption_preview: p,
  } = row.data;
  const intent = (row.restore ?? row).data.release.intent;
  need(
    row.id === input.request_id &&
      policy.delegation.project_id === r.project_id &&
      policy.require_human_decision === true &&
      policy.platform.release.recipe_digest === hash(raw) &&
      intent.operation_id === input.operation_id &&
      intent.action === (action === "measure" ? "verify" : action) &&
      ["claimed", "unknown"].includes(intent.state) &&
      Boolean(row.restore) === (action === "rollback"),
    "Unclaimed or unrelated operation",
  );
  if (action === "build") {
    const result = row.data.delivery_receipt.result,
      pr = result.pull_request;
    need(
      input.revision === result.revision &&
        pr.merged === true &&
        pr.repository === r.repository &&
        pr.base_branch === r.branch &&
        pr.merge_commit === input.revision &&
        result.synchronized === true &&
        result.sync.synchronized === true &&
        result.sync.revision === input.revision,
      "Unverified source",
    );
  }
  if (action === "adopt" || action === "rerun") {
    need(
      a?.decision === "accept" &&
        a.request_id === row.id &&
        a.preview_digest &&
        a.preview_digest === p?.preview_digest &&
        p.recipe_digest === hash(raw) &&
        p.dataset_digest === policy.platform.release.dataset_digest &&
        p.port === r.port &&
        a.candidate_digest === release.candidate.sha256 &&
        p.to_ref === a.candidate_digest,
      "Missing deployment approval",
    );
  }
  if (action === "measure") {
    const n = input.ordinal,
      k = policy.evaluation.repetitions;
    need(
      Number.isSafeInteger(n) &&
        n >= 0 &&
        n < policy.verification_cases.length * k * 2 &&
        input.run_id === hash(JSON.stringify([intent.operation_id, n])) &&
        input.binary ===
          (Math.floor(n / 2) % 2 === n % 2 ? r.previous : r.candidate) &&
        JSON.stringify(
          policy.verification_cases[Math.floor(n / 2 / k)].inputs,
        ) === JSON.stringify(input.inputs),
      "Unexpected measurement",
    );
  }
}

export async function launch(r, binary, token) {
  const { directory: root, web, packages } = r.source_host;
  const fd = openSync(join(root, "host.log"), "a", 0o600);
  const environment = {
    ...env(),
    DEVDESK_ACCESS_TOKEN: token,
    DEVDESK_PRINCIPALS_FILE: join(root, "principals.json"),
  };
  for (const key of [
    "GH_TOKEN",
    "DEVDESK_GITHUB_LOCAL_AUTH",
    "DEVDESK_PYTHON",
    "CODEX_HOME",
  ])
    if (process.env[key]) environment[key] = process.env[key];
  const child = spawn(
    binary,
    [
      "--data",
      r.data,
      "--port",
      String(r.port),
      "--web-dir",
      web,
      "--builtin-packages",
      packages,
      "--enable-builtin-packages",
    ],
    { cwd: root, env: environment, stdio: ["ignore", fd, fd] },
  );
  closeSync(fd);
  let error;
  child.once("error", (e) => {
    error = e;
  });
  for (let i = 0; i < 600; i++) {
    await delay(200);
    if (error) throw error;
    need(
      child.exitCode === null && child.signalCode === null,
      "Host exited before becoming ready",
    );
    if (!(await connection(r.port).catch(() => null))) continue;
    if (listener(r.port, binary, r.data) === child.pid) return child;
    break;
  }
  await stop(child);
  throw new Error("Host readiness failed");
}

/** Starts the new version in place of the running one. When it does not start, the old one
 * serves again and the caller learns why. */
export async function replaceHost(child, current, next, { stop, launch }) {
  await stop(child);
  try {
    return { child: await launch(next) };
  } catch (failure) {
    return { child: await launch(current), failure };
  }
}

async function supervise(root) {
  const raw = readFileSync(join(root, "recipe.json")),
    r = JSON.parse(raw);
  const publisher = key(root, "publisher"),
    executor = key(root, "executor");
  const standing = grant(raw, executor);
  need(
    root === r.source_host.directory &&
      standing.recipe_digest === load(join(root, "grant.json")).recipe_digest,
    "Changed release profile",
  );
  const tokenFile = join(root, "operator.token");
  if (!existsSync(tokenFile))
    writeFileSync(tokenFile, randomBytes(32).toString("hex"), {
      flag: "wx",
      mode: 0o600,
    });
  need(!(statSync(stable(tokenFile)).mode & 0o077), "Unsafe local session");
  const token = readFileSync(tokenFile, "utf8").trim();
  const current = join(root, "current.json");
  let active = existsSync(current)
    ? load(current)
    : { binary: r.previous, identity: r.baseline };
  need(
    [r.previous, r.candidate].includes(active.binary),
    "Unexpected installation",
  );
  check(active.binary, active.identity, r.publisher_key);
  let child;
  async function operate(action, input) {
    need(
      /^[a-f0-9]{64}$/.test(input.operation_id) &&
        input.request_id?.startsWith("workflow_improvement_request:"),
      "Invalid request",
    );
    const file = join(root, input.operation_id + ".json");
    need(
      listener(r.port, active.binary, r.data) === child.pid &&
        grant(raw, executor).dataset_digest === standing.dataset_digest,
      "Deployment changed",
    );
    check(active.binary, active.identity, r.publisher_key);
    const row = await releaseClient(
      r,
      token,
      false,
    )(r, input.request_id).query();
    authorized(r, raw, row, action, input);
    const { policy, release } = row.data;
    const original = policy.verification_cases[0];
    let location = file,
      value;
    if (action === "measure") {
      const sandbox = directory(
        join(root, "journal", input.operation_id, input.run_id),
      );
      need(sandbox === input.sandbox, "Wrong trial directory");
      location = join(sandbox, "sample.json");
      const identity =
        input.binary === r.previous ? r.baseline : release.candidate;
      check(input.binary, identity, r.publisher_key);
      save(location + ".started", { run_id: input.run_id });
      const observed = await trial(input.binary, sandbox, input.inputs);
      check(input.binary, identity, r.publisher_key);
      value = { ...observed, subject: identity.sha256, run_id: input.run_id };
    } else {
      need(!existsSync(file), "Operation already observed");
      save(file + ".started", {
        request_id: row.id,
        action,
        previous: active.binary,
      });
      if (action === "assess") {
        const { outputs } = await inspect(
          active.binary,
          r.port,
          original.inputs,
        );
        value = assessDiscovery(original.checks, outputs.discovery.result);
      } else if (action === "build") {
        value = build(r, input.revision, publisher);
      } else {
        need(
          ["adopt", "rollback", "rerun"].includes(action) &&
            input.data === r.data &&
            input.port === r.port,
          "Wrong service target",
        );
        const restore = action === "rollback";
        const next = {
          binary: restore ? r.previous : r.candidate,
          identity: restore ? r.baseline : release.candidate,
        };
        need(
          next.binary === input.binary &&
            JSON.stringify(input.inputs) === JSON.stringify(original.inputs),
          "Changed target or original",
        );
        check(next.binary, next.identity, r.publisher_key);
        if (action !== "rerun") {
          need(active.binary !== next.binary, "Target already running");
          const switched = await replaceHost(child, active.binary, next.binary, {
            stop,
            launch: (binary) => launch(r, binary, token),
          });
          child = switched.child;
          if (switched.failure) throw switched.failure;
          active = next;
          save(current + ".new", active);
          renameSync(current + ".new", current);
        }
        need(
          active.binary === next.binary &&
            child.pid === listener(r.port, next.binary, r.data),
          "Host did not switch",
        );
        const { outputs } = await inspect(
          active.binary,
          r.port,
          original.inputs,
        );
        value = { pid: child.pid, outputs };
      }
    }
    const report = {
      action,
      operation_id: input.operation_id,
      request_id: row.id,
      ...(action === "measure"
        ? { inputs: hash(JSON.stringify(input.inputs)) }
        : {}),
      value,
    };
    const signature = sign(
      null,
      Buffer.from("devdesk-source-observation-v1\n" + JSON.stringify(report)),
      publisher,
    ).toString("base64");
    save(location, { report, signature });
    return value;
  }
  let busy = false,
    closing = false;
  const socket = join(root, "host.sock");
  const server = createServer((client) => {
    client.setEncoding("utf8");
    client.setTimeout(30000, () => client.destroy());
    client.on("error", () => client.destroy());
    let body = "";
    client.on("data", async (chunk) => {
      body += chunk;
      if (body.length > 131072) return client.destroy();
      if (!body.includes("\n")) return;
      client.pause();
      client.setTimeout(0);
      if (!child || busy || closing) return client.end('{"ok":false}');
      busy = true;
      try {
        const { action, input } = JSON.parse(body);
        const value = await operate(action, input);
        client.end(JSON.stringify({ ok: true, value }));
      } catch (error) {
        console.error(
          "Source operation refused",
          error.message.split("\n")[0].slice(0, 120),
        );
        client.end('{"ok":false}');
      } finally {
        busy = false;
      }
    });
  });
  server.listen(socket);
  await once(server, "listening");
  try {
    child = await launch(r, active.binary, token);
    const worker = spawn(
      process.execPath,
      [
        join(here, "platform-release.mjs"),
        "serve",
        join(root, "recipe.json"),
        join(root, "executor.pem"),
        join(root, "journal"),
      ],
      {
        cwd: root,
        env: {
          PATH: process.env.PATH,
          DEVDESK_RELEASE_ACCESS_TOKEN: readFileSync(
            stable(join(root, "worker.token")),
            "utf8",
          ).trim(),
        },
        stdio: ["ignore", "inherit", "inherit"],
      },
    );
    console.log("Managed Host ready", r.port, child.pid);
    await new Promise((resolve) => {
      const end = () => {
        closing = true;
        resolve();
      };
      worker.once("exit", end);
      worker.once("error", end);
      process.once("SIGTERM", end);
      process.once("SIGINT", end);
    });
    if (worker.exitCode === null && worker.signalCode === null)
      worker.kill("SIGTERM");
    while (busy) await delay(100);
    await stop(child);
  } finally {
    server.close();
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  process.umask(0o077);
  const [mode, path] = process.argv.slice(2);
  if (mode === "init") console.log(JSON.stringify(initialize(load(path))));
  else if (mode === "serve") await supervise(directory(path));
  else throw new Error("Use init <configuration> or serve <private directory>");
}
