// 办结时一起提交的业务写入（complete.state）。规则与 crates/core/src/service_runtime/completion.rs 相同：
// 写入、交付文件和办结一起生效，任何一项的修订已变化时一样都不发生。
const FIELDS = ["operation", "key", "data", "expected_revision"];
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

function writeProblems(item, contract) {
  if (!isObject(item)) return ["须为对象"];
  const problems = Object.keys(item).filter((name) => !FIELDS.includes(name)).map((name) => `不接受字段 ${name}`);
  const rule = contract?.operations?.[item.operation];
  if (typeof item.operation !== "string" || !item.operation) problems.push("需要 operation");
  else if (contract && !rule) problems.push(`用到契约没有声明业务操作 ${item.operation}`);
  else if (rule && (rule.effect !== "state_put" || rule.target !== "domain.entity.put"))
    problems.push(`的 ${item.operation} 不是写入业务状态的操作（state_put，command/domain.entity.put）`);
  if (typeof item.key !== "string" || !item.key.trim() || [...item.key].length > 128)
    problems.push("需要 1 至 128 个字符的 key");
  if (!isObject(item.data)) problems.push("的 data 须为对象");
  if (!Number.isInteger(item.expected_revision) || item.expected_revision < 0)
    problems.push("需要 expected_revision（state_get 读到的 revision，没有记录时为 0）");
  return problems;
}

export function completionStateProblems({ state, on_conflict, publish_key }, contract) {
  const problems = [];
  if (on_conflict !== undefined && on_conflict !== "receipt") problems.push("complete.on_conflict 只能是 receipt");
  if (state === undefined || state === null) return problems;
  if (!Array.isArray(state)) return [...problems, "complete.state 须为数组"];
  if (!state.length) return problems;
  if (publish_key !== undefined) problems.push("complete.state 不能和 publish_key 一起使用");
  const allowed = contract?.resources?.execution_v1?.effects;
  if (Array.isArray(allowed) && !allowed.includes("business"))
    problems.push("complete.state 需要契约的 execution_v1.effects 声明 business");
  const seen = new Set();
  state.forEach((item, i) => {
    problems.push(...writeProblems(item, contract).map((text) => `complete.state 第 ${i + 1} 项${text}`));
    if (seen.has(item?.key)) problems.push(`complete.state 重复写入 ${item.key}，同一个 key 只能写一次`);
    seen.add(item?.key);
  });
  return problems;
}

// 下一份回执说明这次办结没有发生。
export const conflicted = (effect, receipt) =>
  effect.kind === "complete" && Array.isArray(effect.state) && effect.state.length > 0 && receipt?.conflict === true;

// 冲突回执只给要求了它的处理器，列出的须是这一步要写的内容。
export function conflictProblems(effect, { conflicts } = {}) {
  const problems = effect.on_conflict === "receipt" ? []
    : ['只有 complete 附带 on_conflict: "receipt" 时才返回冲突回执，否则平台直接结束请求'];
  const planned = (one) => effect.state?.some((item) => item.operation === one.operation && item.key === one.key);
  if (conflicts !== undefined && (!conflicts.length || !conflicts.every(planned)))
    problems.push("conflicts 须列出至少一项本步骤写入的 operation 和 key");
  return problems;
}
