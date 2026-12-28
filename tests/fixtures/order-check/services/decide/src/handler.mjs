// 核对一张订单。三项核对各是一个内部服务，由 plan 决定怎样调用：
//   together  同时开始，全部有了结论再决定
//   first     同时开始，用最先通过的一项，其余取消
//   in_turn   依次进行，没有通过的一项更正后再做一次
// 某一项没有通过不会使订单失败，由本服务决定怎么办。
const NAMES = ["stock", "price", "credit"];

const edge = (name, revision = 1) => ({ call_key: name, call_revision: revision });

const call = (input, name, revision) => ({
  ...edge(name, revision),
  service: `order-check.${name}`,
  version: 1,
  required: false,
  budget: 1,
  interaction_mode: (input.ask ?? []).includes(name) ? "interactive" : "none",
  input: {
    order: input.order,
    work_ms: input.work_ms?.[name] ?? 0,
    wait_seconds: input.wait_seconds?.[name] ?? 0,
    refuse: revision === 1 && (input.refuse ?? []).includes(name),
    ask: (input.ask ?? []).includes(name),
  },
});

const told = ({ status, error_code, handler_code, error_message }) => ({ status, error_code, handler_code, error_message });

function several({ input, state, receipt }) {
  const { checks } = state;
  const step = (phase, effect, more = {}) => ({ state: { ...state, ...more, phase }, effect });
  const wait = (names, until, more) =>
    step("gathered", { kind: "observe", until, calls: names.map((name) => edge(name)) }, more);
  const finish = (all) => {
    const passed = NAMES.filter((name) => all[name]?.result);
    return step("done", { kind: "complete", files: [], result: { accepted: passed.length === NAMES.length, passed, checks: all } });
  };
  const adopt = (names, all) =>
    names.length
      ? step("adopting", { kind: "adopt", ...edge(names[0]), files: [] }, { checks: all, rest: names.slice(1) })
      : finish(all);
  switch (state.phase) {
    case "asked":
      return wait(NAMES, "all");
    case "adopting": {
      const all = { ...checks, [receipt.call_key]: { status: receipt.status, result: receipt.result } };
      return adopt(state.rest, all);
    }
    case "dropping": {
      const [name, ...rest] = state.rest;
      return name
        ? step("dropping", { kind: "cancel_call", ...edge(name), reason: "已有一项通过" }, { rest })
        : wait(NAMES, "all");
    }
  }
  const asking = receipt.calls.find((one) => one.status === "waiting_interaction");
  if (asking) {
    const { interaction_id, revision } = asking.interaction;
    return step("asked", { kind: "forward", ...edge(asking.call_key), interaction_id, revision });
  }
  const all = { ...checks };
  for (const one of receipt.calls) all[one.call_key] = told(one);
  // 取消时可能刚好已经完成。取消过的不能再采纳。
  const passed = receipt.calls
    .filter((one) => one.status === "completed" && !state.dropped?.includes(one.call_key))
    .map((one) => one.call_key);
  if (input.plan === "first" && !state.dropped) {
    const left = receipt.calls.filter((one) => !["completed", "failed", "cancelled"].includes(one.status));
    if (!passed.length && left.length) return wait(left.map((one) => one.call_key), "first", { checks: all });
    const dropped = left.map((one) => one.call_key);
    return step("dropping", { kind: "continue" }, { rest: dropped, dropped });
  }
  return adopt(passed, all);
}

function inTurn({ input, state, receipt }) {
  const { at, revision, checks, phase } = state;
  const name = NAMES[at];
  const step = (next, effect) => ({ state: { ...state, ...next }, effect });
  if (phase === "adopting") {
    const all = { ...checks, [name]: { status: receipt.status, revision, result: receipt.result } };
    if (at + 1 === NAMES.length)
      return step({ phase: "done" }, { kind: "complete", files: [], result: { accepted: true, passed: NAMES, checks: all } });
    return step({ phase: "called", at: at + 1, revision: 1, checks: all }, { kind: "call", ...call(input, NAMES[at + 1], 1) });
  }
  if (phase === "waiting") return step({ phase: "called" }, { kind: "observe", ...edge(name, revision) });
  if (receipt.status === "completed")
    return step({ phase: "adopting" }, { kind: "adopt", ...edge(name, revision), files: [] });
  if (receipt.status === "failed" && revision === 1)
    return step({ revision: 2 }, { kind: "call", ...call(input, name, 2) });
  return step({ phase: "waiting" }, { kind: "wait", seconds: 1 });
}

function decide(args) {
  const { input, state } = args;
  if (state) return input.plan === "in_turn" ? inTurn(args) : several(args);
  if (input.plan === "in_turn")
    return { state: { phase: "called", at: 0, revision: 1, checks: {} }, effect: { kind: "call", ...call(input, NAMES[0], 1) } };
  return {
    state: { phase: "gathered", checks: {} },
    effect: {
      kind: "call",
      until: input.plan === "first" ? "first" : "all",
      calls: NAMES.map((name) => call(input, name, 1)),
    },
  };
}

export const handlers = { "order-check.decide": decide };
