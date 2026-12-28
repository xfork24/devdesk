import assert from "node:assert/strict";
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { mkdirSync, mkdtempSync, readdirSync } from "node:fs";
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

// 最新一版编写技能带一份规则区块；规则改了而技能没刷新，就会和 SDK 的 check 各说各话。
test("软件开发包最新编写技能的规则区块与 SDK 规则一致", () => {
  const skills = new URL("../../../plugins/software-development/catalog/skills/", import.meta.url);
  if (!existsSync(skills)) return;
  const revision = (name) => Number(/^domain-package-authoring-v(\d+)\.md$/.exec(name)?.[1] ?? 0);
  const newest = readdirSync(skills).sort((a, b) => revision(b) - revision(a))[0];
  assert.ok(revision(newest) > 0);
  assert.ok(blockIsCurrent(readFileSync(new URL(newest, skills), "utf8")), `${newest}：运行 devdesk-domain rules --write 刷新技能里的规则区块`);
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

test("平台服务链接从公开业务绑定推导，构建不写页面、贡献或额外 RPC", async () => {
  const { servicePageRoute } = await import("../lib/service-model.mjs");
  const { assemble } = await import("../lib/package.mjs");
  const { loadSdk } = await import("../lib/sdk.mjs");
  const root = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-template-")), "acme.test");
  initPackage(root, "acme.test");
  addService(root, "echo");
  const before = readFileSync(path.join(root, "domain.json"), "utf8");
  const url = new URL(servicePageRoute(root, "acme.test.echo"), "http://localhost");
  assert.equal(url.searchParams.get("domain"), "acme.test");
  assert.equal(url.searchParams.get("view"), "service:acme.test.echo@1");
  assert.throws(() => servicePageRoute(root, "acme.test.missing"));
  const { manifest, files } = assemble(root, loadSdk());
  assert.equal(manifest.ui, undefined);
  assert.equal(manifest.businesses[0].entry, undefined);
  assert.deepEqual(manifest.requires.rpc ?? [], []);
  assert.ok(![...files.keys()].some(name => name.startsWith("ui/")));
  assert.equal(readFileSync(path.join(root, "domain.json"), "utf8"), before);
});

test("声明式工作台与 API 使用同一份服务包", async () => {
  const { compileService } = await import("../lib/service-model.mjs");
  const schema = {
    type: "object", additionalProperties: false, required: ["title"],
    properties: { title: { type: "string" } },
  };
  const model = {
    schema_version: 1, kind: "service",
    domain: { id: "acme", version: "0.1.0", revision: 1 },
    business: { id: "daily", title: "日报" },
    service: {
      id: "acme.daily", version: 1, title: "日报", modes: ["none"],
      input_schema: schema, output_schema: schema,
    },
    mapping: { title: "title" }, example: { title: "示例" },
  };
  const files = compileService({ ...model, frontend: "headless" });
  for (const frontend of ["workbench", "internal", "external"])
    assert.deepEqual(compileService({ ...model, frontend }), files);
  const declaration = files.get("domain.json");
  assert.equal(declaration.ui, undefined);
  assert.equal(declaration.businesses[0].entry, undefined);
  assert.deepEqual(declaration.requires?.rpc ?? [], []);
  assert.ok(![...files.keys()].some(name => name.startsWith("ui/")));
});


// 集群只接受文本或 content_base64，对象会以 invalid_file 拒绝。开发 Host 收到对象时按键排序写出，
// 已签样例核对文件摘要，所以文本也用同样的顺序。
test("声明模型生成的 JSON 文件以文本交付，两种环境都接受", async () => {
  const { compileService } = await import("../lib/service-model.mjs");
  const schema = {
    type: "object", additionalProperties: false, required: ["title", "count"],
    properties: { title: { type: "string" }, count: { type: "integer" } },
  };
  const files = compileService({
    schema_version: 1, kind: "service",
    domain: { id: "acme", version: "0.1.0", revision: 1 },
    business: { id: "daily", title: "日报" },
    service: {
      id: "acme.daily", version: 1, title: "日报", modes: ["none"],
      input_schema: schema, output_schema: schema,
    },
    mapping: { title: "title", count: "count" }, file: "daily.json", example: { title: "示例", count: 2 }, frontend: "headless",
  });
  const source = files.get("services/daily/src/handler.mjs");
  const { handlers } = await import(`data:text/javascript,${encodeURIComponent(source)}`);
  const { effect } = handlers["acme.daily.process"]({ input: { title: "示例", count: 2 } });
  assert.equal(effect.kind, "file");
  assert.equal(effect.content, '{"count":2,"title":"示例"}');
});

test("已有服务首页不会被包装成第二个包内业务目录", async () => {
  const { assemble } = await import("../lib/package.mjs");
  const { loadSdk } = await import("../lib/sdk.mjs");
  const root = path.join(mkdtempSync(path.join(os.tmpdir(), "devdesk-template-")), "acme.test");
  initPackage(root, "acme.test");
  addService(root, "echo");
  const file = path.join(root, "domain.json");
  const d = JSON.parse(readFileSync(file, "utf8"));
  const entry = "ui/web/service.mjs";
  const contribution = "acme.test.echo.workbench";
  const binding = { home: true, contribution, entry, export: "Workbench" };
  d.businesses[0].entry = entry;
  d.ui = {
    contributions: "ui/contributions.json",
    targets: [{ renderer: "web.react", sdk: 1, isolation: "iframe", bindings: [binding] }],
  };
  mkdirSync(path.join(root, "ui/web"), { recursive: true });
  writeFileSync(file, JSON.stringify(d));
  writeFileSync(path.join(root, entry), "export function Workbench() {}");
  writeFileSync(path.join(root, d.ui.contributions), JSON.stringify([{ id: contribution, title: "Echo" }]));
  const { manifest, files } = assemble(root, loadSdk());
  assert.deepEqual(manifest.ui.targets[0].bindings, [binding]);
  assert.ok(!files.has("ui/web/devdesk-workspace.mjs"));
  assert.ok(!files.has("ui/web/devdesk-businesses.json"));
});

test("修改业务时可移除旧版生成的首页，保留定制首页和其他业务", async () => {
  const { auditSuccessor } = await import("../lib/team-extension.mjs");
  const ref = { id: "acme.echo", version: 1 };
  const entry = "ui/web/service.mjs";
  const directory = {
    home: true, contribution: "acme.business-directory", entry: "ui/web/devdesk-workspace.mjs",
  };
  const bindings = [{ entry, contribution: "acme.echo.workbench" }, directory];
  const echo = { id: "echo", services: [ref] };
  const other = { id: "other", services: [{ id: "acme.other", version: 1 }] };
  const shared = {
    id: "acme", version: "0.1.0", requires: {}, runtime: { entry: "runtime/worker.mjs" },
    services: [ref, ...other.services],
  };
  const before = {
    files: new Map(), sources: [], archive_sha256: "old",
    manifest: { ...shared, businesses: [{ ...echo, entry }, other], ui: { targets: [{ bindings }] } },
  };
  const candidate = {
    files: new Map(), sources: [],
    manifest: {
      ...shared, businesses: [echo, other],
      upgrade: { intent: "modify", digest: "old", business: echo.id },
    },
  };
  assert.deepEqual(auditSuccessor(before, candidate).changed, ["echo"]);
  candidate.manifest.businesses[1] = { ...other, title: "changed" };
  assert.throws(() => auditSuccessor(before, candidate), /未保留原业务/);
  candidate.manifest.businesses[1] = other;
  directory.contribution = "acme.custom";
  assert.throws(() => auditSuccessor(before, candidate), /未保留原入口/);
});

test("交互模型先检查每个等待出口，再从同一份规则导出交付与预检依据", async () => {
  const { compileService } = await import("../lib/service-model.mjs");
  const model = JSON.parse(readFileSync(new URL("../../../tests/fixtures/domain-models/dispatch-review.json", import.meta.url)));
  const files = compileService(model);
  const root = "services/prepare";
  const contract = files.get(root + "/service.json");
  const sample = files.get(root + "/fixtures/review.json");
  assert.deepEqual(contract.resources.execution_v1, sample.execution_v1);
  for (const gate of contract.interactions) {
    const wait = sample.states.find((state) => state.role === gate.role);
    assert.deepEqual(new Set(gate.actions), new Set(Object.keys(wait.next)));
    assert.equal(wait.cancel, "cancelling");
  }
  assert.deepEqual(sample.retry, {after:["cancelled","failed"],request_key:"new"});
  const { handlers } = await import("data:text/javascript," + encodeURIComponent(files.get(root + "/src/handler.mjs")));
  const run = handlers[contract.handler];
  const draft = run({input:model.example});
  assert.equal(draft.effect.kind,"file");
  const ready = run({input:model.example,state:draft.state,receipt:sample.receipts[1]});
  assert.equal(ready.effect.role, "approver");
  assert.equal(ready.effect.quorum, contract.resources.execution_v1.max_quorum);
  assert.equal(ready.effect.kind, "interaction");
  assert.deepEqual(ready.effect.data.proposal, sample.expect.result);
  assert.equal(run({input:model.example,state:{step:"old-stage"}}).effect.code,"unknown_step");
  for (const id of ["supplement","signoff"]) {
    const invalid = structuredClone(model);
    invalid.review.exits[id].pop();
    assert.throws(()=>compileService(invalid),new RegExp("exits."+id));
  }
  assert.throws(()=>compileService({...model,file:undefined}),/file 指定交付文件/);
  assert.throws(()=>compileService({...model,service:{...model.service,modes:["none"]}}), /interactive/);
  const rigid = structuredClone(model);
  rigid.service.input_schema.required.push("site");
  assert.throws(()=>compileService(rigid),/review.field/);
});
