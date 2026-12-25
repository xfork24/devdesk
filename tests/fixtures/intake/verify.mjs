// Reuse the original reviewer as an internal dependency of a separate project.
const verifyTitle = handlers["intake-register.register"];
handlers["intake-register.verify"] = (args) => {
  const response = verifyTitle(args);
  if (response.effect.kind === "interaction") response.effect.relay = true;
  return response;
};
handlers["intake-register.register"] = ({ input, state, receipt }) => {
  const edge = { call_key: "review", call_revision: 1 };
  const step = (phase, effect) => ({ state: { phase }, effect });
  if (!state)
    return step("check", {
      ...edge,
      kind: "call",
      service: "intake-register.verify",
      version: 1,
      input,
      interaction_mode: "interactive",
      budget: 1,
    });
  if (state.phase === "done")
    return step("finished", {
      kind: "complete",
      files: [],
      result: receipt.result,
    });
  if (state.phase === "poll")
    return step("check", { ...edge, kind: "observe" });
  if (receipt.status === "completed")
    return step("done", { ...edge, kind: "adopt", files: [] });
  if (receipt.interaction) {
    const { interaction_id, revision } = receipt.interaction;
    return step("poll", { ...edge, kind: "forward", interaction_id, revision });
  }
  return step("poll", { kind: "wait", seconds: 1 });
};
