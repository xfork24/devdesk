// 独立行为测试（Task cee6bba1-2873-5030-8e36-1c87ad11d377 / activate-repaired-trial-acceptance）
// Red 起点：workspace.version = e2c8acf7dcbe95f8ace279d726abfa53f4fb6cde（「准备 Task 基线」封存；
// 已包含前驱 repair-trial-evidence-validation 合入的判定器修正与既有 :26/:32/:5/:10/:30 启用链）。
//
// 本文件封存本 Task 的核心可观察行为——修正后的验收契约在实际入口启用（AC-1/AC-8/AC-13/AC-15/AC-16）：
//   - spec.trial_acceptance:6 收紧宽泛延期口径（:5 checks 的「看不到的事项写 not_reviewed」是同因成员），
//     正文保留三种结论、defer 结构要求与按责任岗的 failed 退回路径；
//   - trial_acceptance:6 交付类型机器门禁：not_reviewed 条件要求 defer{reason, first_order_check}；
//   - onboarding:27 的 acceptance 步绑定 spec:6 / delivery:6 / skill.tester:10，handover 保持 first_review:4，
//     其余步骤不为无关任务增加版本试验；
//   - standard:33 / defaults / lifecycle launch.fixed（显式启动键）/ 页面 unifiedFlow / 实体启动键 /
//     released-workflows 成对切换到 :27/:33，历史键与已发布清单只追加不删改；
//   - 默认测试岗能力链解析新契约（携带 tester:10 与 spec:6），默认主管链切换 coordinator:31 且骨架
//     acceptance 交付 trial_acceptance:6；Task creates_files 清单中的级联修订在案并登记 manifest；
//   - usage-index 引用索引登记新修订；启动自洽契约（build.py 打包口径）成立。
// 仅使用 node 内置模块与仓库相对路径（自本文件目录解析），无网络、无环境变量、无子进程依赖。
import { readFileSync, readdirSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

const ROOT = new URL("../../../", import.meta.url); // 仓库根 /work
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
const refOf = (record) => `${record.identity}:${record.revision}`;
const splitRef = (reference) => {
  const at = reference.lastIndexOf(":");
  return [reference.slice(0, at), Number(reference.slice(at + 1))];
};

const MANIFEST = readJson(CATALOG + "manifest.json");
const REGISTERED = new Set(); // manifest 登记的仓库相对路径
const RECORDS = {}; // identity:revision -> 记录
for (const files of Object.values(MANIFEST.types)) {
  if (!Array.isArray(files)) continue;
  for (const rel of files) {
    REGISTERED.add(CATALOG + rel);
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
const capabilityOfAgent = (agentRef) => {
  const agent = RECORDS[agentRef];
  assert.ok(agent, `目录里必须存在智能体 ${agentRef}`);
  const capability = RECORDS[agent.capability_ref];
  assert.ok(capability, `智能体 ${agentRef} 的能力 ${agent.capability_ref} 必须在目录里可解析`);
  return capability;
};

const DEFAULTS = readJson(CATALOG + "defaults.json");
const BINDINGS = DEFAULTS.role_agent_bindings;
const ENTITY_TYPES = readJson("plugins/domain-onboarding/configurations/entity-types/model.json");
const ENTITY = ENTITY_TYPES["domain-onboarding.onboarding:11"];
const LIFECYCLE = readJson("plugins/domain-onboarding/services/lifecycle/service.json");
const RELEASED = readJson("scripts/check/released-workflows.json");
const COVERAGE = readJson("scripts/check/role-coverage.json").roles;
const USAGE = readJson(CATALOG + "usage-index.json");
const WEB = read("plugins/domain-onboarding/web.mjs");

const WF27 = "domain-onboarding.onboarding:27";
const WF26 = "domain-onboarding.onboarding:26";
const STD33 = "domain-onboarding.standard:33";
const SPEC6 = "domain-onboarding.spec.trial_acceptance:6";
const SPEC5 = "domain-onboarding.spec.trial_acceptance:5";
const DT6 = "domain-onboarding.trial_acceptance:6";
const SKILL_TESTER10 = "domain-onboarding.skill.tester:10";
const SKILL_COORD31 = "domain-onboarding.skill.coordinator:31";
const FIRST_REVIEW4_SPEC = "domain-onboarding.spec.first_review:4";
const FIRST_REVIEW4_DT = "domain-onboarding.first_review:4";
const TESTER_ROLE = "domain-onboarding.role.tester:1";
const COORD_ROLE = "domain-onboarding.plan.coordinator:1";
const TESTER_AGENT_ID = "domain-onboarding.agent.role.tester.zcode-glm-5-3-flash";
const COORD_AGENT_ID = "domain-onboarding.agent.plan.coordinator.pi-glm-5-3-flash";

// Task creates_files 清单（冻结）：主管级联修订。
const CASCADE_CAPS = [
  "capability/cap.plan.coordinator-v24.json",
  "capability/cap.plan.coordinator.claude-code-fable-5-2-high-v8.json",
  "capability/cap.plan.coordinator.claude-code-opus-5-6-high-v8.json",
  "capability/cap.plan.coordinator.claude-code-sonnet-5-6-high-v8.json",
  "capability/cap.plan.coordinator.codex-gpt-6-2-sol-high-v9.json",
  "capability/cap.plan.coordinator.dsh-deepseek-flash-v15.json",
  "capability/cap.plan.coordinator.dsh-deepseek-pro-v15.json",
  "capability/cap.plan.coordinator.dsh-glm-5-3-flash-v15.json",
  "capability/cap.plan.coordinator.dsh-glm-5-3-v15.json",
  "capability/cap.plan.coordinator.dsh-minimax-m3-1-flash-v15.json",
  "capability/cap.plan.coordinator.dsh-minimax-m3-v15.json",
  "capability/cap.plan.coordinator.mcode-minimax-m3-1-flash-v15.json",
  "capability/cap.plan.coordinator.mcode-minimax-m3-v15.json",
  "capability/cap.plan.coordinator.mcode-minimax-m4-v8.json",
  "capability/cap.plan.coordinator.opencode-deepseek-flash-v15.json",
  "capability/cap.plan.coordinator.opencode-deepseek-pro-v15.json",
  "capability/cap.plan.coordinator.opencode-glm-5-3-flash-v15.json",
  "capability/cap.plan.coordinator.opencode-glm-5-3-v15.json",
  "capability/cap.plan.coordinator.opencode-glm-5-4-v8.json",
  "capability/cap.plan.coordinator.opencode-minimax-m3-1-flash-v15.json",
  "capability/cap.plan.coordinator.opencode-minimax-m3-v15.json",
  "capability/cap.plan.coordinator.opencode-minimax-m4-v8.json",
  "capability/cap.plan.coordinator.pi-deepseek-flash-v15.json",
  "capability/cap.plan.coordinator.pi-deepseek-pro-v15.json",
  "capability/cap.plan.coordinator.pi-glm-5-3-flash-v28.json",
  "capability/cap.plan.coordinator.pi-glm-5-3-v15.json",
  "capability/cap.plan.coordinator.pi-minimax-m3-1-flash-v15.json",
  "capability/cap.plan.coordinator.pi-minimax-m3-v15.json",
  "capability/cap.plan.coordinator.pi-v15.json",
  "capability/cap.plan.coordinator.zcode-glm-5-3-flash-v15.json",
  "capability/cap.plan.coordinator.zcode-glm-5-3-v15.json",
  "capability/cap.plan.coordinator.zcode-glm-5-4-v8.json",
];
const CASCADE_AGENTS = [
  "agent/agent.plan.coordinator.claude-code-fable-5-2-high-v8.json",
  "agent/agent.plan.coordinator.claude-code-opus-5-6-high-v8.json",
  "agent/agent.plan.coordinator.claude-code-sonnet-5-6-high-v8.json",
  "agent/agent.plan.coordinator.codex-gpt-6-2-sol-high-v9.json",
  "agent/agent.plan.coordinator.dsh-deepseek-flash-v15.json",
  "agent/agent.plan.coordinator.dsh-deepseek-pro-v15.json",
  "agent/agent.plan.coordinator.dsh-glm-5-3-flash-v15.json",
  "agent/agent.plan.coordinator.dsh-glm-5-3-v15.json",
  "agent/agent.plan.coordinator.dsh-minimax-m3-1-flash-v15.json",
  "agent/agent.plan.coordinator.dsh-minimax-m3-v15.json",
  "agent/agent.plan.coordinator.mcode-minimax-m3-1-flash-v15.json",
  "agent/agent.plan.coordinator.mcode-minimax-m3-v15.json",
  "agent/agent.plan.coordinator.mcode-minimax-m4-v8.json",
  "agent/agent.plan.coordinator.opencode-deepseek-flash-v15.json",
  "agent/agent.plan.coordinator.opencode-deepseek-pro-v15.json",
  "agent/agent.plan.coordinator.opencode-glm-5-3-flash-v15.json",
  "agent/agent.plan.coordinator.opencode-glm-5-3-v15.json",
  "agent/agent.plan.coordinator.opencode-glm-5-4-v8.json",
  "agent/agent.plan.coordinator.opencode-minimax-m3-1-flash-v15.json",
  "agent/agent.plan.coordinator.opencode-minimax-m3-v15.json",
  "agent/agent.plan.coordinator.opencode-minimax-m4-v8.json",
  "agent/agent.plan.coordinator.pi-deepseek-flash-v15.json",
  "agent/agent.plan.coordinator.pi-deepseek-pro-v15.json",
  "agent/agent.plan.coordinator.pi-glm-5-3-flash-v28.json",
  "agent/agent.plan.coordinator.pi-glm-5-3-v15.json",
  "agent/agent.plan.coordinator.pi-minimax-m3-1-flash-v15.json",
  "agent/agent.plan.coordinator.pi-minimax-m3-v15.json",
  "agent/agent.plan.coordinator.pi-v15.json",
  "agent/agent.plan.coordinator.zcode-glm-5-3-flash-v15.json",
  "agent/agent.plan.coordinator.zcode-glm-5-3-v15.json",
  "agent/agent.plan.coordinator.zcode-glm-5-4-v8.json",
];

/** web.mjs 顶层字符串常量（build.py 页面入口契约的读取口径）。 */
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
      continue;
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

/** build.py check_package_contracts 启动自洽契约（node 复刻，与正式回归 B6 同口径）。 */
function missingSkillsForStartedWorkflows() {
  const problems = [];
  for (const wfRef of startedWorkflowRefs()) {
    const workflow = RECORDS[wfRef];
    assert.ok(workflow, `启动工作流 ${wfRef} 必须已在目录登记`);
    for (const step of workflowSteps(workflow.data.steps)) {
      if (step.executor.type !== "agent") continue;
      const agentRef = BINDINGS[step.executor.role_ref];
      assert.ok(agentRef, `步骤 ${wfRef}/${step.key} 的岗位 ${step.executor.role_ref} 必须有默认绑定`);
      const capability = capabilityOfAgent(agentRef);
      const missing = (step.required_skill_refs ?? []).filter((skill) => !capability.skills?.includes(skill));
      if (missing.length) problems.push(`${wfRef}/${step.key}: ${agentRef} 缺少技能 ${missing.join("、")}`);
    }
  }
  return problems;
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

test("T1 AC-1/AC-16 新验收规范 :6 收紧宽泛延期口径：checks 写明 defer 条件与 failed 五要素，正文保留退回路径", () => {
  const rel = "spec/spec.trial_acceptance-v6.json";
  assert.ok(exists(CATALOG + rel), `修正后的验收规范必须新增修订：${CATALOG}${rel}（合入起点只有宽泛的 spec.trial_acceptance:5）`);
  const spec = readJson(CATALOG + rel);
  assert.equal(spec.identity, "domain-onboarding.spec.trial_acceptance");
  assert.equal(spec.revision, 6);
  const checks = spec.data.checks ?? [];
  const check = checks.find((c) => c.key === "acceptance") ?? checks[0];
  assert.ok(check, "spec:6 必须保留 acceptance 检查条目");
  const text = String(check.instructions ?? "");
  assert.ok(
    text.includes("只有已签条款本身表明只有正式首单才能观察"),
    "检查口径必须把 not_reviewed 限定为真首单依赖事项（旧 :5 为宽泛的「看不到的事项写 not_reviewed」，是同因成员）",
  );
  assert.ok(text.includes("defer") && text.includes("first_order_check"), "检查口径必须要求延期声明结构（reason 依赖理由、first_order_check 首单核验内容）");
  for (const element of ["签署项", "缺失或不符证据", "补证责任岗", "退回步骤", "复验要求"]) {
    assert.ok(text.includes(element), `检查口径必须写明 failed 五要素，缺「${element}」`);
  }
  assert.ok(!text.includes("看不到的事项写 not_reviewed"), "不得保留旧 :5 的宽泛延期口径");
  assert.ok(!text.includes("有反证才写 failed"), "不得保留「有反证才写 failed」（试装可取证事项缺证即 failed）");
  const body = String(spec.data.body ?? "");
  assert.ok(body.includes("只有已签条款本身表明只有正式首单才能观察的事项才写"), "正文保留收紧后的三种结论口径");
  assert.ok(body.includes("改码前基线记录缺证退回研发岗") && body.includes("授权运维岗"), "正文保留按责任岗的退回路径");
  assert.ok(body.includes("延期不得掩盖缺证") || body.includes("分别核对"), "正文保留混合事项分别核对的口径");
});

test("T2 AC-8/AC-1 交付类型 :6 机器门禁：not_reviewed 条件要求 defer{reason, first_order_check}", () => {
  const rel = "delivery_type/trial_acceptance-v6.json";
  assert.ok(exists(CATALOG + rel), `交付类型必须新增修订：${CATALOG}${rel}（defer 结构门禁随新契约发布）`);
  const dt = readJson(CATALOG + rel);
  assert.equal(dt.identity, "domain-onboarding.trial_acceptance");
  assert.equal(dt.revision, 6);
  const items = dt.data.content_schema.properties.opinions.items;
  assert.deepEqual(items.required, ["id", "verdict", "evidence"]);
  assert.equal(items.additionalProperties, false, "opinions 条目不得放开额外字段");
  assert.deepEqual(items.properties.verdict.enum, ["passed", "failed", "not_reviewed"]);
  const defer = items.properties.defer;
  assert.ok(defer, "opinions 条目必须声明 defer 结构（spec.lint 起草/交付/签署三时点的机检依据）");
  assert.deepEqual(defer.required, ["reason", "first_order_check"]);
  assert.equal(defer.additionalProperties, false);
  const gate = (items.allOf ?? []).find((node) => node?.if?.properties?.verdict?.const === "not_reviewed");
  assert.ok(gate, "必须存在 verdict=not_reviewed 的条件约束");
  assert.deepEqual(gate.then, { required: ["defer"] }, "条件约束必须是 then.required=[defer]（形式齐全的 defer 才可能通过结构面）");
});

test("T3 AC-1/AC-8/AC-16 onboarding:27 的 acceptance 步绑定新契约，其余步骤不为无关任务增加版本试验", () => {
  const rel = "workflow/onboarding-v27.json";
  assert.ok(exists(CATALOG + rel), `实际验收入口必须新增修订：${CATALOG}${rel}（合入起点 :26 的 acceptance 仍绑定宽泛的 spec:5/:5）`);
  const wf = readJson(CATALOG + rel);
  assert.equal(wf.identity, "domain-onboarding.onboarding");
  assert.equal(wf.revision, 27);
  const steps = Object.fromEntries(wf.data.steps.map((s) => [s.key, s]));
  const acceptance = steps.acceptance;
  assert.ok(acceptance, ":27 必须保留 acceptance 步");
  assert.deepEqual(acceptance.spec_refs, [SPEC6], "acceptance 步 spec_refs 必须切换到修正后的 spec:6");
  assert.equal(acceptance.outputs?.result?.delivery_ref, DT6, "acceptance 步交付类型必须是 trial_acceptance:6");
  assert.ok((acceptance.required_skill_refs ?? []).includes(SKILL_TESTER10), "acceptance 步仍要求测试岗 skill.tester:10");
  const instructions = String(acceptance.task_instructions ?? "");
  assert.ok(instructions.includes("只有已签条款本身表明只有正式首单才能观察"), "acceptance 任务说明保留收紧后的延期口径");
  for (const element of ["签署项", "补证责任岗", "退回步骤", "复验要求"]) {
    assert.ok(instructions.includes(element), `acceptance 任务说明保留 failed 五要素，缺「${element}」`);
  }
  const handover = steps.handover;
  assert.deepEqual(handover.spec_refs, [FIRST_REVIEW4_SPEC], "handover 步首单复核规范不变");
  assert.equal(handover.outputs?.result?.delivery_ref, FIRST_REVIEW4_DT, "handover 步交付类型保持 first_review:4（E12 收口契约不变）");
  assert.ok((handover.required_skill_refs ?? []).includes(SKILL_TESTER10), "handover 步仍要求 skill.tester:10");
  const wf26 = readJson(CATALOG + "workflow/onboarding-v26.json");
  const steps26 = Object.fromEntries(wf26.data.steps.map((s) => [s.key, s]));
  for (const [key, step26] of Object.entries(steps26)) {
    if (key === "acceptance") continue;
    const step27 = steps[key];
    assert.ok(step27, `:27 必须保留步骤 ${key}`);
    assert.equal(step27.outputs?.result?.delivery_ref, step26.outputs?.result?.delivery_ref, `步骤 ${key} 的交付类型不得改动（不为无关任务增加版本试验）`);
    assert.deepEqual(step27.spec_refs ?? [], step26.spec_refs ?? [], `步骤 ${key} 的 spec_refs 不得改动`);
    assert.deepEqual(step27.required_skill_refs ?? [], step26.required_skill_refs ?? [], `步骤 ${key} 的技能要求不得改动`);
  }
});

test("T4 AC-16/AC-13 显式与默认启动成对切换：standard:33 声明 :27 为根，defaults 与 lifecycle launch.fixed 一致", () => {
  const rel = "standard/standard-v33.json";
  assert.ok(exists(CATALOG + rel), `标准必须新增修订：${CATALOG}${rel}`);
  const std = readJson(CATALOG + rel);
  assert.equal(std.identity, "domain-onboarding.standard");
  assert.equal(std.revision, 33);
  assert.ok((std.root_workflow_refs ?? []).includes(WF27), "standard:33 必须把 onboarding:27 声明为根工作流（模型准入根检查依据）");
  assert.equal(std.default_workflow_ref, WF27, "standard:33 的默认工作流必须是 onboarding:27");
  assert.equal(DEFAULTS.standard_ref, "domain-onboarding.standard:33", "defaults.standard_ref 必须切换到 standard:33");
  assert.equal(DEFAULTS.workflow_ref, WF27, "defaults.workflow_ref（默认启动）必须切换到 onboarding:27");
  const fixed = LIFECYCLE.operations.launch.fixed;
  assert.equal(fixed.workflow_ref, WF27, "lifecycle launch.fixed.workflow_ref（显式启动键）必须切换到 onboarding:27");
  assert.equal(fixed.standard_ref, "domain-onboarding.standard:33", "lifecycle launch.fixed.standard_ref 必须成对切换到 standard:33");
});

test("T5 AC-13/AC-16 页面入口与实体登记切换到 :27，released-workflows 只追加", () => {
  assert.equal(webConstant("unifiedFlow"), WF27, "页面 unifiedFlow 必须指向 onboarding:27");
  assert.equal(webConstant("unifiedType"), "domain-onboarding.onboarding:11", "页面 unifiedType 保持事项实体类型");
  const keys = ENTITY?.workflows ?? {};
  assert.deepEqual(keys[WF27], { input: "request", outputs: {} }, "实体必须绑定 :27 启动键（沿用 input=request、outputs={}）");
  for (let revision = 20; revision <= 26; revision++) {
    const key = `domain-onboarding.onboarding:${revision}`;
    assert.deepEqual(keys[key], { input: "request", outputs: {} }, `历史启动键 ${key} 必须原样保留`);
  }
  const released = RELEASED.packages["domain-onboarding"]["entity type domain-onboarding.onboarding:11"];
  assert.deepEqual(
    released,
    Array.from({ length: 8 }, (_, index) => `domain-onboarding.onboarding:${20 + index}`),
    "released-workflows 必须追加 :27 并完整保留 :20–:26（只追加，不删改）",
  );
});

test("T6 AC-8/AC-16 默认测试岗解析新契约：能力携带 tester:10 与 spec:6，角色覆盖同步", () => {
  const bound = BINDINGS[TESTER_ROLE];
  assert.ok(bound, "defaults 必须绑定 role.tester 的默认智能体");
  assert.equal(splitRef(bound)[0], TESTER_AGENT_ID, "默认测试岗沿用既有默认启动组合的智能体家族（只切换修订，不改 Harness）");
  assert.equal(bound, latestRef(TESTER_AGENT_ID), `默认测试岗必须切换到该家族最新修订（当前绑定 ${bound}，旧能力只携带 spec:5）`);
  const capability = capabilityOfAgent(bound);
  assert.ok(capability.skills.includes(SKILL_TESTER10), "默认测试岗能力必须携带 skill.tester:10");
  assert.ok(capability.spec_refs.includes(SPEC6), `默认测试岗能力必须携带 ${SPEC6}（默认测试岗需要解析同一套新验收契约）`);
  assert.ok(capability.spec_refs.includes(FIRST_REVIEW4_SPEC), "首单交接规范 first_review:4 保留");
  const rule = COVERAGE["domain-onboarding.role.tester"];
  assert.ok(rule, "role-coverage 必须登记测试岗");
  assert.ok((rule.spec_refs ?? []).includes(SPEC6), "角色覆盖的测试岗 spec_refs 必须同步到 spec:6");
  assert.ok((rule.spec_refs ?? []).includes(FIRST_REVIEW4_SPEC), "角色覆盖保留 first_review:4");
  assert.ok((rule.skills ?? []).includes(SKILL_TESTER10), "角色覆盖的测试岗技能保持 skill.tester:10");
});

test("T7 AC-16 默认主管采用 coordinator:31：骨架 acceptance 交付 trial_acceptance:6，目录登记同步", () => {
  const rel = "skill/skill.coordinator-v31.json";
  assert.ok(exists(CATALOG + rel), `主管技能必须新增修订：${CATALOG}${rel}`);
  const skill = readJson(CATALOG + rel);
  assert.equal(skill.identity, "domain-onboarding.skill.coordinator");
  assert.equal(skill.revision, 31);
  const acceptance = skeletonNode("domain-onboarding.skill.coordinator:31", "acceptance");
  assert.ok(acceptance, "coordinator:31 骨架必须包含 acceptance 节点");
  assert.equal(acceptance.delivery_ref, DT6, "主管规划骨架的 acceptance 必须交付修正后的 trial_acceptance:6");
  const handover = skeletonNode("domain-onboarding.skill.coordinator:31", "handover");
  assert.ok(handover, "coordinator:31 骨架必须包含 handover 节点");
  assert.equal(handover.delivery_ref, FIRST_REVIEW4_DT, "骨架 handover 仍交付 first_review:4");
  const bound = BINDINGS[COORD_ROLE];
  assert.equal(bound, `${COORD_AGENT_ID}:28`, "默认主管必须绑定级联出的 pi-glm-5-3-flash:28");
  const capability = capabilityOfAgent(bound);
  assert.deepEqual(capability.skills, [SKILL_COORD31], "默认主管能力必须恰好携带 coordinator:31");
  const rule = COVERAGE["domain-onboarding.plan.coordinator"];
  assert.ok(rule, "role-coverage 必须登记主管岗");
  const coordinatorSkills = (rule.skills ?? []).filter((s) => s.startsWith("domain-onboarding.skill.coordinator:"));
  assert.ok(coordinatorSkills.includes(SKILL_COORD31), "role-coverage 的主管技能必须切换到 coordinator:31");
});

test("T8 AC-15/AC-16 主管级联修订在案：能力/智能体新修订存在、登记 manifest 且解析到 coordinator:31", () => {
  for (const rel of [...CASCADE_CAPS, ...CASCADE_AGENTS]) {
    assert.ok(exists(CATALOG + rel), `级联修订必须存在：${CATALOG}${rel}`);
    assert.ok(REGISTERED.has(CATALOG + rel), `级联修订必须登记 manifest：${CATALOG}${rel}`);
    assert.doesNotThrow(() => readJson(CATALOG + rel), `级联修订必须可解析：${CATALOG}${rel}`);
  }
  for (const rel of CASCADE_CAPS) {
    const cap = readJson(CATALOG + rel);
    assert.deepEqual(cap.skills, [SKILL_COORD31], `${rel} 必须恰好携带 ${SKILL_COORD31}`);
  }
  for (const rel of CASCADE_AGENTS) {
    const agent = readJson(CATALOG + rel);
    const suffix = agent.identity.slice("domain-onboarding.agent.plan.coordinator".length);
    assert.ok(
      String(agent.capability_ref) === `domain-onboarding.cap.plan.coordinator${suffix}:${splitRef(agent.capability_ref)[1]}` &&
        RECORDS[agent.capability_ref],
      `${rel} 必须解析到同家族且在案的能力（capability_ref=${agent.capability_ref}）`,
    );
    assert.ok(
      RECORDS[agent.capability_ref].skills.includes(SKILL_COORD31),
      `${rel} 解析到的能力必须携带 ${SKILL_COORD31}`,
    );
  }
});

test("T9 AC-15/AC-13 版本清单与引用索引登记新修订并保留旧条目", () => {
  const newByType = [
    ["spec", "spec/spec.trial_acceptance-v6.json"],
    ["delivery_type", "delivery_type/trial_acceptance-v6.json"],
    ["workflow", "workflow/onboarding-v27.json"],
    ["standard", "standard/standard-v33.json"],
    ["skill", "skill/skill.coordinator-v31.json"],
  ];
  for (const [type, rel] of newByType) {
    assert.ok((MANIFEST.types[type] ?? []).includes(rel), `manifest ${type} 必须登记 ${rel}`);
  }
  for (const rel of [...CASCADE_CAPS, ...CASCADE_AGENTS]) {
    const type = rel.startsWith("capability/") ? "capability" : "agent";
    assert.ok((MANIFEST.types[type] ?? []).includes(rel), `manifest ${type} 必须登记 ${rel}`);
  }
  const legacy = [
    "workflow/onboarding-v25.json",
    "workflow/onboarding-v26.json",
    "standard/standard-v31.json",
    "standard/standard-v32.json",
    "spec/spec.trial_acceptance-v4.json",
    "spec/spec.trial_acceptance-v5.json",
    "delivery_type/trial_acceptance-v4.json",
    "delivery_type/trial_acceptance-v5.json",
    "skill/skill.tester-v10.json",
    "skill/skill.coordinator-v30.json",
    "spec/spec.first_review-v4.json",
    "delivery_type/first_review-v4.json",
  ];
  for (const rel of legacy) {
    assert.ok(REGISTERED.has(CATALOG + rel), `manifest 必须保留旧修订登记（只插入不删除）：${rel}`);
  }
  const refs = USAGE.references ?? {};
  for (const target of [SPEC6, DT6, SKILL_COORD31]) {
    assert.ok(Array.isArray(refs[target]) && refs[target].length > 0, `usage-index 必须登记 ${target} 的引用（引用索引未按新目录再生成）`);
  }
  assert.ok(Array.isArray(refs[SPEC5]) && refs[SPEC5].length > 0, "旧 spec:5 仍被 onboarding:26 引用，引用索引保留其条目");
});

test("T10 AC-15 启动自洽：新工作只从 onboarding:27 启动，默认岗位绑定满足全部启动工作流的技能要求", () => {
  const started = startedWorkflowRefs();
  assert.ok(started.includes(WF27), `新工作必须能从 onboarding:27 启动（实际启动键：${started.join("、")}）`);
  for (const wfRef of started) {
    assert.ok(RECORDS[wfRef], `启动工作流 ${wfRef} 必须已在目录登记`);
  }
  assert.deepEqual(missingSkillsForStartedWorkflows(), [], "默认岗位绑定必须满足全部启动工作流 agent 步骤的 required_skill_refs（build.py 打包契约）");
});
