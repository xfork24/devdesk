// Appended to the SDK's isolated runtime. The workflow's input must be a stored letter.
const save = handlers["intake-register.save"];
handlers["intake-register.save"] = (input, core) => {
  if (!core.entities.some(({ data }) => data.title === input.title))
    throw Object.assign(new Error("来件不存在"), { code: "unknown_letter" });
  return save(input);
};
handlers["intake-register.register"] = ({ mode, input, state, receipt }) => {
  const { title } = input;
  if (mode === "none" && title === "file-parity") {
    if (!state) {
      return {
        state: { stage: "write" },
        effect: { kind: "wait", seconds: 1 },
      };
    }
    if (state.stage === "write") {
      return {
        state: { stage: "deliver" },
        effect: { kind: "file", name: "title.txt", content: "来件登记" },
      };
    }
    return {
      state: { stage: "done" },
      effect: {
        kind: "complete",
        files: [receipt.file_id],
        result: { title, confirmed: false },
      },
    };
  }
  if (!state && mode === "interactive")
    return {
      state: { stage: "verify" },
      effect: {
        kind: "interaction",
        role: "reviewer",
        actions: ["confirm"],
        data: { title },
        schema: { type: "object" },
      },
    };
  if (mode === "interactive" && receipt?.action !== "confirm")
    throw Object.assign(new Error("来件未经确认"), { code: "unconfirmed" });
  return {
    state: { stage: "done" },
    effect: {
      kind: "complete",
      files: [],
      result: { title, confirmed: mode === "interactive" },
    },
  };
};
