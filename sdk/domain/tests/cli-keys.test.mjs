// 发布者私钥丢了就无法再为同一公钥签名，所以 keygen 不能覆盖已有文件。
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const CLI = fileURLToPath(new URL("../cli/devdesk-domain.mjs", import.meta.url));

function workspace(t) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "devdesk-keys-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return { dir, cli: (...args) => spawnSync(process.execPath, [CLI, ...args], { cwd: dir, encoding: "utf8" }) };
}

test("keygen 写出一对新密钥，私钥只有本人可读", (t) => {
  const { dir, cli } = workspace(t);
  const run = cli("keygen", "--out-private", "a.pem", "--out-public", "a.pub");
  assert.equal(run.status, 0, run.stderr);
  assert.match(readFileSync(path.join(dir, "a.pem"), "utf8"), /BEGIN PRIVATE KEY/);
  assert.equal(statSync(path.join(dir, "a.pem")).mode & 0o777, 0o600);
  assert.equal(Buffer.from(readFileSync(path.join(dir, "a.pub"), "utf8"), "base64").length, 32);
});

for (const [name, existing] of [["私钥", "a.pem"], ["公钥", "a.pub"]])
  test(`${name}文件已存在时 keygen 报错，两个文件都不改`, (t) => {
    const { dir, cli } = workspace(t);
    writeFileSync(path.join(dir, existing), "in use");
    const run = cli("keygen", "--out-private", "a.pem", "--out-public", "a.pub");
    assert.equal(run.status, 1);
    assert.ok(run.stderr.includes(existing), run.stderr);
    assert.match(run.stderr, /已存在/);
    assert.equal(readFileSync(path.join(dir, existing), "utf8"), "in use");
    assert.deepEqual(readdirSync(dir), [existing]);
  });

test("keygen --help 只显示用法，不生成密钥", (t) => {
  const { dir, cli } = workspace(t);
  for (const flag of ["--help", "-h"]) {
    const run = cli("keygen", flag);
    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /keygen \[--out-private/);
  }
  assert.deepEqual(readdirSync(dir), []);
  assert.ok(!existsSync(path.join(dir, "publisher.ed25519.pem")));
});

test("用法提示和文件头都列出 preflight", (t) => {
  const { cli } = workspace(t);
  const run = cli("no-such-command");
  assert.equal(run.status, 1);
  assert.match(run.stderr, /preflight <ZIP>/);
  assert.match(readFileSync(CLI, "utf8").split("import ")[0], /devdesk-domain preflight <ZIP>/);
});
