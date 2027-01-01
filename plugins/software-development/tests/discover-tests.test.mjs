import test from "node:test";
import assert from "node:assert/strict";
import { discoverTests } from "../runtime/worker.mjs";

// The Host sends revision, files, paths and matches; it no longer sends an `omitted` list.
const input = (files, paths = []) => ({ revision: "r1", files, paths, matches: {} });

test("an empty repository is discovered without an omitted list", () => {
  const result = discoverTests(input({}));
  assert.equal(result.source, "unconfigured");
  assert.deepEqual(result.notes, []);
});

test("a package.json test script yields a command regression", () => {
  const result = discoverTests(input({ "package.json": JSON.stringify({ scripts: { test: "node --test" } }) }));
  assert.equal(result.source, "repository");
  assert.deepEqual(result.configuration.regression.command.argv, ["npm", "test"]);
  assert.deepEqual(result.notes,
    ["项目依赖需在运行环境中准备；识别过程不会执行仓库脚本。"]);
});

test("packageManager pnpm declares pnpm test", () => {
  const manifest = (packageManager) => JSON.stringify({ packageManager, scripts: { test: "node --test" } });
  const result = discoverTests(input({ "package.json": manifest("pnpm@9.12.3") }));
  assert.equal(result.source, "repository");
  assert.deepEqual(result.configuration.regression.command.argv, ["pnpm", "test"]);
  assert.equal(result.configuration.regression.files[0], "package.json");
  assert.ok(result.notes[0].includes("pnpm"), "notes must mention pnpm");
});

test("packageManager yarn declares yarn test", () => {
  const result = discoverTests(input({
    "package.json": JSON.stringify({ packageManager: "yarn@4.5.0", scripts: { test: "node --test" } }),
  }));
  assert.equal(result.source, "repository");
  assert.deepEqual(result.configuration.regression.command.argv, ["yarn", "test"]);
  assert.ok(result.notes[0].includes("yarn"), "notes must mention yarn");
});

test("packageManager npm, missing, non-string or other tools still yield npm test", () => {
  const manifest = (packageManager) => JSON.stringify({ packageManager, scripts: { test: "node --test" } });
  for (const packageManager of ["npm@10.9.0", undefined, 42, null, true, {},
      "bun@1.2.3", "cnpm@9", "pnpm", "@scope/pkg@1.0.0"]) {
    const files = packageManager === undefined
      ? { "package.json": JSON.stringify({ scripts: { test: "node --test" } }) }
      : { "package.json": manifest(packageManager) };
    const result = discoverTests(input(files));
    assert.equal(result.source, "repository", String(packageManager));
    assert.deepEqual(result.configuration.regression.command.argv, ["npm", "test"], String(packageManager));
    assert.deepEqual(result.notes,
      ["项目依赖需在运行环境中准备；识别过程不会执行仓库脚本。"], String(packageManager));
  }
});

test("an empty pnpm version segment still selects pnpm", () => {
  const result = discoverTests(input({ "package.json": JSON.stringify({ packageManager: "pnpm@", scripts: { test: "node --test" } }) }));
  assert.deepEqual(result.configuration.regression.command.argv, ["pnpm", "test"]);
});

test("a repository with tests in several languages runs each file with its own runner", () => {
  const rust = (paths) => discoverTests(input({ "Cargo.toml": "[workspace]" }, ["tests/value.rs", ...paths]));
  const only = rust(["src/lib.rs"]);
  assert.equal(only.configuration.independent_runner, "cargo_test");
  assert.deepEqual(only.configuration.regression.command.argv, ["cargo", "test", "--workspace"]);
  assert.ok(only.notes[0].includes("engineering-sandbox-docker-rust"), only.notes[0]);
  const script = { "package.json": JSON.stringify({ scripts: { test: "node --test" } }) };
  for (const [files, paths] of [
    [{ "Cargo.toml": "[workspace]" }, ["web/a.test.mjs"]],
    [{ "Cargo.toml": "[workspace]" }, ["tests/test_a.py"]],
    [{ "Cargo.toml": "[workspace]", ...script }, []],
    [script, ["tests/test_a.py"]],
    [{}, ["tests/test_a.py", "a.test.ts"]],
  ]) {
    assert.equal(discoverTests(input(files, paths)).configuration.independent_runner, "mixed", JSON.stringify([files, paths]));
  }
  // A script file without tests does not make a second language.
  assert.equal(discoverTests(input(script, ["tools/build.py"])).configuration.independent_runner, "node_test");
});

test("a declared tests.json outranks a pnpm package.json", () => {
  const result = discoverTests(input({
    "package.json": JSON.stringify({ packageManager: "pnpm@9.12.3", scripts: { test: "node --test" } }),
    ".devdesk/tests.json": JSON.stringify({ regression: { runner: "node_test", files: ["a.test.mjs"] } }),
  }));
  assert.deepEqual(result.configuration.regression, { runner: "node_test", files: ["a.test.mjs"] });
  assert.deepEqual(result.files, [".devdesk/tests.json"]);
});

test("every python unittest file is listed", () => {
  const paths = Array.from({ length: 150 }, (_, i) => `tests/test_${i}.py`);
  const result = discoverTests(input({}, paths));
  assert.equal(result.files.length, 150);
});
