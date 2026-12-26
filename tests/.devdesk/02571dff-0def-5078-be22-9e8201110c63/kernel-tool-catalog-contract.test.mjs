// 独立行为契约测试 — Task 02571dff-0def-5078-be22-9e8201110c63（kernel-tool-catalog-contract / 设计 G2）
//
// 断言对象是「生效修订可见性与契约内容」，而非单纯文件存在：
//   G2-1  kernel/core/defaults.json 的 tool_selections["spec.lint.workflow_step"] 选定
//         builtin-tool-workflow-spec-lint:2，且所选变体文件身份正确（AC-B-1 / PRD AC-1、AC-12.1）。
//   G2-2  所选变体 v2 的 value.description 写明签署稿 lint 契约要点（AC-B-2 / PRD AC-2.4、AC-9.1）。
//   G2-3  变体 v2 的工具级 description 写明可选简写要点与「完整全文不带标记照常校验」（AC-B-2；
//         设计「接口与数据」：工具级 description 承载要点摘要，完整四要点由 value.description 承载）。
//   G2-4  builtin-tool-spec-lint:4 存在、身份正确，且 value.description 写明同一契约要点（AC-B-2）。
//   G2-5  v4 与 v3、v2 与 v1 除 description 外结构恒等 → 参数校验行为不变（AC-B-3 / PRD AC-6、AC-7）。
//   G2-6  旧修订 v1/v3 与冻结基线逐字一致（未动且可读）（AC-B-3 / PRD AC-7）。
//   G2-7  kernel/core/manifest.json 登记两个新修订且旧修订仍在登记；reference-usage.json 已刷新
//         （含 :2 / :4 键、保留 :1 / :3 键）（AC-B-3）。
//
// 红灯口径（冻结基线 955e93f5）：tool_selections 仍选 :1、v2/v4 不存在、契约未写明、manifest 与
// reference-usage 未更新 → G2-1..G2-5、G2-7 因业务断言失败；G2-6 在基线上即应通过（旧修订本就未动）。
// 绿灯口径：实现落地后在同一工作区原样复跑，全部用例通过。断言只指向新行为，不把旧态写成期望。
//
// 运行环境：无网络、只读源码；仅用 Node 内建模块（node:test / node:assert/strict / node:fs /
// node:path / node:url）。只读取仓库文件，不修改任何业务实现文件。
//
// 契约要点词元锚定冻结 Task 指令与 PRD AC-2.4 / AC-9.1 的列举口径；设计「接口与数据」允许最终
// 文案实现期定稿，故对「展开」语义采用同义备选词，其余要点以 PRD 与设计示例共同出现的稳定词元
// 为准（匹配前折叠全部空白，避免换行/空格差异造成误判）。

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..", "..");

const DEFAULTS_FILE = "kernel/core/defaults.json";
const MANIFEST_FILE = "kernel/core/manifest.json";
const REFERENCE_USAGE_FILE = "kernel/core/reference-usage.json";
const WORKFLOW_V1_FILE = "kernel/core/tools/builtin-tool-workflow-spec-lint-v1.json";
const WORKFLOW_V2_FILE = "kernel/core/tools/builtin-tool-workflow-spec-lint-v2.json";
const SPEC_LINT_V3_FILE = "kernel/core/tools/builtin-tool-spec-lint-v3.json";
const SPEC_LINT_V4_FILE = "kernel/core/tools/builtin-tool-spec-lint-v4.json";

// 冻结基线（工作区版本 955e93f5a384c6055b2c479d5885566f9efc546c）旧修订全文快照，
// 用于断言旧修订「逐字未动」（语义级全文比对；纯格式差异由代码评审差异审计兜底）。
const BASELINE_WORKFLOW_V1 = {"type":"tool","identity":"builtin-tool-workflow-spec-lint","revision":1,"name":"Validate Step Delivery","scope":"global","data":{"qualified_name":"spec.lint","description":"spec.lint 只传 delivery_ref，加上 value 或 edits 之一。delivery_ref 用本步骤输入或输出的完整 Delivery 类型修订（输出见 definition.id），不能用端口名或执行编号。value 按交付 Schema 直接传完整草稿，JSON 对象不要转成字符串。平台保存最近一次检查的草稿：改正时用 edits 只写要改的字段，其余内容保持不变；内容较长时也可以从空草稿起，用 edits 按顶层字段分几次提交。","implementation":"platform","handler":"spec.lint","categories":["data_plane"],"semantics":{"read_only":true},"input_schema":{"type":"object","properties":{"value":{"description":"当前端口的完整草稿。对象直接传对象，文本直接传字符串，不包装为 outputs 或 delivery。"},"delivery_ref":{"type":"string","description":"完整的冻结 Delivery 类型修订，含冒号和版本号"},"edits":{"type":"array","minItems":1,"description":"对已保存草稿的局部修改，按顺序执行，有一条不成立则全部不保存。还没有草稿时从空对象开始。","items":{"type":"object","additionalProperties":false,"required":["path"],"properties":{"path":{"type":"string","pattern":"^/","description":"JSON 指针，例如 /contract/facts/0。键名里的 / 写成 ~1。数组写现有长度为在末尾追加。"},"value":{"description":"写入该处的完整值，直接传对象、数组或文本。与 remove 二选一。"},"remove":{"const":true,"description":"删除该处。与 value 二选一。"}}}}},"required":["delivery_ref"],"additionalProperties":false,"description":"spec.lint 只传 delivery_ref，加上 value 或 edits 之一。delivery_ref 用本步骤输入或输出的完整 Delivery 类型修订（输出见 definition.id），不能用端口名或执行编号。value 按交付 Schema 直接传完整草稿，JSON 对象不要转成字符串。平台保存最近一次检查的草稿：改正时用 edits 只写要改的字段，其余内容保持不变；内容较长时也可以从空草稿起，用 edits 按顶层字段分几次提交。"},"output_schema":{"type":"object"},"capabilities":[]}};
const BASELINE_SPEC_LINT_V3 = {"type":"tool","identity":"builtin-tool-spec-lint","revision":3,"name":"Validate Specification","scope":"global","data":{"qualified_name":"spec.lint","description":"按规格检查一份交付物或规格本身是否满足格式与完整性要求，返回逐条诊断，不修改内容。","implementation":"platform","input_schema":{"type":"object","properties":{"value":{},"delivery_ref":{"type":"string"},"delivery":{"type":"object"},"specification":{"type":"object"},"edits":{"type":"array","minItems":1,"description":"对已保存草稿的局部修改，按顺序执行，有一条不成立则全部不保存。还没有草稿时从空对象开始。","items":{"type":"object","additionalProperties":false,"required":["path"],"properties":{"path":{"type":"string","pattern":"^/","description":"JSON 指针，例如 /contract/facts/0。键名里的 / 写成 ~1。数组写现有长度为在末尾追加。"},"value":{"description":"写入该处的完整值，直接传对象、数组或文本。与 remove 二选一。"},"remove":{"const":true,"description":"删除该处。与 value 二选一。"}}}},"port":{"type":"string","minLength":1,"description":"本步骤文本输出端口，多端口共用交付类型时必填"},"text_edit":{"type":"object","required":["action"],"additionalProperties":false,"description":"分段写文本。read 查询正文及 draft_revision。append 追加 text，replace 替换字符区间 [start,end)。写操作传 revision，空稿为 0。最终只提交完整校验通过的最后一版引用。","properties":{"action":{"type":"string","enum":["read","append","replace"]},"text":{"type":"string"},"revision":{"type":"integer","minimum":0},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0}}}},"oneOf":[{"required":["value","delivery_ref"]},{"required":["value","delivery"]},{"required":["value","specification"]},{"required":["edits","delivery_ref"]},{"required":["text_edit","delivery_ref"]}],"additionalProperties":false},"output_schema":{"type":"object"},"capabilities":[]}};

// ---- 契约要点（冻结 Task 指令 / PRD AC-2.4、AC-9.1 的口径）----

// value.description 必须写明的要点词元：可选简写键名、四个准许追加字段、不与原文同传、
// 拒绝形态清单（同传/取值错误/无稿/端口不符）、完整全文（不带标记）照常校验、按原规则检查。
const VALUE_CONTRACT_NEEDLES = [
  "$reviewed_draft",
  "coverage",
  "resolutions",
  "complete",
  "open",
  "同传",
  "取值错误",
  "无稿",
  "端口不符",
  "完整全文",
  "标记",
  "原规则",
];
// 「展开后按原规则检查」的同义表述（PRD 用「展开」，设计示例用「逐字复制原字段」）。
const EXPAND_ALTERNATIVES = ["展开", "复制原字段", "逐字复制"];
// 「delivery_ref 只选交付类型，不指向特定 draft 修订」：交付类型与 draft 两个稳定词元
// 必须出现在该工具承载契约的描述并集（value / delivery_ref / 工具级）之中。
const DELIVERY_REF_NEEDLES = ["交付类型", "draft"];
// v2 工具级 description 的要点摘要（设计：补可选简写要点与「完整全文不带标记照常校验」）。
const TOOL_DESC_NEEDLES = ["$reviewed_draft", "简写", "完整全文", "标记"];
const USUAL_ALTERNATIVES = ["照常", "原规则"];

// ---- 工具函数 ----

function readJsonIfPresent(relative) {
  try {
    return JSON.parse(readFileSync(path.join(REPO_ROOT, relative), "utf8"));
  } catch (err) {
    if (err && err.code === "ENOENT") return null;
    throw err;
  }
}

// 折叠全部空白字符，使断言不受描述文案换行与空格影响。
const collapse = (text) => String(text).replace(/\s+/g, "");

function requireNeedles(text, needles, label) {
  const missing = needles.filter((needle) => !text.includes(needle));
  assert.ok(
    missing.length === 0,
    `${label} 缺少契约要点词元：${JSON.stringify(missing)}`,
  );
}

function requireAnyNeedle(text, alternatives, label) {
  const hit = alternatives.some((needle) => text.includes(needle));
  assert.ok(hit, `${label} 缺少契约要点（以下任一表述即可）：${JSON.stringify(alternatives)}`);
}

// 「"$reviewed_draft" 仅接受布尔 true」：接受 `"$reviewed_draft":true` 键值写法，
// 或「布尔 true」文字表述。
function requireBooleanTrue(text, label) {
  const collapsed = collapse(text);
  const ok =
    /\$reviewed_draft"?:true/.test(collapsed) ||
    (collapsed.includes("布尔") && /\btrue\b/.test(collapsed));
  assert.ok(ok, `${label} 未写明 "$reviewed_draft" 仅接受布尔 true`);
}

// 递归删除 description 字段：description 只影响指引文案，不影响参数校验行为。
function withoutDescriptions(value) {
  if (Array.isArray(value)) return value.map(withoutDescriptions);
  if (value && typeof value === "object") {
    const out = {};
    for (const [key, child] of Object.entries(value)) {
      if (key !== "description") out[key] = withoutDescriptions(child);
    }
    return out;
  }
  return value;
}

// 结构恒等比较口径：除 description 外全文一致；顶层 revision 因修订号本身不同而剔除，
// 修订号由各用例单独断言（v2 === 2、v4 === 4，旧修订 === 1/3）。
function structuralIdentity(doc) {
  const copy = withoutDescriptions(doc);
  delete copy.revision;
  return copy;
}

function valueDescriptionOf(doc) {
  return doc?.data?.input_schema?.properties?.value?.description ?? "";
}

// 该工具承载契约的描述并集：value / delivery_ref 属性描述 + 工具级（data 与 input_schema）描述。
function contractDescriptionUnion(doc) {
  const properties = doc?.data?.input_schema?.properties ?? {};
  return [
    properties.value?.description,
    properties.delivery_ref?.description,
    doc?.data?.description,
    doc?.data?.input_schema?.description,
  ]
    .filter((text) => typeof text === "string" && text.length > 0)
    .join("\n");
}

function toolDescriptionText(doc) {
  return [doc?.data?.description, doc?.data?.input_schema?.description]
    .filter((text) => typeof text === "string" && text.length > 0)
    .join("\n");
}

// 断言一份变体/原版修订的 value.description 写明完整契约要点。
function assertValueContract(doc, label) {
  const valueDescription = valueDescriptionOf(doc);
  assert.ok(
    typeof valueDescription === "string" && valueDescription.length > 0,
    `${label} 的 value.description 缺失（契约要点必须写入 value.description）`,
  );
  const collapsed = collapse(valueDescription);
  requireNeedles(collapsed, VALUE_CONTRACT_NEEDLES, `${label} value.description`);
  requireAnyNeedle(collapsed, EXPAND_ALTERNATIVES, `${label} value.description 简写展开语义`);
  requireBooleanTrue(valueDescription, `${label} value.description`);
  const union = collapse(contractDescriptionUnion(doc));
  requireNeedles(union, DELIVERY_REF_NEEDLES, `${label} 契约描述并集（delivery_ref 只选交付类型）`);
}

// ---- 用例 ----

test("G2-1 tool_selections selects builtin-tool-workflow-spec-lint:2 (AC-B-1)", () => {
  const defaults = readJsonIfPresent(DEFAULTS_FILE);
  assert.ok(defaults, "kernel/core/defaults.json 必须存在且可解析");
  const selections = defaults.tool_selections?.["spec.lint.workflow_step"];
  assert.deepEqual(
    selections,
    ["builtin-tool-workflow-spec-lint:2"],
    `spec.lint.workflow_step 必须选定 builtin-tool-workflow-spec-lint:2（当前：${JSON.stringify(selections)}），workflow_lint 以首个选定修订为签署步骤提供工具视图`,
  );
  const variant = readJsonIfPresent(WORKFLOW_V2_FILE);
  assert.ok(
    variant,
    "所选修订 builtin-tool-workflow-spec-lint:2 的变体文件尚未创建（kernel/core/tools/builtin-tool-workflow-spec-lint-v2.json）",
  );
  assert.equal(variant.identity, "builtin-tool-workflow-spec-lint", "v2 变体 identity 必须保持不变");
  assert.equal(variant.revision, 2, "v2 变体 revision 必须为 2");
});

test("G2-2 selected workflow variant v2 value.description states the reviewed-draft contract (AC-B-2)", () => {
  const variant = readJsonIfPresent(WORKFLOW_V2_FILE);
  assert.ok(variant, "builtin-tool-workflow-spec-lint-v2.json 尚未创建，无法核验契约内容");
  assertValueContract(variant, "workflow 变体 v2");
});

test("G2-3 workflow variant v2 tool-level description states shorthand and full-text rules (AC-B-2)", () => {
  const variant = readJsonIfPresent(WORKFLOW_V2_FILE);
  assert.ok(variant, "builtin-tool-workflow-spec-lint-v2.json 尚未创建，无法核验工具级描述");
  const text = collapse(toolDescriptionText(variant));
  assert.ok(text.length > 0, "v2 工具级 description 缺失（经 guidance() 出现在 shape 报错指引中）");
  requireNeedles(text, TOOL_DESC_NEEDLES, "v2 工具级 description");
  requireAnyNeedle(text, USUAL_ALTERNATIVES, "v2 工具级 description 完整全文照常校验语义");
});

test("G2-4 builtin-tool-spec-lint:4 exists with correct identity and contract (AC-B-2)", () => {
  const doc = readJsonIfPresent(SPEC_LINT_V4_FILE);
  assert.ok(doc, "builtin-tool-spec-lint-v4.json 尚未创建（input_schema 新修订）");
  assert.equal(doc.identity, "builtin-tool-spec-lint", "v4 identity 必须保持不变");
  assert.equal(doc.revision, 4, "v4 revision 必须为 4");
  assertValueContract(doc, "spec-lint v4");
});

test("G2-5 v4===v3 and v2===v1 structurally except descriptions (AC-B-3)", () => {
  const v3 = readJsonIfPresent(SPEC_LINT_V3_FILE);
  assert.ok(v3, "旧修订 builtin-tool-spec-lint-v3.json 缺失（旧修订必须保持可读）");
  const v4 = readJsonIfPresent(SPEC_LINT_V4_FILE);
  assert.ok(v4, "builtin-tool-spec-lint-v4.json 尚未创建");
  assert.deepEqual(
    structuralIdentity(v4),
    structuralIdentity(v3),
    "v4 与 v3 除 description 外必须结构恒等（oneOf/properties/required/additionalProperties 等不变，参数校验行为不变）",
  );
  const v1 = readJsonIfPresent(WORKFLOW_V1_FILE);
  assert.ok(v1, "旧修订 builtin-tool-workflow-spec-lint-v1.json 缺失（旧修订必须保持可读）");
  const v2 = readJsonIfPresent(WORKFLOW_V2_FILE);
  assert.ok(v2, "builtin-tool-workflow-spec-lint-v2.json 尚未创建");
  assert.deepEqual(
    structuralIdentity(v2),
    structuralIdentity(v1),
    "v2 与 v1 除 description 外必须结构恒等（type/identity/name/properties/required/additionalProperties/handler 不变）",
  );
});

test("G2-6 old revisions v1/v3 stay verbatim at the frozen baseline (AC-B-3)", () => {
  const v1 = readJsonIfPresent(WORKFLOW_V1_FILE);
  assert.ok(v1, "旧修订 builtin-tool-workflow-spec-lint-v1.json 缺失（旧修订必须保持可读）");
  assert.deepEqual(
    v1,
    BASELINE_WORKFLOW_V1,
    "builtin-tool-workflow-spec-lint-v1.json 相对冻结基线被改动（旧修订必须逐字保持且可读）",
  );
  assert.equal(v1.identity, "builtin-tool-workflow-spec-lint");
  assert.equal(v1.revision, 1);
  const v3 = readJsonIfPresent(SPEC_LINT_V3_FILE);
  assert.ok(v3, "旧修订 builtin-tool-spec-lint-v3.json 缺失（旧修订必须保持可读）");
  assert.deepEqual(
    v3,
    BASELINE_SPEC_LINT_V3,
    "builtin-tool-spec-lint-v3.json 相对冻结基线被改动（旧修订必须逐字保持且可读）",
  );
  assert.equal(v3.identity, "builtin-tool-spec-lint");
  assert.equal(v3.revision, 3);
});

test("G2-7 manifest registers v2/v4 and reference-usage refreshed (AC-B-3)", () => {
  const manifest = readJsonIfPresent(MANIFEST_FILE);
  assert.ok(manifest, "kernel/core/manifest.json 必须存在且可解析");
  const tools = manifest.types?.tool ?? [];
  for (const entry of [
    "tools/builtin-tool-workflow-spec-lint-v1.json",
    "tools/builtin-tool-spec-lint-v3.json",
  ]) {
    assert.ok(tools.includes(entry), `manifest.types.tool 须保留旧修订登记：${entry}`);
  }
  assert.ok(
    tools.includes("tools/builtin-tool-workflow-spec-lint-v2.json"),
    "manifest.types.tool 未登记 builtin-tool-workflow-spec-lint-v2.json",
  );
  assert.ok(
    tools.includes("tools/builtin-tool-spec-lint-v4.json"),
    "manifest.types.tool 未登记 builtin-tool-spec-lint-v4.json",
  );
  const usage = readJsonIfPresent(REFERENCE_USAGE_FILE);
  assert.ok(usage, "kernel/core/reference-usage.json 必须存在且可解析");
  const references = usage.references ?? {};
  for (const key of ["builtin-tool-workflow-spec-lint:2", "builtin-tool-spec-lint:4"]) {
    assert.ok(
      Object.hasOwn(references, key),
      `reference-usage.json 未包含 ${key}（configuration_usage.py --write 刷新后应覆盖新修订）`,
    );
  }
  for (const key of ["builtin-tool-workflow-spec-lint:1", "builtin-tool-spec-lint:3"]) {
    assert.ok(
      Object.hasOwn(references, key),
      `reference-usage.json 须保留旧修订条目 ${key}`,
    );
  }
});
