// 原型与独立复验。实验版本的摘要包含 evaluate、groupRows、sum 三个函数的源码，
// 所以这三个函数的文本（含缩进）必须逐字保持不变，否则已发出的原型无法被复验。
import { technicalFailure } from "./failure.mjs";
import { canonical, digest } from "./canonical.mjs";

function groupRows(input) {
  if (input?.source_lost === true) return null;
  if (
    !["number", "text"].includes(input?.key_type) ||
    !Array.isArray(input.rows) ||
    !input.rows.length ||
    input.rows.length > 512
  )
    technicalFailure("请提供有界记录及明确键类型");
  return input.rows.map(({ key, value }) => {
    if (typeof key !== "string" || !key.trim() || !Number.isFinite(value))
      technicalFailure("记录须含非空原始键和有限数值");
    if (input.key_type === "number" && !Number.isFinite(Number(key)))
      technicalFailure("键不是有效数值");
    return [input.key_type === "number" ? String(Number(key)) : key, value];
  });
}
function sum(items) {
  if (
    !Array.isArray(items) ||
    items.length > 512 ||
    !items.every(Number.isFinite)
  )
    technicalFailure("需要有界的数值样本");
  const total = items.reduce((n, v) => n + v, 0);
  if (!Number.isFinite(total)) technicalFailure("总和超出数值范围");
  return total;
}
function evaluate(transform, input) {
  if (transform === "identity") return input;
  if (transform === "trim" && typeof input === "string") return input.trim();
  if (transform === "sum") return sum(input);
  if (transform !== "group_sum") technicalFailure("不支持的实验方法或输入");
  const rows = groupRows(input);
  if (!rows) return { status: "needs_input" };
  const totals = new Map();
  for (const [key, value] of rows)
    totals.set(key, sum([totals.get(key) ?? 0, value]));
  return { groups: Object.fromEntries(totals) };
}
// A separate reference calculation never reads the prototype's output or
// trusts a supplied "actual"/"passed" value. The verification service repeats
// the candidate calculation and compares both with the frozen expectation.
function reference(transform, input) {
  if (transform === "trim") return input.replace(/^\s+|\s+$/gu, "");
  if (transform === "sum") return input.reduceRight((a, b) => a + b, 0);
  if (transform === "identity") return input;
  const rows = groupRows(input);
  if (!rows) return { status: "needs_input" };
  const keys = [...new Set(rows.map((row) => row[0]))];
  return {
    groups: Object.fromEntries(
      keys.map((key) => [
        key,
        sum(rows.filter((row) => row[0] === key).map((row) => row[1])),
      ]),
    ),
  };
}
export async function runExperiment(service, input, scope) {
  const { transform = "identity", stop_after, cases } = input;
  const verification = service.endsWith(".verification");
  if (
    canonical(cases).length > 65536 ||
    !cases.length ||
    stop_after < 1 ||
    stop_after > 32
  )
    technicalFailure("样例或停止条件超出试验预算");
  const modes =
    transform === "group_sum"
      ? [
          ...new Set(
            cases
              .filter((row) => !row.input?.source_lost)
              .map((row) => row.input.key_type),
          ),
        ]
      : [];
  if (modes.length > 1) technicalFailure("同一试验不能混用多种键解释");
  const recipe = {
    runtime: "isolated-js-v1",
    transform,
    key_type: modes[0] ?? null,
    ...scope,
  };
  const candidate_sha256 = await digest({
    recipe,
    implementation: [evaluate, groupRows, sum].map(String),
  });
  if (verification && input.candidate_sha256 !== candidate_sha256)
    technicalFailure("独立验证须绑定相同问题、模型、依赖和实验方法");
  const outcomes = [];
  for (const [index, item] of cases.slice(0, stop_after).entries()) {
    const actual = evaluate(transform, item.input);
    const expected = item.expected;
    const verified =
      !verification ||
      canonical(actual) === canonical(reference(transform, item.input));
    outcomes.push({
      index,
      expected,
      actual,
      passed: verified && canonical(actual) === canonical(expected),
    });
  }
  const unexpected = outcomes.filter((row) => !row.passed);
  const unverified = cases.length - outcomes.length;
  const conclusion = unexpected.length
    ? "refuted"
    : unverified
      ? "insufficient"
      : "supported";
  const findings = unexpected.map(
    (row) => "样例 " + (row.index + 1) + " 的实际结果与预期不一致。",
  );
  if (modes.length || transform === "group_sum")
    findings.push("原始键缺失时无法可靠还原，须要求提供可信来源。");
  return {
    verdict: conclusion,
    conclusion,
    status: "completed",
    candidate_sha256,
    evidence: [
      {
        recipe,
        algorithm: verification ? "independent_replay" : "prototype",
        input_sha256: await digest(cases),
        stop_after,
        executed: outcomes.length,
        unverified,
        hypothesis: input.hypothesis ?? null,
      },
    ],
    cases: outcomes,
    findings,
    unknowns: unverified ? ["额度内未验证全部样例"] : [],
    limitations: ["只适用于绑定版本和获准样例，技术结论不授予验收或上线权限。"],
    cleanup: { status: "released", scope: "worker-local", retained_files: 0 },
  };
}
