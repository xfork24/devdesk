// 项目回归套件（Task 38f4ba2e-ff8b-555b-99e9-822a08063e9e / activate-trial-evidence）
// 与冻结独立测试 tests/.devdesk/38f4ba2e-…/catalog-activation.test.mjs 的 T1–T12 断言口径一致：
// 断言已登记的试装证据契约（onboarding:27 / standard:33 / trial_acceptance:6 / tester:10 /
// coordinator:31）在实际启用入口上生效——成对启动、实体启动键、页面入口、默认 tester 与主管
// 规划链、主管目录登记与审计例外清理，并保护旧修订、既有冻结实例不被追溯改写。
// 仅使用 node 内置模块与仓库相对路径（自本文件目录解析），无网络、无环境变量、无子进程依赖。
import { readFileSync, readdirSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

const ROOT = new URL("../../../../../", import.meta.url); // 仓库根 /work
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
const refOf = (record) => `${record.identity}:${record.revision}`;
const splitRef = (reference) => {
  const at = reference.lastIndexOf(":");
  return [reference.slice(0, at), Number(reference.slice(at + 1))];
};

// 目录记录与最新修订（manifest 驱动，与 check-defaults / catalog-audit 同一口径）
const CATALOG = "plugins/domain-onboarding/catalog/";
const MANIFEST = readJson(CATALOG + "manifest.json");
const REGISTERED = new Map(); // 仓库相对路径 -> 目录类型
const RECORDS = {}; // identity:revision -> 记录
for (const [type, files] of Object.entries(MANIFEST.types)) {
  if (!Array.isArray(files)) continue;
  for (const rel of files) {
    REGISTERED.set(CATALOG + rel, type);
    const record = readJson(CATALOG + rel);
    RECORDS[refOf(record)] = record;
  }
}
const LATEST = {}; // identity -> 最新记录
for (const record of Object.values(RECORDS)) {
  const current = LATEST[record.identity];
  if (!current || record.revision > current.revision) LATEST[record.identity] = record;
}
const latestRef = (identity) => {
  assert.ok(LATEST[identity], `目录里必须存在 ${identity}`);
  return refOf(LATEST[identity]);
};

const DEFAULTS = readJson(CATALOG + MANIFEST.defaults);
const BINDINGS = DEFAULTS.role_agent_bindings;
const ENTITY_TYPES = readJson("plugins/domain-onboarding/configurations/entity-types/model.json");
const ENTITY = ENTITY_TYPES["domain-onboarding.onboarding:11"];
const LIFECYCLE = readJson("plugins/domain-onboarding/services/lifecycle/service.json");
const RELEASED = readJson("scripts/check/released-workflows.json");
const COVERAGE = readJson("scripts/check/role-coverage.json").roles;
const EXCEPTIONS = readJson("scripts/check/catalog-audit-exceptions.json").exceptions;
const WEB = read("plugins/domain-onboarding/web.mjs");

const WF26 = "domain-onboarding.onboarding:26";
const WF27 = "domain-onboarding.onboarding:27";
const STD33 = "domain-onboarding.standard:33";
const SKILL_COORD31 = "domain-onboarding.skill.coordinator:31";
const SPEC_TRIAL6 = "domain-onboarding.spec.trial_acceptance:6";
const DT_TRIAL6 = "domain-onboarding.trial_acceptance:6";
const WF25 = "domain-onboarding.onboarding:25";
const STD32 = "domain-onboarding.standard:32";
const STD31 = "domain-onboarding.standard:31";
const TESTER_ROLE = "domain-onboarding.role.tester:1";
const TESTER_AGENT_ID = "domain-onboarding.agent.role.tester.zcode-glm-5-3-flash";
const COORD_ROLE = "domain-onboarding.plan.coordinator:1";
const COORD_AGENT_ID = "domain-onboarding.agent.plan.coordinator.pi-glm-5-3-flash";
const SKILL_TESTER10 = "domain-onboarding.skill.tester:10";
const SKILL_COORD30 = "domain-onboarding.skill.coordinator:30";
const SKILL_COORD29 = "domain-onboarding.skill.coordinator:29";
const SPEC_TRIAL5 = "domain-onboarding.spec.trial_acceptance:5";
const SPEC_TRIAL4 = "domain-onboarding.spec.trial_acceptance:4";
const DT_TRIAL5 = "domain-onboarding.trial_acceptance:5";
const DT_TRIAL4 = "domain-onboarding.trial_acceptance:4";
const FIRST_REVIEW4 = "domain-onboarding.first_review:4";
const CAP_COORD_PREFIX = "domain-onboarding.cap.plan.coordinator";
const CAP_COORD_AGENT_PREFIX = "domain-onboarding.agent.plan.coordinator";

const capabilityOfAgent = (agentRef) => {
  const agent = RECORDS[agentRef];
  assert.ok(agent, `目录里必须存在智能体 ${agentRef}`);
  const capability = RECORDS[agent.capability_ref];
  assert.ok(capability, `智能体 ${agentRef} 的能力 ${agent.capability_ref} 必须在目录里可解析`);
  return capability;
};

/** web.mjs 顶层字符串常量（build.py check_page_entry 的读取口径）。 */
const webConstant = (name) => WEB.match(new RegExp(`^const ${name} = "([^"]+)";`, "m"))?.[1] ?? null;

/** 新工作只从这些工作流启动：defaults.workflow_ref 加每个服务操作的 fixed.workflow_ref。 */
function startedWorkflowRefs() {
  const started = new Set([DEFAULTS.workflow_ref]);
  const services = readdirSync(new URL("plugins/domain-onboarding/services/", ROOT)).sort();
  for (const name of services) {
    let service;
    try {
      service = readJson(`plugins/domain-onboarding/services/${name}/service.json`);
    } catch {
      continue; // 目录里可能有非服务文件夹
    }
    for (const operation of Object.values(service.operations ?? {})) {
      const fixed = operation.fixed ?? {};
      if (fixed.workflow_ref) started.add(fixed.workflow_ref);
    }
  }
  return [...started].sort();
}

/** 工作流数据里每个带执行器的步骤（含嵌套），顺序与工作流声明一致。 */
function workflowSteps(value, out = []) {
  if (Array.isArray(value)) {
    for (const child of value) workflowSteps(child, out);
  } else if (value && typeof value === "object") {
    if ("key" in value && value.executor && typeof value.executor === "object") out.push(value);
    for (const child of Object.values(value)) workflowSteps(child, out);
  }
  return out;
}

/**
 * build.py check_package_contracts 的启动自洽契约（node 复刻）：
 * 新工作只从 defaults 与服务 fixed 引用的工作流启动；一个智能体只携带每项技能的一个修订，
 * 因此默认岗位绑定必须满足启动工作流全部 agent 步骤的 required_skill_refs。
 */
function missingSkillsForStartedWorkflows() {
  const problems = [];
  for (const wfRef of startedWorkflowRefs()) {
    const workflow = RECORDS[wfRef];
    assert.ok(workflow, `启动工作流 ${wfRef} 必须已在目录登记`);
    for (const step of workflowSteps(workflow.data.steps)) {
      const executor = step.executor;
      if (executor.type !== "agent") continue;
      const agentRef = BINDINGS[executor.role_ref];
      assert.ok(agentRef, `步骤 ${wfRef}/${step.key} 的岗位 ${executor.role_ref} 必须有默认绑定`);
      const capability = capabilityOfAgent(agentRef);
      const missing = (step.required_skill_refs ?? []).filter((skill) => !capability.skills?.includes(skill));
      if (missing.length) problems.push(`${wfRef}/${step.key}: ${agentRef} 缺少技能 ${missing.join("、")}`);
    }
  }
  return problems;
}

/** 两处启动引用成对一致：defaults 与 lifecycle launch.fixed 的 workflow/standard 引用逐一相等。 */
function launchAgreement(defaults = DEFAULTS, fixed = LIFECYCLE.operations.launch.fixed) {
  const problems = [];
  if (fixed.workflow_ref !== defaults.workflow_ref) {
    problems.push(`lifecycle launch.fixed.workflow_ref=${fixed.workflow_ref} 与 defaults.workflow_ref=${defaults.workflow_ref} 不成对`);
  }
  if (fixed.standard_ref !== defaults.standard_ref) {
    problems.push(`lifecycle launch.fixed.standard_ref=${fixed.standard_ref} 与 defaults.standard_ref=${defaults.standard_ref} 不成对`);
  }
  return problems;
}

/** 模型准入根检查（model_entry.rs 契约的 node 复刻）：Standard 必须把启动工作流声明为根。 */
function rootCheck(workflowRef, standardRef, records = RECORDS) {
  const standard = records[standardRef];
  if (!standard) return `缺少 Standard 定义 ${standardRef}`;
  const roots = standard.root_workflow_refs ?? [];
  if (!roots.includes(workflowRef)) return `Standard ${standardRef} 未声明根工作流 ${workflowRef}`;
  return null;
}

/** 技能正文里第一个可解析计划骨架中的指定节点（主管骨架按节点 key 取）。 */
function skeletonNode(skillRef, key) {
  const body = RECORDS[skillRef]?.data?.body ?? "";
  for (const match of body.matchAll(/```json\n(.*?)\n```/gs)) {
    let plan;
    try {
      plan = JSON.parse(match[1]);
    } catch {
      continue;
    }
    if (plan && Array.isArray(plan.nodes)) {
      const node = plan.nodes.find((candidate) => candidate?.key === key);
      if (node) return node;
    }
  }
  return null;
}

test("B1 AC-13 成对启动：defaults 与 lifecycle launch.fixed 同时引用 :27/:33，:33 声明根工作流 :27", () => {
  assert.equal(DEFAULTS.workflow_ref, WF27, "defaults.workflow_ref 必须指向已登记的 onboarding:27");
  assert.equal(DEFAULTS.standard_ref, STD33, "defaults.standard_ref 必须指向已登记的 standard:33");
  assert.deepEqual(launchAgreement(), [], "defaults 与 lifecycle launch.fixed 必须两处成对一致");
  const standard = RECORDS[STD33];
  assert.ok(standard, "standard:33 必须已在目录登记");
  assert.ok(
    (standard.root_workflow_refs ?? []).includes(WF27),
    "standard:33 必须把 onboarding:27 声明为根工作流（模型准入根检查依据）",
  );
  assert.equal(standard.default_workflow_ref, WF27, "standard:33 的默认工作流必须是 onboarding:27");
});

test("B2 AC-13 实体 onboarding:11 以 input=request 启动 :27，历史键保留，released-workflows 只追加", () => {
  const keys = ENTITY?.workflows ?? {};
  assert.deepEqual(
    keys[WF27],
    { input: "request", outputs: {} },
    "实体必须绑定 :27 的启动键（沿用 input=request、outputs={}）",
  );
  for (let revision = 20; revision <= 26; revision++) {
    const key = `domain-onboarding.onboarding:${revision}`;
    assert.deepEqual(keys[key], { input: "request", outputs: {} }, `历史启动键 ${key} 必须原样保留`);
  }
  const released = RELEASED.packages["domain-onboarding"]["entity type domain-onboarding.onboarding:11"];
  assert.deepEqual(
    released,
    Array.from({ length: 8 }, (_, index) => `domain-onboarding.onboarding:${20 + index}`),
    "released-workflows 必须完整保留 :20–:27（只追加，不删改）",
  );
});

test("B3 AC-13 页面入口可解析：unifiedType 已声明、实体绑定 unifiedFlow、unifiedFlow 即默认工作流", () => {
  const unifiedType = webConstant("unifiedType");
  const unifiedFlow = webConstant("unifiedFlow");
  assert.equal(unifiedType, "domain-onboarding.onboarding:11", "页面 unifiedType 必须是事项实体类型");
  assert.equal(unifiedFlow, WF27, "页面 unifiedFlow 必须指向 onboarding:27");
  assert.ok(ENTITY_TYPES[unifiedType], "unifiedType 必须是已声明的实体类型（build.py 页面入口契约）");
  assert.ok((ENTITY?.workflows ?? {})[unifiedFlow], `实体类型 ${unifiedType} 必须绑定页面要启动的 ${unifiedFlow}`);
  assert.equal(unifiedFlow, DEFAULTS.workflow_ref, "unifiedFlow 必须就是 defaults.workflow_ref（页面按默认工作流创建事项）");
});

test("B4 AC-8/AC-13 默认 tester 采用新链：沿用默认启动组合家族并切换到最新修订，能力携带 tester:10 与 spec.trial_acceptance:6", () => {
  const bound = BINDINGS[TESTER_ROLE];
  assert.ok(bound, "defaults 必须绑定 role.tester 的默认智能体");
  assert.equal(splitRef(bound)[0], TESTER_AGENT_ID, "默认 tester 必须沿用既有默认启动组合的智能体家族（只切换修订，不改 Harness）");
  assert.equal(
    bound,
    latestRef(TESTER_AGENT_ID),
    `默认 tester 必须切换到 ${TESTER_AGENT_ID} 的最新修订（当前绑定 ${bound}，旧链能力携带 tester:9/spec:4，不再服务默认工作流）`,
  );
  const capability = capabilityOfAgent(bound);
  assert.ok(
    capability.skills.includes(SKILL_TESTER10),
    `默认 tester 能力必须携带 ${SKILL_TESTER10}（onboarding:26 的 acceptance/handover 步要求）`,
  );
  assert.ok(capability.spec_refs.includes(SPEC_TRIAL6), `默认 tester 能力必须携带 ${SPEC_TRIAL6}（试装意见新契约）`);
  assert.ok(capability.spec_refs.includes("domain-onboarding.spec.first_review:4"), "首单交接规范 first_review:4 保留");
});

test("B5 AC-8/AC-13 默认主管采用新链：绑定最新智能体，能力携带 coordinator:31，其骨架 acceptance 交付 trial_acceptance:6", () => {
  const bound = BINDINGS[COORD_ROLE];
  assert.ok(bound, "defaults 必须绑定 plan.coordinator 的默认智能体");
  assert.equal(splitRef(bound)[0], COORD_AGENT_ID, "默认主管必须沿用既有默认启动组合的智能体家族（只切换修订）");
  assert.equal(
    bound,
    latestRef(COORD_AGENT_ID),
    `默认主管必须切换到 ${COORD_AGENT_ID} 的最新修订（当前绑定 ${bound}，旧链骨架的 acceptance 仍交付 trial_acceptance:4）`,
  );
  const capability = capabilityOfAgent(bound);
  assert.ok(capability.skills.includes(SKILL_COORD31), `默认主管能力必须携带 ${SKILL_COORD31}`);
  const acceptance = skeletonNode(SKILL_COORD31, "acceptance");
  assert.ok(acceptance, "coordinator:31 骨架必须包含 acceptance 节点");
  assert.equal(
    acceptance.delivery_ref,
    DT_TRIAL6,
    "主管规划骨架的 acceptance 必须交付 trial_acceptance:6（主管规划入口使用试装意见 :6）",
  );
  const handover = skeletonNode(SKILL_COORD31, "handover");
  assert.ok(handover, "coordinator:31 骨架必须包含 handover 节点");
  assert.equal(handover.delivery_ref, FIRST_REVIEW4, "骨架 handover 仍交付 first_review:4");
});

test("B6 AC-13 启动自洽：默认岗位绑定必须满足全部启动工作流 agent 步骤的技能要求（build.py 打包契约）", () => {
  assert.deepEqual(
    missingSkillsForStartedWorkflows(),
    [],
    "默认岗位绑定必须满足全部启动工作流的 required_skill_refs；默认 tester 链缺 tester:10 时 onboarding:27 无法按默认组合打包/启动",
  );
});

test("B7 AC-13 主管目录登记：role-coverage 的 plan.coordinator 采用 skill.coordinator:31", () => {
  const rule = COVERAGE["domain-onboarding.plan.coordinator"];
  assert.ok(rule, "role-coverage.json 必须登记 plan.coordinator 岗位");
  const coordinatorSkills = (rule.skills ?? []).filter((skill) => skill.startsWith("domain-onboarding.skill.coordinator:"));
  assert.ok(
    coordinatorSkills.includes(SKILL_COORD31),
    `主管目录登记必须采用 ${SKILL_COORD31}（当前登记 ${coordinatorSkills.join("、") || "无"}）`,
  );
  assert.equal(coordinatorSkills.length, 1, "主管目录只登记一个 coordinator 技能修订");
});

test("B8 AC-13/AC-15 审计例外清理：默认链切换后，第一项登记的沿用例外必须移除（无对应的例外本身是问题）", () => {
  const stale = EXCEPTIONS.filter(
    (exception) =>
      (exception.rule === "outdated-binding" && (exception.subject === COORD_ROLE || exception.subject === TESTER_ROLE)) ||
      (exception.rule === "outdated-text" && /^domain-onboarding\.skill\.coordinator:29( |$|\*)/.test(exception.subject)),
  );
  assert.deepEqual(
    stale,
    [],
    `默认链切换后这些例外不再对应任何发现，必须从 catalog-audit-exceptions.json 移除：${stale.map((e) => `${e.rule} ${e.subject}`).join("；")}`,
  );
});

test("B9 AC-13 33 组主管覆盖：最新 coordinator 能力全部恰好携带 coordinator:31，智能体全部解析到该能力", () => {
  const capIdentities = Object.keys(LATEST).filter((identity) => identity.startsWith(CAP_COORD_PREFIX));
  assert.equal(capIdentities.length, 33, "主管能力家族必须覆盖 33 组（含新增的 codex-gpt-6-2-sol-high 家族）");
  for (const identity of capIdentities) {
    const capability = LATEST[identity];
    assert.deepEqual(capability.skills, [SKILL_COORD31], `${identity} 最新能力必须恰好携带 ${SKILL_COORD31}`);
    const carriedIds = capability.skills.map((skill) => splitRef(skill)[0]);
    assert.equal(new Set(carriedIds).size, carriedIds.length, `${identity} 不得同时携带同一技能的多个修订`);
  }
  let agents = 0;
  for (const [identity, agent] of Object.entries(LATEST)) {
    if (!identity.startsWith(CAP_COORD_AGENT_PREFIX)) continue;
    agents++;
    const capability = RECORDS[agent.capability_ref];
    assert.ok(capability, `${identity} 的能力引用必须可解析`);
    assert.ok(capability.skills.includes(SKILL_COORD31), `${identity} 解析到的能力必须携带 ${SKILL_COORD31}（可选覆盖候选与默认链同契约）`);
  }
  assert.equal(agents, 33, "主管智能体家族必须覆盖 33 组（含新增的 codex-gpt-6-2-sol-high 家族）");
});

test("B10 AC-13 模型准入根检查契约：当前 :27/:33 通过；:26 配旧 Standard :31（唯一根 :25）被拒收", () => {
  assert.equal(rootCheck(DEFAULTS.workflow_ref, DEFAULTS.standard_ref), null, "当前默认组合必须通过根检查");
  const standard31 = RECORDS[STD31];
  assert.ok(standard31, "standard:31 必须保留可读（错配夹具依据）");
  assert.deepEqual(
    standard31.root_workflow_refs,
    [WF25],
    "standard-v31 的唯一根必须是 onboarding:25（错配夹具以此为准）",
  );
  const mismatch = rootCheck(WF26, STD31);
  assert.ok(mismatch, ":26 配 :31 的错配组合必须被根检查拒收");
  assert.ok(mismatch.includes("未声明根工作流"), `拒收信息必须说明根工作流未声明：${mismatch}`);
});

test("B11 AC-13 成对断言有牙：仅回退 lifecycle 任一引用的夹具必须被判不成对", () => {
  const revertStandard = structuredClone(LIFECYCLE);
  revertStandard.operations.launch.fixed.standard_ref = STD31;
  assert.ok(
    launchAgreement(DEFAULTS, revertStandard.operations.launch.fixed).length > 0,
    "仅把 launch.fixed.standard_ref 回退到 :31 的夹具必须被成对断言识别",
  );
  const revertWorkflow = structuredClone(LIFECYCLE);
  revertWorkflow.operations.launch.fixed.workflow_ref = WF25;
  assert.ok(
    launchAgreement(DEFAULTS, revertWorkflow.operations.launch.fixed).length > 0,
    "仅把 launch.fixed.workflow_ref 回退到 :25 的夹具必须被成对断言识别",
  );
});

test("B12 AC-13/AC-15 旧修订与既有冻结实例不受追溯改写：历史修订在案可读、旧链内容原样、v4 契约无 defer 要求", () => {
  const legacy = [
    "workflow/onboarding-v20.json",
    "workflow/onboarding-v21.json",
    "workflow/onboarding-v22.json",
    "workflow/onboarding-v23.json",
    "workflow/onboarding-v24.json",
    "workflow/onboarding-v25.json",
    "standard/standard-v27.json",
    "standard/standard-v28.json",
    "standard/standard-v29.json",
    "standard/standard-v30.json",
    "standard/standard-v31.json",
    "delivery_type/trial_acceptance-v3.json",
    "delivery_type/trial_acceptance-v4.json",
    "spec/spec.trial_acceptance-v3.json",
    "spec/spec.trial_acceptance-v4.json",
    "skill/skill.tester-v7.json",
    "skill/skill.tester-v8.json",
    "skill/skill.tester-v9.json",
    "skill/skill.coordinator-v25.json",
    "skill/skill.coordinator-v26.json",
    "skill/skill.coordinator-v27.json",
    "skill/skill.coordinator-v28.json",
    "skill/skill.coordinator-v29.json",
    "capability/cap.plan.coordinator.pi-glm-5-3-flash-v26.json",
    "capability/cap.role.tester.zcode-glm-5-3-flash-v11.json",
    "agent/agent.role.tester.zcode-glm-5-3-flash-v11.json",
    "agent/agent.plan.coordinator.pi-glm-5-3-flash-v26.json",
  ];
  for (const rel of legacy) {
    assert.ok(exists(CATALOG + rel), `旧修订必须保留可读：${CATALOG}${rel}`);
    assert.ok(REGISTERED.has(CATALOG + rel), `旧修订必须保留 manifest 登记：${CATALOG}${rel}`);
    assert.doesNotThrow(() => readJson(CATALOG + rel), `旧修订必须可解析：${CATALOG}${rel}`);
  }
  // 旧默认链内容未被改写：冻结实例与 onboarding:25 的启动组合语义不变。
  assert.deepEqual(
    capabilityOfAgent("domain-onboarding.agent.plan.coordinator.pi-glm-5-3-flash:26").skills,
    [SKILL_COORD29],
    "旧默认主管能力（:26）必须原样携带 coordinator:29",
  );
  const oldTesterCapability = capabilityOfAgent("domain-onboarding.agent.role.tester.zcode-glm-5-3-flash:11");
  assert.deepEqual(oldTesterCapability.skills, ["domain-onboarding.skill.tester:9"], "旧默认 tester 能力（:11）必须原样携带 tester:9");
  assert.deepEqual(
    oldTesterCapability.spec_refs,
    [SPEC_TRIAL4, "domain-onboarding.spec.first_review:4"],
    "旧默认 tester 能力（:11）的 Spec 引用必须原样保留",
  );
  assert.equal(skeletonNode(SKILL_COORD29, "acceptance")?.delivery_ref, DT_TRIAL4, "旧主管骨架（coordinator:29）的 acceptance 必须原样交付 :4");
  // v4 交付类型无 defer 结构：既有冻结实例的契约行为不变。
  const dt4 = readJson(CATALOG + "delivery_type/trial_acceptance-v4.json");
  const items4 = dt4.data.content_schema.properties.opinions.items;
  assert.equal(items4.properties.defer, undefined, "v4 的 opinions 条目不得出现 defer 要求（既有冻结实例不受影响）");
  assert.ok(
    !(items4.allOf ?? []).some((condition) => condition.if?.properties?.verdict?.const === "not_reviewed"),
    "v4 不得对 not_reviewed 强制 defer",
  );
});
