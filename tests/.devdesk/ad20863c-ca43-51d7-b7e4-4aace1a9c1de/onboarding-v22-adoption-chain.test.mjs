// 独立 Node 契约检查 — Task ad20863c-ca43-51d7-b7e4-4aace1a9c1de（设计 G3：领域采用链）。
// 断言目标行为（非现状）：domain-onboarding.onboarding:22 / domain-onboarding.standard:28 /
// domain-onboarding.spec.onboarding_definition:4 的采用链闭包生效、v22 写明签署稿 lint 契约、
// spec v4 checks 与 v3 逐字一致、旧修订（v21/spec v3/standard-v27）逐字未动且可读。
//
// 运行器：node_test（冻结配置）。无网、只读源码，仅用 Node 内建模块。
// 仅覆盖本 Task（G3）文件，不假设并行任务（G1 Host 门禁、G2 内核工具目录）的改动可见。
import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";

// ---- 定位仓库根（从本文件目录向上找 plugins/domain-onboarding/catalog/manifest.json）----
let ROOT = path.dirname(fileURLToPath(import.meta.url));
for (let i = 0; i < 12; i += 1) {
  if (existsSync(path.join(ROOT, "plugins/domain-onboarding/catalog/manifest.json"))) break;
  const up = path.dirname(ROOT);
  if (up === ROOT) break;
  ROOT = up;
}

const V22_REF = "domain-onboarding.onboarding:22";
const STANDARD28_REF = "domain-onboarding.standard:28";
const SPEC4_REF = "domain-onboarding.spec.onboarding_definition:4";
const SKILL10_REF = "domain-onboarding.skill.analyst:10";
const DT7_REF = "domain-onboarding.onboarding_definition:7";

// 冻结基线 955e93f5a384c6055b2c479d5885566f9efc546c 的旧修订文件字节摘要，
// 用于断言「旧修订逐字未动且保持可读」（PRD AC-7 / Task AC-C-3）。
const FROZEN_OLD_REVISIONS = [
  {
    file: "plugins/domain-onboarding/catalog/workflow/onboarding-v21.json",
    sha256: "366ad688c4097b95dddf4b3ef7cbd66b82ac4d804f58b2128d0a753a7a55b6e3",
  },
  {
    file: "plugins/domain-onboarding/catalog/spec/spec.onboarding_definition-v3.json",
    sha256: "cc4f3839eee51ab7e54426ed7ade0f721913a61db4791cd34d6c8219bb824d4e",
  },
  {
    file: "plugins/domain-onboarding/catalog/standard/standard-v27.json",
    sha256: "1e00d25c5fc9c0e0baf1543897e32706ac6a505f1b77e8db59545b97eac04d84",
  },
];

// ---- 辅助：读取 JSON，缺失/损坏时给出业务断言失败而非环境崩溃 ----
const loadJson = (rel, what) => {
  let text;
  try {
    text = readFileSync(path.join(ROOT, rel), "utf8");
  } catch {
    assert.ok(false, `${rel} 不存在：${what}（冻结基线缺少本次 Task 的目标新行为）`);
  }
  try {
    return JSON.parse(text);
  } catch (err) {
    assert.ok(false, `${rel} 不是合法 JSON：${err?.message ?? err}`);
  }
};

const readText = (rel, what) => {
  try {
    return readFileSync(path.join(ROOT, rel), "utf8");
  } catch {
    assert.ok(false, `${rel} 不存在：${what}`);
  }
};

const clone = (value) => JSON.parse(JSON.stringify(value));
const squash = (text) => String(text).replace(/\s+/g, "");
const sha256 = (text) => createHash("sha256").update(text, "utf8").digest("hex");

// web.mjs 常量提取（与 plugins/domain-onboarding/build.py check_page_entry 的 constant() 同一正则口径）
const pageConstant = (source, name) => {
  const match = source.match(new RegExp(`^const ${name} = "([^"]+)";`, "m"));
  return match ? match[1] : undefined;
};

// ---- A. :22 采用链闭包（Task AC-C-1 / AC-C-3；PRD AC-7、AC-1、AC-12.1）----

test("catalog/defaults.json 采用 onboarding:22 与 standard:28", () => {
  const defaults = loadJson(
    "plugins/domain-onboarding/catalog/defaults.json",
    "项目默认配置必须存在",
  );
  assert.equal(
    defaults.workflow_ref,
    V22_REF,
    `defaults.json workflow_ref 必须指向 ${V22_REF}（新派发默认入口采用新修订）`,
  );
  assert.equal(
    defaults.standard_ref,
    STANDARD28_REF,
    `defaults.json standard_ref 必须指向 ${STANDARD28_REF}`,
  );
});

test("services/lifecycle/service.json 发布 v2 并将 launch 固定绑定 :22/:28", () => {
  const service = loadJson(
    "plugins/domain-onboarding/services/lifecycle/service.json",
    "生命周期服务定义必须存在",
  );
  assert.equal(service.id, "domain-onboarding.lifecycle", "服务 id 不变");
  assert.equal(
    service.version,
    2,
    "服务内容变更必须以新版本发布（version 1→2），旧版本随已安装包保持可读",
  );
  const fixed = service.operations?.launch?.fixed;
  assert.ok(fixed, "operations.launch.fixed 必须存在");
  assert.equal(
    fixed.workflow_ref,
    V22_REF,
    `服务 launch 固定绑定 workflow_ref 必须指向 ${V22_REF}`,
  );
  assert.equal(
    fixed.standard_ref,
    STANDARD28_REF,
    `服务 launch 固定绑定 standard_ref 必须指向 ${STANDARD28_REF}`,
  );
});

test("standard-v28 将 root/default 工作流指向 :22 且其余与 v27 一致", () => {
  const v27 = loadJson(
    "plugins/domain-onboarding/catalog/standard/standard-v27.json",
    "旧修订 standard-v27 必须存在",
  );
  const v28 = loadJson(
    "plugins/domain-onboarding/catalog/standard/standard-v28.json",
    "新修订 standard-v28 必须存在并参与采用链",
  );
  assert.equal(v28.type, "standard");
  assert.equal(v28.identity, "domain-onboarding.standard");
  assert.equal(v28.revision, 28, "standard 新修订号必须为 28");
  assert.deepEqual(
    v28.root_workflow_refs,
    [V22_REF],
    `standard-v28 root_workflow_refs 必须为 [${V22_REF}]`,
  );
  assert.equal(
    v28.default_workflow_ref,
    V22_REF,
    `standard-v28 default_workflow_ref 必须指向 ${V22_REF}`,
  );
  const a = clone(v27);
  const b = clone(v28);
  for (const obj of [a, b]) {
    delete obj.revision;
    delete obj.root_workflow_refs;
    delete obj.default_workflow_ref;
  }
  assert.deepEqual(b, a, "standard-v28 除修订号与两个工作流引用外必须与 v27 逐字一致");
});

test("entity-types onboarding:11 声明可启动 :22 且保留 :20/:21", () => {
  const model = loadJson(
    "plugins/domain-onboarding/configurations/entity-types/model.json",
    "实体类型配置必须存在",
  );
  const entity = model["domain-onboarding.onboarding:11"];
  assert.ok(entity, "实体类型 domain-onboarding.onboarding:11 必须存在");
  const workflows = entity.workflows;
  assert.ok(workflows, "onboarding:11 必须声明 workflows 映射");
  assert.ok(
    workflows[V22_REF],
    `onboarding:11.workflows 必须包含 ${V22_REF}（实体可启动工作流声明）`,
  );
  for (const ref of ["domain-onboarding.onboarding:20", "domain-onboarding.onboarding:21"]) {
    assert.ok(workflows[ref], `既有工作流 ${ref} 必须保留（已发布修订不得移除）`);
  }
});

test("web.mjs unifiedFlow 指向 :22", () => {
  const source = readText("plugins/domain-onboarding/web.mjs", "工作台页面入口必须存在");
  const unifiedType = pageConstant(source, "unifiedType");
  assert.equal(unifiedType, "domain-onboarding.onboarding:11", "unifiedType 保持不变");
  const unifiedFlow = pageConstant(source, "unifiedFlow");
  assert.ok(unifiedFlow, "web.mjs 必须定义 const unifiedFlow（build.py check_page_entry 口径）");
  assert.equal(
    unifiedFlow,
    V22_REF,
    `web.mjs unifiedFlow 必须指向 ${V22_REF}（与 defaults.workflow_ref 联动，check_page_entry 要求相等）`,
  );
});

test("released-workflows.json 实体清单追加 :22 且保留 :20/:21", () => {
  const released = loadJson(
    "scripts/check/released-workflows.json",
    "已发布工作流清单必须存在",
  );
  const list =
    released.packages?.["domain-onboarding"]?.["entity type domain-onboarding.onboarding:11"];
  assert.ok(Array.isArray(list), "domain-onboarding 包的 onboarding:11 实体清单必须是数组");
  for (const ref of ["domain-onboarding.onboarding:20", "domain-onboarding.onboarding:21", V22_REF]) {
    assert.ok(
      list.includes(ref),
      `released-workflows.json 的 onboarding:11 清单必须包含 ${ref}（与实体类型声明互为闭包）`,
    );
  }
});

test("manifest.json 登记 v22/spec v4/standard v28 三个新文件", () => {
  const manifest = loadJson(
    "plugins/domain-onboarding/catalog/manifest.json",
    "catalog manifest 必须存在",
  );
  const types = manifest.types ?? {};
  assert.ok(
    (types.workflow ?? []).includes("workflow/onboarding-v22.json"),
    "manifest types.workflow 必须登记 workflow/onboarding-v22.json",
  );
  assert.ok(
    (types.spec ?? []).includes("spec/spec.onboarding_definition-v4.json"),
    "manifest types.spec 必须登记 spec/spec.onboarding_definition-v4.json",
  );
  assert.ok(
    (types.standard ?? []).includes("standard/standard-v28.json"),
    "manifest types.standard 必须登记 standard/standard-v28.json",
  );
  for (const old of [
    "workflow/onboarding-v21.json",
    "spec/spec.onboarding_definition-v3.json",
    "standard/standard-v27.json",
  ]) {
    assert.ok(
      (types.workflow ?? []).includes(old) ||
        (types.spec ?? []).includes(old) ||
        (types.standard ?? []).includes(old),
      `旧修订 ${old} 必须保留在 manifest 登记中`,
    );
  }
});

test("usage-index.json 已刷新（spec:4 由 v22 definition 引用）", () => {
  const index = loadJson(
    "plugins/domain-onboarding/catalog/usage-index.json",
    "引用索引必须存在",
  );
  const refs = index.references ?? {};
  const locations = refs[SPEC4_REF];
  assert.ok(
    Array.isArray(locations),
    `usage-index.json 必须包含 ${SPEC4_REF} 的引用条目（应运行 configuration_usage.py --write 刷新）`,
  );
  const fromV22Definition = locations.some(
    (loc) =>
      loc &&
      loc.reference === V22_REF &&
      loc.kind === "step_spec" &&
      loc.step?.key === "definition",
  );
  assert.ok(
    fromV22Definition,
    `usage-index 中 ${SPEC4_REF} 的引用必须来自 ${V22_REF} 的 definition 步骤 spec_refs`,
  );
});

// ---- B. onboarding-v22 签署稿 lint 契约内容（Task AC-C-2 / AC-C-1；PRD AC-9.3、AC-2）----

test("onboarding-v22.json 存在、revision=22 且 definition.spec_refs → spec:4", () => {
  const v22 = loadJson(
    "plugins/domain-onboarding/catalog/workflow/onboarding-v22.json",
    "新工作流修订 onboarding-v22 必须存在",
  );
  assert.equal(v22.type, "workflow");
  assert.equal(v22.identity, "domain-onboarding.onboarding");
  assert.equal(v22.revision, 22, "工作流新修订号必须为 22");
  const definition = (v22.data?.steps ?? []).find((step) => step.key === "definition");
  assert.ok(definition, "onboarding-v22 必须包含 definition（H1 签署稿）步骤");
  assert.deepEqual(
    definition.spec_refs,
    [SPEC4_REF],
    `definition 步骤 spec_refs 必须为 [${SPEC4_REF}]`,
  );
});

test("definition.task_instructions 写明签署稿 lint 契约要点", () => {
  const v22 = loadJson(
    "plugins/domain-onboarding/catalog/workflow/onboarding-v22.json",
    "新工作流修订 onboarding-v22 必须存在",
  );
  const definition = (v22.data?.steps ?? []).find((step) => step.key === "definition");
  assert.ok(definition, "onboarding-v22 必须包含 definition 步骤");
  const instructions = squash(String(definition.task_instructions ?? ""));
  assert.ok(instructions.length > 0, "definition.task_instructions 不得为空");

  // 契约指纹：任务冻结说明要求写明的要点。规范化空白后逐项核对。
  const points = [
    ["$reviewed_draft", "显式引用的准确键名"],
    ["布尔", "简写取值为布尔 true"],
    ["简写", "可选简写机制"],
    ["完整全文", "完整全文形态"],
    ["照常", "完整全文不带标记照常校验"],
    ["coverage", "准许追加字段 coverage"],
    ["resolutions", "准许追加字段 resolutions"],
    ["complete", "准许追加字段 complete"],
    ["open", "准许追加字段 open"],
    ["同传", "简写不与原文同传"],
    ["展开", "展开后按原规则检查"],
    ["edits", "edits 局部修改形态"],
    ["text_edit", "text_edit 局部修改形态"],
  ];
  for (const [token, what] of points) {
    assert.ok(
      instructions.includes(squash(token)),
      `definition.task_instructions 必须写明签署稿 lint 契约要点：${what}（${token}）`,
    );
  }
  assert.ok(
    /不要求|无需|不必|不强制/.test(instructions),
    "definition.task_instructions 必须写明 edits/text_edit 不要求携带 $reviewed_draft 标记",
  );
});

test("required_skill_refs 与 delivery_ref 保持 :10/:7 不变", () => {
  const v22 = loadJson(
    "plugins/domain-onboarding/catalog/workflow/onboarding-v22.json",
    "新工作流修订 onboarding-v22 必须存在",
  );
  const definition = (v22.data?.steps ?? []).find((step) => step.key === "definition");
  assert.ok(definition, "onboarding-v22 必须包含 definition 步骤");
  assert.deepEqual(
    definition.required_skill_refs,
    [SKILL10_REF],
    `required_skill_refs 必须保持 [${SKILL10_REF}]（不动 skill.analyst:10）`,
  );
  assert.deepEqual(
    definition.outputs,
    { result: { delivery_ref: DT7_REF } },
    `definition 输出 delivery_ref 必须保持 ${DT7_REF}（与原 6 次被拒调用同型）`,
  );
});

test("v22 相对 v21 仅 definition.task_instructions 与 spec_refs 变化", () => {
  const v21 = loadJson(
    "plugins/domain-onboarding/catalog/workflow/onboarding-v21.json",
    "旧修订 onboarding-v21 必须存在",
  );
  const v22 = loadJson(
    "plugins/domain-onboarding/catalog/workflow/onboarding-v22.json",
    "新工作流修订 onboarding-v22 必须存在",
  );
  assert.equal((v21.data?.steps ?? []).length, (v22.data?.steps ?? []).length, "步骤数量不变");
  const stepsA = v21.data.steps;
  const stepsB = v22.data.steps;
  for (let i = 0; i < stepsA.length; i += 1) {
    const a = stepsA[i];
    const b = stepsB[i];
    assert.equal(b.key, a.key, `第 ${i} 步 key 不变`);
    if (a.key !== "definition") {
      assert.deepEqual(b, a, `步骤 ${a.key} 必须与 v21 逐字一致`);
    } else {
      const strippedA = clone(a);
      const strippedB = clone(b);
      for (const obj of [strippedA, strippedB]) {
        delete obj.task_instructions;
        delete obj.spec_refs;
      }
      assert.deepEqual(
        strippedB,
        strippedA,
        "definition 步骤除 task_instructions 与 spec_refs 外必须与 v21 逐字一致",
      );
    }
  }
  const topA = clone(v21);
  const topB = clone(v22);
  for (const obj of [topA, topB]) {
    delete obj.revision;
    delete obj.data;
  }
  assert.deepEqual(topB, topA, "顶层字段（type/identity/scope/name 等）必须与 v21 一致");
  const dataA = clone(v21.data);
  const dataB = clone(v22.data);
  delete dataA.steps;
  delete dataB.steps;
  assert.deepEqual(dataB, dataA, "data 中除 steps 外的字段必须与 v21 逐字一致");
});

// ---- C. spec.onboarding_definition v4 与 v3 的 checks 逐字一致（Task AC-C-2；PRD AC-9.4）----

test("spec.onboarding_definition-v4 存在且 checks 与 v3 逐字一致", () => {
  const v3 = loadJson(
    "plugins/domain-onboarding/catalog/spec/spec.onboarding_definition-v3.json",
    "旧修订 spec v3 必须存在",
  );
  const v4 = loadJson(
    "plugins/domain-onboarding/catalog/spec/spec.onboarding_definition-v4.json",
    "新修订 spec v4 必须存在并被 v22 spec_refs 引用",
  );
  assert.equal(v4.type, "spec");
  assert.equal(v4.identity, "domain-onboarding.spec.onboarding_definition");
  assert.equal(v4.revision, 4, "spec 新修订号必须为 4");
  assert.deepEqual(
    v4.data?.checks,
    v3.data?.checks,
    "spec v4 的 checks 数组必须与 v3 逐字一致（lint 检查集零变化）",
  );
});

test("spec v4 仅 data.body 增补「签署稿 lint 用法」小节，其余与 v3 一致", () => {
  const v3 = loadJson(
    "plugins/domain-onboarding/catalog/spec/spec.onboarding_definition-v3.json",
    "旧修订 spec v3 必须存在",
  );
  const v4 = loadJson(
    "plugins/domain-onboarding/catalog/spec/spec.onboarding_definition-v4.json",
    "新修订 spec v4 必须存在",
  );
  const body3 = v3.data?.body;
  const body4 = v4.data?.body;
  assert.equal(typeof body4, "string", "spec v4 data.body 必须是字符串");
  assert.ok(
    body4.includes(body3),
    "spec v4 的 body 必须逐字保留 v3 原文（仅允许增补小节）",
  );
  assert.ok(
    body4.includes("签署稿 lint 用法"),
    "spec v4 body 必须增补「签署稿 lint 用法」小节",
  );
  assert.notEqual(body4, body3, "spec v4 body 必须相对 v3 有增补");
  const a = clone(v3);
  const b = clone(v4);
  for (const obj of [a, b]) {
    delete obj.revision;
    if (obj.data) delete obj.data.body;
  }
  assert.deepEqual(b, a, "spec v4 除修订号与 data.body 外必须与 v3 逐字一致");
});

// ---- D. 旧修订逐字未动且可读（Task AC-C-3；PRD AC-7 / AC-9.5）----
// 守护用例：基线与 Green 均应通过；若实现改动了旧修订文件则失败。

test("旧修订 v21/spec v3/standard-v27 逐字未动且可读", () => {
  for (const { file, sha256: frozen } of FROZEN_OLD_REVISIONS) {
    const text = readText(file, "旧修订必须保留可读");
    const actual = sha256(text);
    assert.equal(
      actual,
      frozen,
      `${file} 必须与冻结基线 955e93f5a384c6055b2c479d5885566f9efc546c 逐字节一致（旧修订保持可读、未被改动）`,
    );
    loadJson(file, "旧修订必须可解析");
  }
});
