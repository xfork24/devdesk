import assert from "node:assert/strict";
import childProcess from "node:child_process";
import dns from "node:dns";
import http from "node:http";
import http2 from "node:http2";
import https from "node:https";
import { syncBuiltinESMExports } from "node:module";
import net from "node:net";
import test from "node:test";
import tls from "node:tls";
import { handlers } from "../../../plugins/software-development/runtime/worker.mjs";

const connect = handlers["software-development.project.connect"];
const targetBranch = "release/v1";
const sshRepositories = [
  "git@github.com:owner/repo.git",
  "git@github.com:owner/repo",
  "ssh://git@github.com/owner/repo.git",
  "ssh://git@github.com/owner/repo",
];

const ioEntrypoints = [
  ["global", globalThis, ["fetch"]],
  ["http", http, ["request", "get"]],
  ["https", https, ["request", "get"]],
  ["http2", http2, ["connect"]],
  ["net", net, ["connect", "createConnection"]],
  ["net.Socket", net.Socket.prototype, ["connect"]],
  ["tls", tls, ["connect"]],
  ["dns", dns, ["lookup", "resolve"]],
  ["dns.promises", dns.promises, ["lookup", "resolve"]],
  ["child_process", childProcess, ["exec", "execFile", "execSync", "execFileSync", "spawn", "spawnSync", "fork"]],
];

function invokeLocally(t, input) {
  const calls = [];
  try {
    for (const [name, target, methods] of ioEntrypoints) {
      for (const method of methods) {
        t.mock.method(target, method, () => {
          const entrypoint = `${name}.${method}`;
          calls.push(entrypoint);
          throw new Error(`Unexpected I/O from project connection: ${entrypoint}`);
        });
      }
    }
    // Update named imports of Node built-ins as well as their default objects.
    syncBuiltinESMExports();
    try {
      return { plan: connect(input) };
    } catch (error) {
      if (typeof error?.code !== "string") throw error;
      return { error: { code: error.code, message: error.message } };
    }
  } finally {
    t.mock.restoreAll();
    syncBuiltinESMExports();
    assert.deepEqual(calls, [], "Project connection attempted network or process I/O");
  }
}

function connectionCase(id, label, input, expected) {
  test(`${id} ${label}: ${JSON.stringify(input)}`, (t) => {
    const actual = invokeLocally(t, input);
    t.diagnostic(JSON.stringify({ input, expected, actual, ioCalls: 0 }));
    assert.deepEqual(actual, expected);
  });
}

for (const repository of sshRepositories) {
  connectionCase("AC-1/AC-4", "normalize SSH",
    { repository, mainline: targetBranch },
    { plan: { repository: "owner/repo", mainline: targetBranch } });
}

connectionCase("AC-1/AC-4", "trim SSH input, preserve case and remove one suffix",
  { repository: "  ssh://git@github.com/Owner/Repo.git.git  ", mainline: targetBranch },
  { plan: { repository: "Owner/Repo.git", mainline: targetBranch } });

const normalized = { repository: "owner/repo", mainline: targetBranch };
for (const repository of ["owner/repo", "https://github.com/owner/repo.git", ...sshRepositories]) {
  connectionCase("AC-2", "explicit mainline and namespace",
    { repository, mainline: targetBranch, branch_namespace: targetBranch },
    { plan: { ...normalized, branch_namespace: targetBranch } });
  connectionCase("AC-2", "omitted namespace",
    { repository, mainline: targetBranch },
    { plan: normalized });
  connectionCase("AC-2", "omitted mainline with explicit namespace",
    { repository, branch_namespace: targetBranch },
    { error: { code: "branch_invalid", message: "Namespace must equal the target branch" } });
  connectionCase("AC-2", "omitted mainline and namespace",
    { repository },
    { plan: { repository: "owner/repo", mainline: "main" } });
}

connectionCase("AC-2", "HTTPS trailing slash",
  { repository: "https://github.com/owner/repo.git/", mainline: targetBranch },
  { plan: normalized });
connectionCase("AC-2", "mainline whitespace",
  { repository: "owner/repo", mainline: "  release/v1  ", branch_namespace: targetBranch },
  { plan: { ...normalized, branch_namespace: targetBranch } });

function invalidRepository(label, repository) {
  connectionCase("AC-3/AC-4", label,
    { repository, mainline: targetBranch, branch_namespace: targetBranch },
    { error: { code: "repository_invalid", message: "Expected a GitHub owner/repository" } });
}

for (const [label, scp, uri] of [
  ["other host", "git@example.com:owner/repo.git", "ssh://git@example.com/owner/repo.git"],
  ["other account", "alice@github.com:owner/repo.git", "ssh://alice@github.com/owner/repo.git"],
  ["explicit default port", "git@github.com:22:owner/repo.git", "ssh://git@github.com:22/owner/repo.git"],
]) {
  invalidRepository(label, scp);
  invalidRepository(label, uri);
}

for (const prefix of ["git@github.com:", "ssh://git@github.com/"]) {
  for (const [label, path] of [
    ["extra path", "owner/repo/extra"],
    ["incomplete path", "owner"],
    ["repeated slash", "owner//repo.git"],
    ["trailing slash", "owner/repo.git/"],
    ["dot segment", "./repo.git"],
    ["collapsible dot segment", "owner/../owner/repo.git"],
    ["encoded delimiter", "owner%2Frepo.git"],
    ["query", "owner/repo.git?ref=main"],
    ["fragment", "owner/repo.git#main"],
    ["empty repository after suffix removal", "owner/.git"],
    ["dot segment after suffix removal", "owner/..git"],
  ]) {
    invalidRepository(label, prefix + path);
  }
}
