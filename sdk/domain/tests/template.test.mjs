import assert from "node:assert/strict";
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { mkdtempSync } from "node:fs";
import {
  agentsText, addService, addShared, initPackage, managedProblems, templateRecord, TEMPLATE_DIR, upgradeTemplate,
} from "../lib/template.mjs";
import { blockIsCurrent } from "../lib/rules.mjs";
import { loadService, runService } from "../testing.mjs";

// SDK 自带的 AGENTS.md 和 .devdesk/template.json 是 Host 建仓时原样写入的副本：
// 改了模板或规则后运行 devdesk-domain template refresh-sdk。
test("SDK 模板目录里的记录和 AGENTS.md 与模板、规则一致", () => {
  const record = JSON.parse(readFileSync(path.join(TEMPLATE_DIR, ".devdesk/template.json"), "utf8"));
  assert.deepEqual(record, templateRecord());
  assert.equal(readFileSync(path.join(TEMPLATE_DIR, "AGENTS.md"), "utf8"), agentsText());
});

// 编写技能 v11 带一份规则区块；规则改了而技能没刷新，就会和 SDK 的 check 各说各话。
test("软件开发包编写技能 v11 的规则区块与 SDK 规则一致", () => {
  const skill = new URL("../../../plugins/software-development/catalog/skills/domain-package-authoring-v11.md", import.meta.url);
  if (!existsSync(skill)) return;
  assert.ok(blockIsCurrent(readFileSync(skill, "utf8")), "运行 devdesk-domain rules --write 刷新技能里的规则区块");
});

test("init、add-shared、add-service 生成的包能直接运行，托管文件改动会被发现", async () => {
  const root = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-template-")), "acme.demo");
  initPackage(root, "acme.demo");
  assert.deepEqual(managedProblems(root), []);
  const declared = JSON.parse(readFileSync(path.join(root, "domain.json"), "utf8"));
  assert.deepEqual(declared, { id: "acme.demo", version: "0.1.0", template: { id: "devdesk-package", version: "1.0.0" } });
  addShared(root, "text");
  addService(root, "echo", { shared: ["text"] });
  const service = await loadService(root, "echo", { bundled: true });
  assert.equal(service.contract.uses.shared.text, "^1.0.0");
  const run = await runService(service, { input: { text: " x " } });
  assert.deepEqual(run.last.effect.result, { text: "x" });
  appendFileSync(path.join(root, "build.sh"), "echo local\n");
  assert.match(managedProblems(root).join(), /托管文件 build\.sh 被本地修改；本地定制写在 build\.local\.sh/);
  const { diff } = upgradeTemplate(root);
  assert.match(diff, /-echo local/);
  assert.deepEqual(managedProblems(root), []);
  assert.ok(existsSync(path.join(root, "services/echo/src/handler.mjs")));
});

test("构建保留签署的包名，包括包名与标识相同的情况", async () => {
  const { assemble } = await import("../lib/package.mjs");
  const { loadSdk } = await import("../lib/sdk.mjs");
  const root = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-template-")), "acme.test");
  initPackage(root, "acme.test");
  addService(root, "echo");
  const file = path.join(root, "domain.json");
  const source = JSON.parse(readFileSync(file, "utf8"));
  for (const title of [source.id, "工程报表", undefined]) {
    writeFileSync(file, JSON.stringify({ ...source, title }));
    assert.equal(assemble(root, loadSdk()).manifest.title, title);
  }
});

test("标准服务页与自动生成的总览分别保留可访问的入口", async () => {
  const { writeServicePage } = await import("../lib/service-model.mjs");
  const { assemble } = await import("../lib/package.mjs");
  const { loadSdk } = await import("../lib/sdk.mjs");
  const root = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-template-")), "acme.test");
  initPackage(root, "acme.test");
  addService(root, "echo");
  const { entry, contribution } = writeServicePage(root, "acme.test.echo");
  const { manifest, files } = assemble(root, loadSdk());
  const bindings = manifest.ui.targets.flatMap((t) => t.bindings);
  assert.equal(bindings.filter((b) => b.home).length, 1);
  assert.equal(bindings.find((b) => b.home).export, "Workspace");
  assert.equal(bindings.find((b) => b.contribution === contribution).entry, entry);
  assert.equal(manifest.businesses[0].entry, entry);
  assert.ok(files.has(entry));
});
