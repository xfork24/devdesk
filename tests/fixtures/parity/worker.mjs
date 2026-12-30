// One package for the comparison of both hosts. The first word of the title says what happens.
const parity = handlers["intake-register.register"];
// `progress` tells both hosts where the handler is, so their records name the same steps.
const at = (phase, effect, kept = {}) => ({
  state: { ...kept, phase },
  progress: { phase },
  effect,
});
const edge = { call_key: "check", call_revision: 1 };

const check = (call_key, title) => ({
  call_key,
  call_revision: 1,
  service: "intake-register.checker",
  version: 1,
  input: { title },
  interaction_mode: "none",
  budget: 1,
});

handlers["intake-register.checker"] = ({ input }) => {
  if (input.title === "refuse")
    throw Object.assign(new Error("标题没有通过核对"), { code: "title_refused" });
  return at("done", { kind: "complete", files: [], result: { checked: input.title.length } });
};

// Three children at once. One is refused, and the parent completes with the others.
const several = ({ state, receipt }) => {
  const adopt = (call_key) => ({ kind: "adopt", call_key, call_revision: 1, files: [] });
  switch (state?.phase) {
    case undefined:
      return at("called", {
        kind: "call",
        until: "all",
        calls: [
          check("long", "abc"),
          { ...check("bad", "refuse"), required: false },
          check("short", "d"),
        ],
      });
    case "called": {
      const told = receipt.calls.map((one) => ({
        key: one.call_key,
        revision: one.call_revision,
        status: one.status,
        code: one.error_code,
        handler: one.handler_code ?? null,
        why: one.error_message ?? null,
      }));
      return at("first", adopt("long"), { told });
    }
    case "first":
      return at("second", adopt("short"), { told: state.told, sum: receipt.result.checked });
    default: {
      const sum = state.sum + receipt.result.checked;
      return at("done", { kind: "complete", files: [], result: { told: state.told, sum } });
    }
  }
};

// One child that is needed is refused. A parent that is told asks once more with other words.
const alone = ({ state, receipt }) => {
  const call = (call_revision, title) => ({
    ...check("check", title),
    call_revision,
    kind: "call",
    files: [],
  });
  if (!state) return at("called", call(1, "refuse"), { back: "called", revision: 1 });
  const child = { call_key: "check", call_revision: state.revision };
  if (state.phase === "looking") return at(state.back, { ...child, kind: "observe" }, state);
  if (state.phase === "adopted")
    return at("done", {
      kind: "complete",
      files: [],
      result: { checked: receipt.result.checked },
    });
  if (receipt.status === "failed")
    return at("again", call(2, "fine"), { back: "again", revision: 2 });
  if (receipt.status === "completed")
    return at("adopted", { ...child, kind: "adopt", files: [] }, state);
  return at("looking", { kind: "wait", seconds: 1 }, state);
};

// The child has ended. The parent refuses its order, or takes a refused child for a good one.
const settled = (verb) => ({ state, receipt }) => {
  if (!state) return at("called", { ...check("check", verb === "naive" ? "refuse" : "fine"), kind: "call", files: [] });
  if (state.phase === "adopted") return at("refused", { kind: "fail", message: "核对之后仍不受理" });
  if (state.phase === "looking") return at("called", { ...edge, kind: "observe" });
  if (!["completed", "failed"].includes(receipt.status))
    return at("looking", { kind: "wait", seconds: 1 });
  return at("adopted", { ...edge, kind: "adopt", files: [] });
};

// Computing, a recognition, a read and a write of state, a private child, a person and a file.
const full = ({ input, state, receipt, files }) => {
  const key = input.title.split(" ")[1];
  switch (state?.phase) {
    case undefined:
      return at("computed", { kind: "continue" }, { sum: [...key].length * 6 });
    case "computed":
      return at(
        "read",
        { kind: "material", operation: "recognize", materials: files.map((f) => f.file_id) },
        { sum: state.sum },
      );
    case "read": {
      const seen = receipt.materials[0].regions[0].text;
      return at("loaded", { kind: "business", operation: "load", key }, { sum: state.sum, seen });
    }
    case "loaded":
      return at(
        "saved",
        {
          kind: "business",
          operation: "save",
          key,
          expected_revision: receipt.revision,
          data: { amount: state.sum },
        },
        { sum: state.sum, seen: state.seen },
      );
    case "saved":
      return at(
        "called",
        { ...check("check", key), kind: "call", files: [] },
        { ...state, saved: receipt.revision },
      );
    case "called":
      if (receipt.status !== "completed")
        return at("looking", { kind: "wait", seconds: 1 }, state);
      return at("adopted", { ...edge, kind: "adopt", files: [] }, state);
    case "looking":
      return at("called", { ...edge, kind: "observe" }, state);
    case "adopted":
      return at("asked", question(["confirm"]), { ...state, checked: receipt.result.checked });
    case "asked":
      return at(
        "written",
        { kind: "file", name: "reading.txt", content: `${state.seen} ${state.sum}` },
        { ...state, answered: receipt.action },
      );
    default: {
      const { phase, ...found } = state;
      return at("done", { kind: "complete", files: [receipt.file_id], result: found });
    }
  }
};

const question = (actions) => ({
  kind: "interaction",
  role: "reviewer",
  actions,
  schema: { type: "object" },
  data: {},
});

// An order at a target outside, then a person.
const order = ({ input, state }) => {
  if (state?.phase === "ordered") return at("asked", question(["confirm"]));
  if (state) return at("done", { kind: "complete", files: [], result: { title: "order" } });
  return at("ordered", {
    kind: "transaction",
    operation: "sell",
    key: input.order,
    units: 1,
    expires_at: input.deadline,
    payload: {
      order: input.order,
      amount: 1,
      changes: [{ resource: input.order, expected: 1, delta: -1 }],
    },
  });
};

// A workbook made by the platform, then handed over.
const sheets = [{ name: "登记", columns: ["编号", "数量"], rows: [["0821", 3], ["=1+1", null]] }];
const table = ({ state, receipt }) =>
  state
    ? at("done", { kind: "complete", files: [receipt.output.file_id], result: { rows: receipt.sheets[0].rows } })
    : at("made", { kind: "material", operation: "workbook", filename: "登记.xlsx", materials: [], workbook: { sheets } });

handlers["intake-register.register"] = (args) => {
  const [verb] = args.input.title.split(" ");
  if (verb === "table") return table(args);
  if (verb === "full") return full(args);
  if (verb === "order") return order(args);
  if (verb === "several") return several(args);
  if (verb === "alone") return alone(args);
  if (verb === "late" || verb === "naive") return settled(verb)(args);
  if (verb === "decide") {
    if (!args.state)
      return at("asked", question(["confirm", "reject"]));
    if (args.receipt.action === "reject")
      return at("refused", { kind: "fail", message: "复核人拒绝了来件" });
  }
  if (verb === "undeclared")
    return at("done", { kind: "business", operation: "burn", key: "k" });
  return parity(args);
};
