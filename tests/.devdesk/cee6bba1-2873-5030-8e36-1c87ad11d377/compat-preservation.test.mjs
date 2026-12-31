// 独立行为测试（Task cee6bba1-2873-5030-8e36-1c87ad11d377 / activate-repaired-trial-acceptance）
// 兼容与保留锚点（AC-13/AC-16）：启用修正后的验收契约（onboarding:27 / standard:33 / spec:6 /
// delivery:6 / coordinator:31）不得追溯改写旧修订与既有冻结实例的合同：
//   C1  旧修订在案可读、登记 manifest；旧默认链内容原样；旧入口（onboarding:26 → spec:5）的宽泛
//       检查口径封存为合入起点的行为记录（AC-1 要求记录旧入口实际业务结果的依据面）；v4 交付类型
//       无 defer 要求，既有冻结实例行为不变；released-workflows 与实体历史键保留。
//   C2  规则登记表 E10 ↔ docs 表行 ↔ skill.tester:10 规则表逐字一致（规则唯一登记源在启用过程中
//       不漂移）；判定器导出接口稳定（正式回归套件依赖的既有接口不变）。
// 仅使用 node 内置模块与仓库相对路径（自本文件目录解析），无网络、无环境变量、无子进程依赖。
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import { classifyOpenItem, evaluateTrialAcceptance } from "../../../plugins/domain-onboarding/shared/trial-rules/validate.mjs";

const ROOT = new URL("../../../", import.meta.url);
const CATALOG = "plugins/domain-onboarding/catalog/";
const read = (rel) => readFileSync(new URL(rel, ROOT), "utf8");
const exists = (rel) => {
  try {
    readFileSync(new URL(rel, ROOT));
    return true;
  } catch {
    return false;
  }
};
const readJson = (rel) => JSON.parse(read(rel));

const MANIFEST = readJson(CATALOG + "manifest.json");
const REGISTERED = new Set();
for (const files of Object.values(MANIFEST.types)) {
  if (!Array.isArray(files)) continue;
  for (const rel of files) REGISTERED.add(CATALOG + rel);
}

test("C1 AC-13 旧修订与既有冻结实例不受追溯改写：历史修订在案可读、旧链内容原样、宽泛口径封存于旧修订", () => {
  const legacy = [
    "workflow/onboarding-v20.json",
    "workflow/onboarding-v21.json",
    "workflow/onboarding-v22.json",
    "workflow/onboarding-v23.json",
    "workflow/onboarding-v24.json",
    "workflow/onboarding-v25.json",
    "workflow/onboarding-v26.json",
    "standard/standard-v27.json",
    "standard/standard-v28.json",
    "standard/standard-v29.json",
    "standard/standard-v30.json",
    "standard/standard-v31.json",
    "standard/standard-v32.json",
    "spec/spec.trial_acceptance-v3.json",
    "spec/spec.trial_acceptance-v4.json",
    "spec/spec.trial_acceptance-v5.json",
    "spec/spec.first_review-v4.json",
    "delivery_type/trial_acceptance-v3.json",
    "delivery_type/trial_acceptance-v4.json",
    "delivery_type/trial_acceptance-v5.json",
    "delivery_type/first_review-v4.json",
    "skill/skill.tester-v7.json",
    "skill/skill.tester-v8.json",
    "skill/skill.tester-v9.json",
    "skill/skill.tester-v10.json",
    "skill/skill.coordinator-v25.json",
    "skill/skill.coordinator-v26.json",
    "skill/skill.coordinator-v27.json",
    "skill/skill.coordinator-v28.json",
    "skill/skill.coordinator-v29.json",
    "skill/skill.coordinator-v30.json",
    "capability/cap.plan.coordinator.pi-glm-5-3-flash-v27.json",
    "agent/agent.plan.coordinator.pi-glm-5-3-flash-v27.json",
    "capability/cap.plan.coordinator-v23.json",
    "agent/agent.plan.coordinator-v23.json",
    "capability/cap.role.tester.zcode-glm-5-3-flash-v12.json",
    "agent/agent.role.tester.zcode-glm-5-3-flash-v12.json",
    "capability/cap.role.tester-v13.json",
    "agent/agent.role.tester-v13.json",
  ];
  for (const rel of legacy) {
    assert.ok(exists(CATALOG + rel), `旧修订必须保留可读：${CATALOG}${rel}`);
    assert.ok(REGISTERED.has(CATALOG + rel), `旧修订必须保留 manifest 登记：${CATALOG}${rel}`);
    assert.doesNotThrow(() => readJson(CATALOG + rel), `旧修订必须可解析：${CATALOG}${rel}`);
  }
  // 旧默认链原样：standard:32 仍声明 onboarding:26 为根与默认。
  const std32 = readJson(CATALOG + "standard/standard-v32.json");
  assert.deepEqual(std32.root_workflow_refs, ["domain-onboarding.onboarding:26"], "standard:32 的根工作流保持 :26");
  assert.equal(std32.default_workflow_ref, "domain-onboarding.onboarding:26", "standard:32 的默认工作流保持 :26");
  // 旧验收入口原样：onboarding:26 的 acceptance 仍绑定 spec:5 / delivery:5 / tester:10。
  const wf26 = readJson(CATALOG + "workflow/onboarding-v26.json");
  const steps26 = Object.fromEntries(wf26.data.steps.map((s) => [s.key, s]));
  assert.deepEqual(steps26.acceptance.spec_refs, ["domain-onboarding.spec.trial_acceptance:5"]);
  assert.equal(steps26.acceptance.outputs.result.delivery_ref, "domain-onboarding.trial_acceptance:5");
  assert.deepEqual(steps26.acceptance.required_skill_refs, ["domain-onboarding.skill.tester:10"]);
  assert.equal(steps26.handover.outputs.result.delivery_ref, "domain-onboarding.first_review:4");
  // 旧入口宽泛口径封存（合入起点的实际业务结果依据面）：spec:5 的检查仍写「看不到的事项写 not_reviewed」。
  const spec5 = readJson(CATALOG + "spec/spec.trial_acceptance-v5.json");
  const check5 = (spec5.data.checks ?? []).find((c) => c.key === "acceptance") ?? (spec5.data.checks ?? [])[0];
  assert.ok(
    String(check5.instructions ?? "").includes("看不到的事项写 not_reviewed"),
    "旧修订 spec:5 的宽泛检查口径原样保留（不在旧修订上改写历史）",
  );
  // 旧交付类型门禁原样：delivery:5 已有 defer 条件约束；v4 无 defer（既有冻结实例契约不变）。
  const dt5items = readJson(CATALOG + "delivery_type/trial_acceptance-v5.json").data.content_schema.properties.opinions.items;
  assert.ok((dt5items.allOf ?? []).some((node) => node?.if?.properties?.verdict?.const === "not_reviewed"), "delivery:5 的 defer 门禁保持");
  const dt4items = readJson(CATALOG + "delivery_type/trial_acceptance-v4.json").data.content_schema.properties.opinions.items;
  assert.equal(dt4items.properties.defer, undefined, "v4 的 opinions 条目不得出现 defer 要求");
  assert.ok(!("defer" in (dt4items.properties ?? {})) , "v4 不得新增 defer 属性");
  // released-workflows 与实体历史键保留（只追加，不删改）。
  const released = readJson("scripts/check/released-workflows.json").packages["domain-onboarding"]["entity type domain-onboarding.onboarding:11"];
  for (let revision = 20; revision <= 26; revision++) {
    assert.ok(released.includes(`domain-onboarding.onboarding:${revision}`), `released-workflows 保留 :${revision}`);
  }
  const entityKeys = readJson("plugins/domain-onboarding/configurations/entity-types/model.json")["domain-onboarding.onboarding:11"].workflows ?? {};
  for (let revision = 20; revision <= 26; revision++) {
    assert.deepEqual(entityKeys[`domain-onboarding.onboarding:${revision}`], { input: "request", outputs: {} }, `实体历史启动键 :${revision} 原样保留`);
  }
});

test("C2 AC-13/AC-16 规则登记表 E10、docs 表行与 skill.tester:10 规则表逐字一致，判定器导出接口稳定", () => {
  const registryRoot = readJson("schemas/service-acceptance-rules.json");
  const rules = Array.isArray(registryRoot.rules) ? registryRoot.rules : [];
  const e10 = rules.find((rule) => rule.id === "E10");
  assert.ok(e10, "规则登记表必须包含 E10");
  assert.ok(e10.fix.includes("只有已签条款本身表明只有正式首单才能观察"), "E10 fix 保留收紧后的延期口径");
  assert.ok(e10.reason.includes("把试装可取证或首单无法补证的已签事项写成 not_reviewed"), "E10 reason 保留收紧后的不通过情形");
  // docs 表行六列与登记表逐字一致（rules.rs 表文一致性测试的 node 侧保护）。
  const docs = read("docs/design/service-package-acceptance.md");
  const docsRow = docs.split("\n").find((line) => line.startsWith("| E10 |"));
  assert.ok(docsRow, "docs/design/service-package-acceptance.md 必须保留 E10 表行");
  const docsCells = docsRow.split("|").map((cell) => cell.trim()).slice(1, -1);
  assert.equal(docsCells.length, 6, "docs E10 表行必须保持六列");
  assert.deepEqual(
    docsCells.slice(1),
    [e10.title, e10.field, e10.reason, e10.owner, e10.fix],
    "docs E10 表行的规则/字段/不通过情形/责任域/怎样做到必须与登记表逐字一致",
  );
  // skill.tester:10 的 shared:rules 表行与登记表一致（skill-blocks 再生成不变式）。
  const skillBody = readJson(CATALOG + "skill/skill.tester-v10.json").data.body;
  const skillRow = skillBody.split("\n").find((line) => line.startsWith("| E10 |"));
  assert.ok(skillRow, "skill.tester:10 必须保留 E10 规则表行");
  const skillCells = skillRow.split("|").map((cell) => cell.trim()).slice(1, -1);
  assert.equal(skillCells.length, 5, "skill 规则表行必须保持五列（编号/规则/字段/不通过的情形/怎样做到）");
  assert.deepEqual(skillCells.slice(1), [e10.title, e10.field, e10.reason, e10.fix], "skill E10 行的规则/字段/不通过情形/怎样做到必须与登记表逐字一致");
  assert.ok(skillBody.includes("提交前自检 E5、E10、E12"), "skill.tester:10 保留提交前自检行");
  // 判定器导出接口稳定（正式回归与受管入口依赖的既有接口不变）。
  assert.equal(typeof classifyOpenItem, "function", "classifyOpenItem 导出必须保持");
  assert.equal(typeof evaluateTrialAcceptance, "function", "evaluateTrialAcceptance 导出必须保持");
  const anchor = evaluateTrialAcceptance({
    candidate: {
      build_id: "bld-anchor",
      evidence: { receipts: [{ id: "rcpt-a" }], open: [{ id: "X1", text: "授权运维在改码前核对并保存锁定基线记录。" }] },
      trial: { project: "proj-anchor", records: [] },
    },
    report: {
      receipts: ["rcpt-a"],
      opinions: [{ id: "X1", verdict: "not_reviewed", evidence: "首单才能观察", defer: { reason: "r", first_order_check: "c" } }],
    },
  });
  assert.equal(anchor.items[0].verdict, "failed", "锚点：试装可取证条款的延期仍判 failed");
  assert.equal(anchor.items[0].error.role, "研发岗", "锚点：基线缺证退研发岗");
});
