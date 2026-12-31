// 独立行为测试（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract）
// 契约工件断言：验证收紧后的试装验收契约已落到登记表、交付类型、规范、技能、工作流与文档，
// 且旧修订、既有冻结实例与登记过的发布清单不被追溯改写（AC-1、AC-8、AC-10、AC-11、AC-13、AC-16）。
//
// 仅使用 node 内置模块与仓库相对路径（自测试文件目录解析），无网络、无环境变量依赖。
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

const ROOT = new URL("../../../", import.meta.url); // 仓库根 /work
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

const DT_V5 = "plugins/domain-onboarding/catalog/delivery_type/trial_acceptance-v5.json";
const SPEC_V5 = "plugins/domain-onboarding/catalog/spec/spec.trial_acceptance-v5.json";
const SKILL_V10 = "plugins/domain-onboarding/catalog/skill/skill.tester-v10.json";
const WF_V26 = "plugins/domain-onboarding/catalog/workflow/onboarding-v26.json";
const STD_V32 = "plugins/domain-onboarding/catalog/standard/standard-v32.json";

function registryRule(id) {
  const rules = readJson("schemas/service-acceptance-rules.json").rules;
  const row = rules.find((r) => r.id === id);
  assert.ok(row, `规则登记表必须登记 ${id}`);
  return row;
}

/** 抽取 Markdown 表格中 `| <id> | ...` 行的单元格（去掉首尾空单元格并 trim）。 */
function tableRowCells(text, id) {
  const line = text.split("\n").find((l) => l.startsWith(`| ${id} |`));
  assert.ok(line, `表格中必须存在 ${id} 行`);
  return line.split("|").slice(1, -1).map((c) => c.trim());
}

const registryE10 = () => {
  const r = registryRule("E10");
  return [r.id, r.title, r.field, r.reason, r.owner, r.fix];
};

test("T1 登记表 E10 行收紧：not_reviewed 必须携带 defer，failed 走五要素退回路径", () => {
  const r = registryRule("E10");
  // title/field/owner 保持不变，缩小级联面（既有 rules-checked 块不受影响）。
  assert.equal(r.title, "验收意见的范围", "E10 标题不得改变");
  assert.equal(r.field, "trial_acceptance.receipts、trial_acceptance.opinions", "E10 字段不得改变");
  assert.equal(r.owner, "接入 acceptance", "E10 责任步骤不得改变");
  assert.ok(
    /defer/.test(r.fix) && /first_order_check/.test(r.fix),
    "E10 的 fix 必须要求只有已签条款本身表明只有正式首单才能观察的事项才写 not_reviewed，且必须携带 defer（依赖理由 reason 与首单核验内容 first_order_check）",
  );
  assert.ok(
    /签署项/.test(r.fix) && /补证责任岗/.test(r.fix) && /退回步骤/.test(r.fix) && /复验要求/.test(r.fix),
    "E10 的 fix 必须要求试装即可取证的已签事项缺证即判 failed，用 needs_manager 写明签署项、缺失或不符证据、补证责任岗、退回步骤、复验要求",
  );
  assert.ok(
    !r.fix.includes("当前阶段无法观察的事项写 not_reviewed"),
    "E10 不得保留『当前阶段无法观察的事项写 not_reviewed』的过宽延期口径（它允许把试装可取证的事项挂靠首单延期）",
  );
});

test("T2 交付类型 trial_acceptance:5 存在：not_reviewed 条件强制 defer 结构", () => {
  assert.ok(exists(DT_V5), "交付类型修订 trial_acceptance-v5.json 必须存在：v4 的 opinions 条目无法结构化表达延期声明，机器门禁无从拒收无依据延期");
  const dt = readJson(DT_V5);
  assert.equal(dt.identity, "domain-onboarding.trial_acceptance", "新修订必须属于 trial_acceptance 交付类型");
  assert.equal(dt.revision, 5, "新修订版本号必须为 5");
  const items = dt.data.content_schema.properties.opinions.items;
  assert.equal(items.additionalProperties, false, "opinions 条目必须保持 additionalProperties:false");
  assert.ok(items.properties.defer, "opinions 条目必须声明 defer 结构（机器门禁面）");
  assert.deepEqual(items.properties.defer.required, ["reason", "first_order_check"], "defer 必须同时要求依赖理由 reason 与首单核验内容 first_order_check");
  assert.equal(items.properties.defer.additionalProperties, false, "defer 不得夹带其他字段");
  assert.equal(items.properties.defer.properties.reason.minLength, 1, "依赖理由 reason 不得为空");
  assert.equal(items.properties.defer.properties.first_order_check.minLength, 1, "首单核验内容 first_order_check 不得为空");
  const cond = (items.allOf ?? []).find((c) => c.if?.properties?.verdict?.const === "not_reviewed");
  assert.ok(cond, "必须用 if/then 条件约束：verdict 为 not_reviewed 时强制 defer");
  assert.ok(cond.then.required.includes("defer"), "verdict=not_reviewed 时必须 required defer，使缺 defer 的报告在起草、交付、签署时被拒收");
  assert.deepEqual(
    [...items.properties.verdict.enum].sort(),
    ["failed", "not_reviewed", "passed"],
    "verdict 枚举保持 passed/failed/not_reviewed 三种结论",
  );
});

test("T3 规范 spec.trial_acceptance:5 存在：三种结论收紧并写明退回与复验", () => {
  assert.ok(exists(SPEC_V5), "验收意见规范修订 spec.trial_acceptance-v5.json 必须存在");
  const spec = readJson(SPEC_V5);
  assert.equal(spec.identity, "domain-onboarding.spec.trial_acceptance", "新修订必须属于 spec.trial_acceptance");
  assert.equal(spec.revision, 5, "新修订版本号必须为 5");
  const body = spec.data?.body ?? "";
  assert.ok(/defer|依赖理由|首单核验内容/.test(body), "规范正文必须要求延期声明 defer（依赖理由与首单核验内容）");
  assert.ok(/退回/.test(body) && /复验/.test(body), "规范正文必须写明按责任岗退回的步骤与补证后的复验要求");
  assert.ok(/责任岗/.test(body), "规范正文必须写明 failed 报错要指明补证责任岗");
  assert.ok(!body.includes("候选阶段看不到"), "规范正文不得保留『候选阶段看不到』的过宽延期口径");
});

test("T4 技能 skill.tester:10 存在：五要素报错、提交前自检、规则表与登记表一致、无夹具字面量", () => {
  assert.ok(exists(SKILL_V10), "测试岗技能修订 skill.tester-v10.json 必须存在：tester:9 缺少结构化延期声明、五要素报错与退回路径");
  const skill = readJson(SKILL_V10);
  assert.equal(skill.identity, "domain-onboarding.skill.tester", "新修订必须属于 skill.tester");
  assert.equal(skill.revision, 10, "新修订版本号必须为 10");
  const body = skill.data?.body ?? "";
  for (const marker of ["签署项", "补证责任岗", "退回", "复验"]) {
    assert.ok(body.includes(marker), `技能正文必须包含 failed 报错五要素之一：${marker}`);
  }
  assert.ok(body.includes("提交前自检 E5、E10、E12"), "技能正文必须保留提交前自检行（E5、E10、E12）");
  assert.ok(!/B3|VAL-03|T3/.test(body), "技能正文只表达通用取证、分类、自检与退回职责，不得出现 B3/VAL-03/T3 等夹具业务字面量");

  const start = body.indexOf("<!-- shared:rules -->");
  const end = body.indexOf("<!-- /shared:rules -->");
  assert.ok(start >= 0 && end > start, "技能必须携带 shared:rules 规则表块（由登记表再生成）");
  const block = body.slice(start, end);
  const reg = registryRule("E10");
  assert.deepEqual(
    tableRowCells(block, "E10"),
    [reg.id, reg.title, reg.field, reg.reason, reg.fix],
    "技能规则表的 E10 行必须与登记表逐字一致（skill-blocks 再生成，五列：编号/规则/字段/不通过的情形/怎样改）",
  );
  const reg12 = registryRule("E12");
  assert.deepEqual(
    tableRowCells(block, "E12"),
    [reg12.id, reg12.title, reg12.field, reg12.reason, reg12.fix],
    "技能规则表的 E12 行必须与登记表逐字一致（既有收口条款复用，不改写）",
  );
});

test("T5 工作流 onboarding:26 绑定新修订并收紧任务说明（含两岗取证与自检声明）", () => {
  assert.ok(exists(WF_V26), "工作流修订 onboarding-v26.json 必须存在");
  const wf = readJson(WF_V26);
  assert.equal(wf.identity, "domain-onboarding.onboarding", "新修订必须属于 onboarding 工作流");
  assert.equal(wf.revision, 26, "新修订版本号必须为 26");
  const step = (key) => {
    const s = wf.data?.steps?.find((x) => x.key === key);
    assert.ok(s, `工作流必须保留 ${key} 步骤`);
    return s;
  };
  const acc = step("acceptance");
  assert.ok(acc.required_skill_refs.includes("domain-onboarding.skill.tester:10"), "acceptance 步必须绑定 skill.tester:10");
  assert.ok(acc.spec_refs.includes("domain-onboarding.spec.trial_acceptance:5"), "acceptance 步必须绑定 spec.trial_acceptance:5");
  assert.equal(acc.outputs.result.delivery_ref, "domain-onboarding.trial_acceptance:5", "acceptance 步必须交付 trial_acceptance:5");
  assert.ok(
    !acc.task_instructions.includes("候选阶段看不到的事项写 not_reviewed"),
    "acceptance 任务说明不得保留『候选阶段看不到的事项写 not_reviewed』的同因宽松口径（onboarding:25 的同因成员随 v26 一并修复）",
  );
  assert.ok(/自检|关联/.test(acc.task_instructions), "acceptance 指引必须明确授权运维在候选提交独立验收前检查证据与候选的关联并交接自检结果");
  const impl = step("implement");
  assert.ok(impl.task_instructions.includes("改码前"), "implement 指引必须明确研发在改码前核对并留存锁定基线原件");
  assert.ok(/自检|关联/.test(impl.task_instructions) && /提交前/.test(impl.task_instructions), "implement 指引必须明确研发在候选提交前检查证据来源、时点、对象与本候选的关联");
  const ho = step("handover");
  assert.ok(ho.required_skill_refs.includes("domain-onboarding.skill.tester:10"), "handover 步必须绑定 skill.tester:10（首单交接按同一岗位技能收口）");
});

test("T6 standard:32 根指向 onboarding:26，defaults 工作流指向 :26", () => {
  assert.ok(exists(STD_V32), "standard-v32.json 必须存在");
  const st = readJson(STD_V32);
  assert.equal(st.identity, "domain-onboarding.standard", "新修订必须属于 standard");
  assert.equal(st.revision, 32, "新修订版本号必须为 32");
  assert.ok(st.root_workflow_refs.includes("domain-onboarding.onboarding:26"), "standard:32 的根必须指向 onboarding:26");
  assert.equal(st.default_workflow_ref, "domain-onboarding.onboarding:26", "standard:32 的默认工作流必须指向 onboarding:26");
  const defaults = readJson("plugins/domain-onboarding/catalog/defaults.json");
  assert.equal(defaults.workflow_ref, "domain-onboarding.onboarding:26", "defaults 的工作流必须指向 onboarding:26");
  assert.equal(defaults.standard_ref, "domain-onboarding.standard:32", "defaults 的 standard 必须指向 standard:32");
});

test("T7 旧修订保留可读，既有冻结实例行为不被追溯改写", () => {
  // v4 交付类型保持原样：无 defer 要求，verdict 枚举不变（绑定 :4 的既有实例行为不变）。
  const v4Path = "plugins/domain-onboarding/catalog/delivery_type/trial_acceptance-v4.json";
  assert.ok(exists(v4Path), "trial_acceptance-v4.json 必须保留");
  const v4 = readJson(v4Path);
  assert.equal(v4.revision, 4, "v4 修订号不得改变");
  const v4items = v4.data.content_schema.properties.opinions.items;
  assert.ok(!v4items.properties.defer, "v4 不得被追溯加入 defer 要求（旧实例合同保持原样）");
  assert.ok(exists("plugins/domain-onboarding/catalog/spec/spec.trial_acceptance-v4.json"), "spec.trial_acceptance-v4 必须保留可读");
  assert.ok(exists("plugins/domain-onboarding/catalog/delivery_type/first_review-v4.json"), "first_review-v4 必须保留（E12 收口契约不变）");
  const v9 = readJson("plugins/domain-onboarding/catalog/skill/skill.tester-v9.json");
  assert.ok(v9.data.body.includes("逐项收口"), "tester:9 的首单交接职责保留（既有保留案例与评价标准不变）");
  const v25 = readJson("plugins/domain-onboarding/catalog/workflow/onboarding-v25.json");
  const acc25 = v25.data.steps.find((s) => s.key === "acceptance");
  assert.equal(acc25.outputs.result.delivery_ref, "domain-onboarding.trial_acceptance:4", "onboarding:25 的 acceptance 步仍交付 :4（既有冻结实例绑定不变）");
  assert.ok(acc25.required_skill_refs.includes("domain-onboarding.skill.tester:9"), "onboarding:25 的 acceptance 步仍绑定 tester:9（:25 仍可启动）");
  const st31 = readJson("plugins/domain-onboarding/catalog/standard/standard-v31.json");
  assert.ok(st31.root_workflow_refs.includes("domain-onboarding.onboarding:25"), "standard:31 仍指向 onboarding:25");
  const manifest = readJson("plugins/domain-onboarding/catalog/manifest.json");
  const listed = Object.values(manifest.types ?? {}).flat();
  for (const p of [
    "skill/skill.tester-v9.json",
    "delivery_type/trial_acceptance-v4.json",
    "spec/spec.trial_acceptance-v4.json",
    "workflow/onboarding-v25.json",
    "standard/standard-v31.json",
  ]) {
    assert.ok(listed.includes(p), `manifest 必须保留旧条目 ${p}（旧修订全部保留可读）`);
  }
});

test("T8 released-workflows 只追加 onboarding:26，role-coverage 指向 tester:10 与 trial_acceptance:5", () => {
  const rw = readJson("scripts/check/released-workflows.json");
  const pkg = rw.packages?.["domain-onboarding"];
  assert.ok(pkg, "released-workflows 必须登记 domain-onboarding 包");
  const all = Object.values(pkg).flat();
  assert.ok(all.includes("domain-onboarding.onboarding:25"), "既有已发布修订 onboarding:25 不得从清单移除");
  assert.ok(all.includes("domain-onboarding.onboarding:26"), "onboarding:26 必须追加进已发布工作流清单（只追加不删改）");
  const rc = readJson("scripts/check/role-coverage.json").roles?.["domain-onboarding.role.tester"];
  assert.ok(rc, "role-coverage 必须登记 domain-onboarding.role.tester");
  assert.ok(rc.skills.includes("domain-onboarding.skill.tester:10"), "role-coverage 的 tester 岗必须携带 skill.tester:10");
  assert.ok(rc.spec_refs.includes("domain-onboarding.spec.trial_acceptance:5"), "role-coverage 的 tester 岗 spec_refs 必须含 spec.trial_acceptance:5");
  assert.ok(rc.spec_refs.includes("domain-onboarding.spec.first_review:4"), "tester 岗既有的 first_review:4 保留");
});

test("T9 文档规则表与登记表逐字一致，生产文件无夹具业务字面量，同因成员口径不回潮", () => {
  const doc = read("docs/design/service-package-acceptance.md");
  const reg = registryRule("E10");
  const cells = tableRowCells(doc, "E10");
  assert.deepEqual(cells, registryE10(), "docs 的 E10 表行必须与登记表六列逐字一致（登记表只改 reason/fix，docs 同步）");
  const regJoin = registryE10().join("|");
  for (const [label, text] of [
    ["登记表 E10 行", regJoin],
    ["docs E10 表行", cells.join("|")],
  ]) {
    assert.ok(!/B3|VAL-03|T3/.test(text), `${label}不得出现 B3/VAL-03/T3 等夹具业务字面量（业务条件只保留在需求、验收标准与测试样例中）`);
  }
  const e13 = registryRule("E13");
  assert.ok(e13.fix.includes("不得写 not_reviewed"), "E13 判定边界保持不变：必测类别不得写 not_reviewed（非同因成员，不改写）");
});
