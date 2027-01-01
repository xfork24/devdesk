// 每一步 effect 之后交给处理器的回执格式，表在同目录的 receipt-shapes.json。
// 编写规则里的说明由这里核对，测试夹具由这里校验：夹具写了平台不会返回的回执，
// 本地测试就会报错，不会等到平台试运行才发现。Host 的测试用同一张表核对真实回执。
import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import { conflictProblems } from "./completion-state.mjs";

export const RECEIPT_SHAPES = JSON.parse(
  readFileSync(new URL("./receipt-shapes.json", import.meta.url), "utf8"),
);
export const MATERIAL_RECEIPTS = RECEIPT_SHAPES.material;
// 服务间调用的六种 effect 都返回同一份调用状态。
const CALLS = new Set(["call", "observe", "adopt", "cancel_call", "answer", "forward"]);

const isObject = (value) => Boolean(value) && typeof value === "object" && !Array.isArray(value);
const SCALAR = {
  text: (value) => typeof value === "string",
  number: (value) => typeof value === "number" && Number.isFinite(value),
  boolean: (value) => typeof value === "boolean",
  object: isObject,
  null: (value) => value === null,
};

function compare(shape, value, at) {
  if (typeof shape === "string") {
    if (shape.startsWith("#")) return compare(RECEIPT_SHAPES.parts[shape.slice(1)], value, at);
    const nullable = shape.endsWith("?");
    const type = nullable ? shape.slice(0, -1) : shape;
    if (type === "any" || (nullable && value === null) || SCALAR[type](value)) return [];
    return [`${at} 应为 ${type}${nullable ? " 或 null" : ""}`];
  }
  if (Array.isArray(shape)) {
    if (!Array.isArray(value)) return [`${at} 应为数组`];
    if (shape.length > 1 && value.length !== shape.length) return [`${at} 应有 ${shape.length} 项`];
    return value.flatMap((item, i) => compare(shape[shape.length > 1 ? i : 0], item, `${at}[${i}]`));
  }
  if (!isObject(value)) return [`${at} 应为对象`];
  return Object.entries(value).flatMap(([key, item]) =>
    Object.hasOwn(shape, key) && key !== "$open"
      ? compare(shape[key], item, `${at}.${key}`)
      : shape.$open ? [] : [`${at} 没有 ${key} 字段`]);
}

// 这一步的名称和回执格式。业务和流程操作按契约 operations 里的声明确定，
// 没有契约可查时不核对。
function expected(effect, contract) {
  const { kind } = effect;
  if (kind === "material") return [effect.operation, MATERIAL_RECEIPTS[effect.operation]];
  if (effect.calls && (kind === "call" || kind === "observe")) return [`${kind} calls`, RECEIPT_SHAPES.effects.calls];
  if (CALLS.has(kind)) return [kind, RECEIPT_SHAPES.effects.call];
  if (kind === "transaction") {
    // 开发 Host 的本地库存原子组在审批后返回库存结果，其他事务返回每一项的生效证据。
    const { target, mode, saga } = contract?.transactions?.[effect.operation] ?? {};
    const name = target === "local.inventory" && mode === "atomic" && !saga ? `${kind} ${target}` : kind;
    return [name, RECEIPT_SHAPES.effects[name]];
  }
  if (kind !== "business" && kind !== "workflow") return [kind, RECEIPT_SHAPES.effects[kind]];
  const declared = contract?.operations?.[effect.operation];
  if (!declared) return [effect.operation, undefined];
  if (kind === "workflow") {
    // 没有绑定的流程操作原样返回所调平台方法的结果。
    const binding = declared.fixed?.binding;
    return [binding ?? declared.target, RECEIPT_SHAPES.workflow[binding] ?? { $open: true }];
  }
  const { business } = RECEIPT_SHAPES;
  const named = `${declared.effect} ${declared.target}`;
  return business[named] ? [named, business[named]] : [declared.effect, business[declared.effect]];
}

// 每一项都足额生效后平台才继续，所以回执与提交的各项一一对应，数量相同。
// 契约声明 on_refused 为 continue 时，被拒的项带 refused，数量为 0，但至少要有一项生效。
function settledProblems(effect, receipt, contract) {
  if (receipt.items === undefined) return [];
  const planned = effect.items ?? [effect];
  if (receipt.items.length !== planned.length)
    return [`提交了 ${planned.length} 项，回执有 ${receipt.items.length} 项`];
  const goesOn = contract?.transactions?.[effect.operation]?.saga?.on_refused === "continue";
  if (receipt.items.some((item) => item.refused) && !goesOn)
    return ['契约没有声明 on_refused: "continue"，有一项被拒时整单停止，处理器收不到回执'];
  if (receipt.items.length && receipt.items.every((item) => item.refused))
    return ["全部被拒时整单停止，处理器收不到回执"];
  return receipt.items.flatMap(({ units, refused }, i) => refused
    ? (units ?? 0) === 0 ? [] : [`第 ${i + 1} 项被拒，units 应为 0`]
    : units === undefined || units === planned[i].units ? [] : [`第 ${i + 1} 项的 units 应为 ${planned[i].units}`]);
}

// 列出几个子请求的一步，回执按同样的顺序逐项给出，而且等的条件已经满足。
const RESTS = new Set(["completed", "failed", "cancelled", "waiting_interaction"]);
function gatheredProblems(effect, receipt) {
  const rows = receipt.calls ?? [];
  const same = (one, i) => one.call_key === effect.calls[i]?.call_key && one.call_revision === effect.calls[i]?.call_revision;
  if (rows.length !== effect.calls.length || !rows.every(same))
    return ["calls 须与这一步列出的子请求逐项对应，顺序相同"];
  const rested = rows.filter((one) => RESTS.has(one.status)).length;
  return effect.until === "first"
    ? rested ? [] : ["until 为 first 时，至少一个子请求已结束或在等人"]
    : rested === rows.length ? [] : ["每个子请求都结束或在等人之后，处理器才收到回执"];
}

// 夹具可以只写处理器用到的字段；写出的字段必须是平台真会返回的，类型也要一致。
// previous 是上一步的回执：等待不产生新回执，处理器看到的仍是它。
export function receiptProblems(effect, receipt, contract = null, previous = null) {
  if (!effect) return [];
  if (effect.kind === "wait")
    return isDeepStrictEqual(receipt, previous) ? [] : ["wait 不产生新回执，应与等待前那一步的回执相同"];
  const [name, shape] = expected(effect, contract);
  if (!shape) return [];
  const problems = compare(shape, receipt, "receipt");
  if (effect.calls && !problems.length) problems.push(...gatheredProblems(effect, receipt));
  if (name === "state_put" && receipt?.conflict !== undefined && effect.on_conflict !== "receipt")
    problems.push('只有写操作附带 on_conflict: "receipt" 时才返回冲突回执，否则平台直接结束本步骤');
  if (name === "complete" && !problems.length) problems.push(...conflictProblems(effect, receipt));
  if (name === "transaction" && !problems.length) problems.push(...settledProblems(effect, receipt, contract));
  if (!problems.length) return [];
  const fields = isObject(shape) ? Object.keys(shape).filter((key) => key !== "$open").join("、") : "";
  return [...problems, `${name} 的真实回执${fields ? `字段：${fields}` : `应为 ${shape}`}`];
}
