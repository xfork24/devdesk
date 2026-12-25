import { test } from "node:test";
import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  existsSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { execFileSync } from "node:child_process";
import {
  mergeTeam,
  auditSuccessor,
} from "../../sdk/domain/lib/team-extension.mjs";
import {
  assembleWorkbench,
  workspacePages,
} from "../../sdk/domain/lib/workbench.mjs";
import { loadSdk } from "../../sdk/domain/lib/sdk.mjs";
import {
  definitionOf,
  previewTeam,
  teamArchive,
  auditTeam,
  auditExecution,
  changeDraft,
  implementedTeam,
} from "../../sdk/domain/lib/team-audit.mjs";

const repo = resolve(import.meta.dirname, "../..");
const sdk = loadSdk({ flag: resolve(repo, "sdk/domain") });
const def = resolve(repo, "tests/fixtures/domain-teams/production.json");
const sample = () => JSON.parse(readFileSync(def));
const input = resolve(repo, "tests/fixtures/domain-models/production.json");
const config = resolve(
  repo,
  "tests/fixtures/domain-teams/production-workbench.json",
);
const run = (...args) =>
  execFileSync(
    "node",
    [resolve(repo, "sdk/domain/cli/devdesk-domain.mjs"), ...args],
    {
      encoding: "utf8",
      stdio: "pipe",
      env: {
        ...process.env,
        DEVDESK_PYTHON:
          process.env.DEVDESK_PYTHON || resolve(repo, ".venv/bin/python3"),
      },
    },
  );
test("工作台校验页面顺序、重复、依赖与权限声明", () => {
  const { workbench, rpc } = JSON.parse(readFileSync(config));
  assert.deepEqual(
    workspacePages(workbench, rpc, rpc).map((x) => x.id),
    ["overview", "actors", "settings"],
  );
  const executionRpc = [
    "query.project_workflow_summary",
    "query.workflow_instance",
  ];
  assert.deepEqual(
    workspacePages(
      {
        ...workbench,
        pages: [...workbench.pages, "execution"],
        detailPages: ["execution"],
      },
      [...rpc, ...executionRpc],
      [...rpc, ...executionRpc],
    )
      .filter((x) => x.detail)
      .map((x) => x.id),
    ["execution"],
  );
  assert.throws(
    () => workspacePages({ ...workbench, detailPages: ["history"] }, rpc, rpc),
    /detailPages/,
  );
  assert.throws(() => workspacePages(workbench, [], rpc), /requires.rpc/);
  assert.throws(() => workspacePages(workbench, rpc, []), /目标环境/);
  const withSettings = {
    ...workbench,
    projectSettings: { export: "Preferences" },
  };
  assert.deepEqual(
    workspacePages(withSettings, rpc, rpc),
    workspacePages(workbench, rpc, rpc),
  );
  assert.throws(
    () => workspacePages({ ...withSettings, pages: [] }, rpc, rpc),
    /projectSettings/,
  );
  assert.throws(
    () =>
      workspacePages(
        { ...workbench, projectSettings: { export: "a.b" } },
        rpc,
        rpc,
      ),
    /projectSettings/,
  );
  for (const pages of [["unknown"], ["actors", "actors"], ["__proto__"]])
    assert.throws(() => workspacePages({ ...workbench, pages }, rpc, rpc));
});
test("工作台仅为已获授权的执行页接入可选的团队主管组件", () => {
  function moduleFor(
    pages,
    rpc,
    extraExport = "export function WorkflowManagerPage() {}",
  ) {
    const binding = { home: true, entry: "ui/web/main.mjs", export: "Home" };
    const files = new Map([
      [binding.entry, Buffer.from("export function Home() {}" + extraExport)],
    ]);
    const target = { renderer: "web.react", bindings: [binding] };
    assembleWorkbench(
      { label: "测试", businessLayout: false, pages },
      { requires: { rpc }, ui: { targets: [target] } },
      files,
      sdk,
    );
    return files.get(binding.entry).toString();
  }
  const rpc = [
    "query.ui_bootstrap",
    "query.project_workflow_summary",
    "query.workflow_instance",
  ];
  assert.match(
    moduleFor(["execution"], rpc),
    /workflowManagerPage: home\.WorkflowManagerPage/,
  );
  assert.doesNotMatch(moduleFor([], rpc), /workflowManagerPage/);
  assert.doesNotMatch(moduleFor(["execution"], rpc, ""), /workflowManagerPage/);
  assert.match(
    moduleFor(["execution"], rpc, 'export * from "./team.mjs";'),
    /workflowManagerPage/,
  );
  assert.throws(() => moduleFor(["execution"], rpc.slice(1)), /requires.rpc/);
});
test("定义、覆盖、外发边界与工程分流", () => {
  const plan = definitionOf(sample());
  for (const change of [
    (p) => p.items.pop(),
    (p) => (p.items[0].method = "open"),
    (p) => (p.items[0].evidence = "待定"),
    (p) => (p.items[4].links = ["D04.absent"]),
    (p) => (p.items[4].links = []),
    (p) => p.items.push(p.items[2]),
  ]) {
    const next = sample();
    change(next);
    assert.throws(() => definitionOf(next));
  }
  assert.throws(() =>
    definitionOf({ blueprint: plan, complete: false, open: [] }),
  );
  const next = sample();
  next.revision = 2;
  next.items[5].method = "domain";
  next.items[6].method = "platform";
  next.items[6].refs = ["builtin-tool-missing:7"];
  const preview = previewTeam(next, sdk, plan);
  assert.deepEqual(
    preview.features.map((x) => x.target),
    ["domain", "platform"],
  );
  assert.deepEqual(preview.changes.changed, ["D06.seal", "D07.proof"]);
  assert(!JSON.stringify(preview.features).includes("evidence"));
  next.items[6].method = "reference";
  assert.throws(() => previewTeam(next, sdk), /unknown-revision/);
});
test("SDK 编译、装配、制品和执行核对会拒绝错误绑定及无流程输出", (t) => {
  const temp = mkdtempSync(resolve(tmpdir(), "team-audit-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const path = resolve(temp, "src"),
    zip = resolve(temp, "pkg.zip");
  run(
    "compile-model",
    input,
    "--definition",
    def,
    "--workbench",
    config,
    "--out",
    path,
  );
  assert(existsSync(resolve(path, ".team-check.json")));
  assert.throws(
    () => run("compile-model", input, "--definition", def, "--out", path),
    /已存在/,
  );
  const plan = sample();
  run("build", path, "--out", zip);
  const check = JSON.parse(run("check-team", def, "--package", zip));
  assert.equal(check.audit.stage, "archive");
  assert.equal(check.audit.steps.length, 2);
  const pkg = teamArchive(zip, sdk);
  assert(!pkg.files.has(".team-check.json"));
  const installed = {
    active: {
      active: { digest: pkg.archive_sha256 },
      sources: pkg.sources.map((s) => ({ id: s.identity + ":" + s.revision })),
    },
    selection: JSON.parse(pkg.files.get("configurations/defaults.json")),
  };
  const proof = auditTeam(plan, pkg, sdk, installed);
  assert.throws(() => auditExecution(proof, []), /匹配执行/);
  assert.throws(
    () => auditTeam(plan, { ...pkg, archive_sha256: "other" }, sdk, installed),
    /ZIP/,
  );
  const editor = pkg.sources.find(
    (s) => s.identity === "production.cap.role.editor",
  );
  editor.skills = [];
  assert.throws(() => auditTeam(plan, pkg, sdk), /错绑/);
  editor.skills = ["production.skill.proof:1"];
  pkg.sources = pkg.sources.filter(
    (s) => s.identity !== "production.role.editor",
  );
  assert.throws(() => auditTeam(plan, pkg, sdk), /D04/);
});

test("实现清单保留签署定义，变更草案按项目和原因路由", () => {
  const plan = sample();
  const gap = plan.items.find((row) => row.id === "D06.seal");
  gap.method = "domain";
  gap.refs = [];
  const preview = previewTeam(plan, sdk);
  const mapping = {
    definition_sha256: preview.definition_sha256,
    refs: { "D06.seal": ["production.worker.seal:1"] },
  };
  assert.deepEqual(
    implementedTeam(plan, mapping).items[5].refs,
    mapping.refs["D06.seal"],
  );
  assert.deepEqual(gap.refs, []);
  mapping.refs["D07.proof"] = ["production.skill.changed:1"];
  assert.throws(() => implementedTeam(plan, mapping), /已签引用/);
  const link = {
    business: "project",
    intake: "intake",
    engineering: "software",
    platform: "devdesk",
  };
  const report = {
    link,
    approval: { confirmation: "synthetic" },
    audit: { stage: "project" },
  };
  for (const [kind, project] of Object.entries({
    data: "project",
    configuration: "project",
    skill: "project",
    domain: "software",
    platform: "devdesk",
    requirement: "intake",
  }))
    assert.equal(
      changeDraft(plan, report, { kind, item: gap.id, summary: "反馈" })
        .project,
      project,
    );
  assert.throws(
    () =>
      changeDraft(plan, preview, {
        kind: "skill",
        item: gap.id,
        summary: "反馈",
      }),
    /签署/,
  );
});
test("执行记录核对使用实际工作流版本和冻结执行器", () => {
  const audit = {
    stage: "project",
    steps: [
      {
        flow: "inspect.serve:1",
        key: "issue",
        tool: "test:1",
        outputs: ["result"],
      },
    ],
  };
  const record = {
    record: { id: "work" },
    plan: { steps: [{ key: "issue", executor: { tool_ref: "test:1" } }] },
    runtime: {
      status: "completed",
      workflow_ref: "inspect.serve:1",
      steps: [
        {
          status: "completed",
          id: "step",
          step: "issue",
          input_digest: "example",
          outputs: { result: "artifact" },
        },
      ],
    },
  };
  assert.equal(auditExecution(audit, [record]).evidence[0].instance, "work");
  record.plan.steps[0].executor.tool_ref = "test:2";
  assert.throws(() => auditExecution(audit, [record]), /匹配执行/);
});

test("新增业务三方合并保留省略定义、拒绝并行覆盖和原引用丢失", () => {
  const base = sample();
  const patch = {
    domain: base.domain,
    base_revision: 1,
    items: [{ ...base.items[0], id: "D01.register", title: "登记" }],
  };
  const merged = mergeTeam(base, patch);
  assert.equal(merged.blueprint.items.length, base.items.length + 1);
  assert.deepEqual(merged.changes.added, ["D01.register"]);
  assert.equal(merged.changes.retained.length, base.items.length);
  const current = structuredClone(base);
  current.revision++;
  current.items[0].title = "别人已修改";
  patch.items = [{ ...base.items[0], title: "本次修改" }];
  patch.change = [patch.items[0].id];
  assert.equal(mergeTeam(base, patch, current).blueprint, null);
  assert.equal(mergeTeam(base, patch).changes.changed[0], base.items[0].id);
  const flow = base.items.find((x) => x.id === "D08.print");
  patch.items = [{ ...flow, refs: [] }];
  patch.change = [flow.id];
  assert.deepEqual(mergeTeam(base, patch).changes.conflicts, ["D08.print"]);
});

test("同一包业务入口共用目录，默认页、旧定义和授权不可静默覆盖", (t) => {
  const temp = mkdtempSync(resolve(tmpdir(), "team-upgrade-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const path = resolve(temp, "src"),
    first = resolve(temp, "v1.zip"),
    next = resolve(temp, "v2.zip");
  run(
    "compile-model",
    input,
    "--definition",
    def,
    "--workbench",
    config,
    "--out",
    path,
  );
  const file = resolve(path, "domain.json");
  const manifest = JSON.parse(readFileSync(file));
  const update = () => writeFileSync(file, JSON.stringify(manifest));
  manifest.version = "1.0.0";
  const tabs = (manifest.workbench.businesses = [
    { id: "overview", label: "制版", workflows: ["production.print:1"] },
  ]);
  update();
  run("build", path, "--out", first);
  const before = teamArchive(first, sdk);
  manifest.version = "1.1.0";
  const tab = {
    id: "proof",
    label: "复核",
    entry: "ui/web/proof.mjs",
    export: "Proof",
    workflows: ["production.print:1"],
  };
  const patch = resolve(temp, "extend.json"),
    out = resolve(temp, "expanded");
  const delta = {
    domain: "production",
    digest: before.archive_sha256,
    version: "1.1.0",
    business: {
      ...tab,
      workflows: ["production.print:1", "production.check:1"],
    },
    files: [tab.entry],
    catalog: [
      before.sources[0],
      {
        ...before.sources.find((x) => x.type === "workflow"),
        identity: "production.check",
        name: "二次复核",
      },
    ],
  };
  const extend = () =>
    run(
      "extend-team",
      path,
      "--patch",
      patch,
      "--baseline-package",
      first,
      "--out",
      out,
    );
  mkdirSync(resolve(temp, "ui/web"), { recursive: true });
  writeFileSync(
    resolve(temp, tab.entry),
    "export function Proof() {return null}",
  );
  writeFileSync(patch, JSON.stringify({ ...delta, digest: "wrong" }));
  assert.throws(extend, /基线 ZIP/);
  writeFileSync(
    patch,
    JSON.stringify({
      ...delta,
      catalog: [{ ...before.sources[0], name: "覆盖旧修订" }],
    }),
  );
  assert.throws(extend, /原目录修订冲突/);
  assert(!existsSync(out));
  writeFileSync(patch, JSON.stringify(delta));
  assert.deepEqual(JSON.parse(extend()).added, ["proof"]);
  assert.equal(JSON.parse(readFileSync(file)).version, "1.0.0");
  assert.equal(
    JSON.parse(readFileSync(resolve(out, "domain.json"))).workbench.businesses
      .length,
    2,
  );
  assert(!existsSync(resolve(path, tab.entry)));
  tabs.push(tab);
  manifest.workbench.upgrade = {
    digest: before.archive_sha256,
    business: tab.id,
  };
  writeFileSync(
    resolve(path, tab.entry),
    "export function Proof() {return null}",
  );
  update();
  run("build", path, "--out", next);
  const audit = JSON.parse(
    run("check-team", def, "--package", next, "--baseline-package", first),
  );
  assert.deepEqual(audit.upgrade.added, ["proof"]);
  const candidate = teamArchive(next, sdk);
  const module = candidate.files.get("ui/web/devdesk-workspace.mjs");
  execFileSync("node", ["--input-type=module", "--check"], { input: module });
  assert.equal((module.toString().match(/角色与代理/g) ?? []).length, 1);
  assert.throws(() => auditSuccessor(candidate, before), /目录修订|默认|根流程|业务/);
  assert.deepEqual(auditSuccessor(before, { ...candidate, manifest: { ...candidate.manifest, version: before.manifest.version } }).added, ["proof"]);
  assert.throws(
    () => auditSuccessor(before, { ...candidate, sources: [] }),
    /目录修订/,
  );
  assert.throws(
    () => auditSuccessor(before, candidate, { digest: "stale" }),
    /签署基线/,
  );
  for (const invalid of [
    { id: "overview" },
    { id: "actors" },
    { workflows: ["missing:1"] },
    { required: ["query.domain.installed"] },
  ]) {
    tabs[1] = { ...tab, ...invalid };
    update();
    assert.throws(() => run("build", path, "--out", next), /冲突|根流程|授权/);
  }
});

test("平台 Feature 草案只导出已签署的平台项，禁止传递证据和原件", async () => {
  const { platformDraft } =
    await import("../../sdk/domain/lib/team-definition.mjs");
  const doc = sample();
  const row = doc.items.find(
    (r) => r.id.startsWith("D06.") && r.method !== "na",
  );
  row.method = "platform";
  row.evidence = "private";
  const decision = {
    signed: true,
    status: "completed",
    confirmation_id: "c1",
    data: { blueprint: doc },
  };
  const draft = platformDraft(
    decision,
    "intake",
    "dest",
    "fixture/repo",
    "abc",
  );
  assert.deepEqual(
    draft.items.find((r) => r.id === row.id),
    { id: row.id, title: row.title, acceptance: row.acceptance },
  );
  assert.ok(!JSON.stringify(draft).includes("private"));
  assert.throws(() => platformDraft({ ...decision, withdrawn: true }), /确认/);
});

test("单业务源码未声明 workbench 也生成业务目录，增量构建沿用首项", (t) => {
  const dir = mkdtempSync(resolve(tmpdir(), "implicit-workbench-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const source = resolve(dir, "src"),
    baseline = resolve(dir, "base.zip");
  run("compile-model", input, "--out", source);
  const manifest = JSON.parse(readFileSync(resolve(source, "domain.json")));
  assert.equal(manifest.workbench, undefined);
  run("build", source, "--out", baseline);
  const base = teamArchive(baseline, sdk);
  const index = "ui/web/devdesk-businesses.json";
  const [first] = JSON.parse(base.files.get(index).toString());
  assert.equal(first.label, "制版校核");
  assert.match(
    base.files.get("ui/web/devdesk-workspace.mjs").toString(),
    /kit.BusinessDirectory/,
  );
  assert.deepEqual(
    [...manifest.requires.rpc].sort(),
    base.manifest.requires.rpc,
  );
  const patch = resolve(dir, "addition.json"),
    out = resolve(dir, "extended");
  mkdirSync(resolve(dir, "ui/web"), { recursive: true });
  writeFileSync(
    resolve(dir, "ui/web/proof.mjs"),
    "export function Proof() {return null}",
  );
  writeFileSync(
    patch,
    JSON.stringify({
      domain: "production",
      version: "1.1.0",
      digest: base.archive_sha256,
      business: {
        id: "proof",
        label: "校核",
        entry: "ui/web/proof.mjs",
        export: "Proof",
        workflows: ["production.print:1"],
      },
      files: ["ui/web/proof.mjs"],
    }),
  );
  run(
    "extend-team",
    source,
    "--patch",
    patch,
    "--baseline-package",
    baseline,
    "--out",
    out,
  );
  const tabs = JSON.parse(teamArchive(out, sdk).files.get(index).toString());
  assert.deepEqual(tabs[0], first);
  assert.equal(tabs[1].id, "proof");
});
