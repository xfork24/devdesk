// The same aggregate protocol is used by the root and the intermediate checker.
// There are no project ids, credentials, absolute paths or direct RPCs in this reducer.
function checker(root) {
  return ({ request_id, input, files, state, receipt, delegation }) => {
    const s = state ?? {};
    const service = root ? "checklist.check" : "checklist.units";
    const step = (phase, effect, stage) => ({
      state: { ...s, phase },
      effect,
      progress: { stage },
    });
    const work = (operation, input = {}) => ({
      kind: "workflow",
      operation,
      input,
    });
    const edge = (kind, extra = {}) => ({
      kind,
      call_key: "rows",
      call_revision: s.rev ?? 1,
      ...extra,
    });
    const count = (kind, extra = {}) => ({
      kind,
      call_key: "count",
      call_revision: s.countRev ?? 1,
      ...extra,
    });
    const pause = (phase) =>
      step(phase, { kind: "wait", seconds: 1 }, "等待回报");
    const poll = () => step("child", edge("observe"), "核对单位进度");
    const rows = input.rows;
    const test = input.test;
    const startCount = () =>
      count("call", {
        service: "checklist.count",
        version: 1,
        input: { rows, test, revision: s.countRev ?? 1 },
        budget: 1,
        interaction_mode: test === "sign" ? "interactive" : "none",
      });
    switch (s.phase) {
      case undefined:
        if (root) return step("count", startCount(), "生成行数清单");
        return step("prepare", { kind: "continue" }, "检查委托");
      case "count":
        if (test === "conflict")
          return step(
            "end",
            { ...startCount(), input: { rows: [] } },
            "拒绝异参重放",
          );
        if (test === "overdraw")
          return step(
            "end",
            { ...startCount(), call_key: "excess", budget: 65 },
            "预算限制",
          );
        if (test === "extend")
          return step(
            "end",
            { ...startCount(), call_key: "later", deadline: 8100000000000 },
            "期限限制",
          );
        return step("prepare", startCount(), "重放同一调用");
      case "prepare":
        return step(
          "issued",
          work("issue", { data: {}, files: [files[0].file_id] }),
          "封存清单",
        );
      case "issued":
        return step(
          "opened",
          work("launch", { entity_id: receipt.entity_id }),
          "发出原委托",
        );
      case "opened":
        s.root = receipt.execution_id;
        return step("ticket", work("tickets"), "等待委托登记");
      case "waitingTicket":
        return step("ticket", work("tickets"), "查找原票");
      case "ticket": {
        const ticket = receipt.items[0];
        if (!ticket) return pause("waitingTicket");
        return step(
          "child",
          edge("call", {
            service,
            version: 1,
            input: { rows, test },
            budget: root ? 2 : 1,
            interaction_mode: "interactive",
            delegation_id: ticket.delegation_id,
            workflow_id: s.root,
            files: [files[0].file_id],
          }),
          "下达复核",
        );
      }
      case "poll":
        return poll();
      case "countPoll":
        return step("countView", count("observe"), "查看行数");
      case "countView":
        if (receipt.status === "waiting_interaction") {
          const { interaction_id, revision } = receipt.interaction;
          return step(
            "countPoll",
            count("forward", { interaction_id, revision }),
            "核实另一项问题",
          );
        }
        if (receipt.status !== "completed") return pause("countPoll");
        if (test === "revision" && !s.countRev) {
          s.countRev = 2;
          return step("countView", startCount(), "校正行数清单修订");
        }
        return step(
          "countAdopted",
          count("adopt", { files: [receipt.files[0].file_id] }),
          "导出清单",
        );
      case "countAdopted":
        s.file = receipt.files[0].file_id;
        return poll();
      case "child": {
        if (root && !s.file && !["cancel", "withdraw"].includes(test))
          return step("countView", count("observe"), "汇集行数");
        if (receipt.status === "waiting_interaction") {
          const { interaction_id, revision, data } = receipt.interaction;
          if (!root && data.line === 1)
            return step(
              "poll",
              edge("answer", {
                interaction_id,
                revision,
                evidence: "材料表第1行",
                action: "answer",
                answer: { unit: rows[0].unit },
              }),
              "已核实单位",
            );
          if (root && test === "withdraw")
            return step(
              "stopping",
              edge("cancel_call", { reason: "撤回校核" }),
              "撤回校核",
            );
          return step(
            "poll",
            edge("forward", { interaction_id, revision }),
            "等待业务确认",
          );
        }
        if (receipt.status === "completed")
          return step(
            "adopted",
            edge("adopt", { report_digest: receipt.report_digest }),
            "核对回报",
          );
        if (["failed", "cancelled", "blocked"].includes(receipt.status))
          return step("end", { kind: "fail" }, "复核未通过");
        return pause("poll");
      }
      case "checkStop":
        return step("stopping", edge("observe"), "确认停止");
      case "stopping":
        if (receipt.status !== "cancelled") return pause("checkStop");
        return step(
          "end",
          {
            kind: "interaction",
            role: "requester",
            actions: ["answer"],
            schema: { type: "object" },
            data: { question: "已撤回，是否重新发起？" },
          },
          "已撤回单一分支",
        );
      case "adopted":
        s.units = receipt.result.units;
        return step("finish", { kind: "continue" }, "检查原票状态");
      case "finish":
        if (!root && delegation.status !== "reported") return pause("finish");
        return step(
          "done",
          {
            kind: "complete",
            result: { units: s.units },
            files: root ? [s.file] : [],
          },
          "已完成",
        );
      default:
        throw Error("Unexpected checker phase " + s.phase);
    }
  };
}
handlers["checklist.summary"] = checker(true);
handlers["checklist.check"] = checker(false);
handlers["checklist.units"] = ({ input, state, receipt, delegation }) => {
  const ask = (line, units) => ({
    state: { line, units },
    effect: {
      kind: "interaction",
      role: "requester",
      actions: ["answer"],
      relay: true,
      allow_supervisor: line === 1,
      data: { question: "请确认第" + line + "行的单位", line },
      schema: {
        type: "object",
        required: ["unit"],
        properties: { unit: { type: "string", minLength: 1 } },
        additionalProperties: false,
      },
    },
    progress: { stage: "等待第" + line + "行" },
  });
  if (!state) return ask(1, []);
  if (state.line === 1 && input.test === "sign")
    return {
      state: { line: "draft", units: [receipt.answer.unit] },
      effect: { kind: "file", name: "units.txt", content: "箱" },
    };
  if (state.line === "draft")
    return {
      state: { line: 2, units: state.units },
      effect: {
        kind: "interaction",
        role: "approver",
        actions: ["approve"],
        relay: true,
        data: {
          line: 2,
          question: "请核实送审单位",
          file_id: receipt.file_id,
          sha256: receipt.sha256,
        },
        schema: {
          type: "object",
          required: ["unit"],
          properties: { unit: { const: "箱" } },
        },
      },
    };
  if (state.line === 1) return ask(2, [receipt.answer.unit]);
  const units =
    state.line === 2 ? [...state.units, receipt.answer.unit] : state.units;
  if (delegation.status !== "reported")
    return { state: { units }, effect: { kind: "wait", seconds: 1 } };
  return {
    state: { units },
    effect: { kind: "complete", result: { units }, files: [] },
  };
};
handlers["checklist.count"] = ({ input, state, receipt }) => {
  if (!state && input.test === "sign")
    return {
      state: { question: true },
      effect: {
        kind: "interaction",
        role: "requester",
        relay: true,
        actions: ["answer"],
        data: { question: "核实行数", line: 0 },
        schema: {
          type: "object",
          required: ["count"],
          properties: { count: { const: 2 } },
        },
      },
    };
  if (["cancel", "withdraw"].includes(input.test))
    return { state: {}, effect: { kind: "wait", seconds: 30 } };
  if (!state || state.question)
    return {
      state: {},
      effect: {
        kind: "file",
        name: "count.txt",
        content: String(
          input.test === "revision" && input.revision === 1
            ? 0
            : input.rows.length,
        ),
      },
    };
  return {
    state: {},
    effect: {
      kind: "complete",
      result: { count: input.rows.length },
      files: [receipt.file_id],
    },
  };
};
