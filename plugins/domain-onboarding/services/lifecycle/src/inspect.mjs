// 阶段 inspect：读原工作流快照，决定下一步（补问、技术探索、审批、委托或交接）。
import { startStudy } from "./study.mjs";

export function inspect(c) {
  const { receipt, s, prefix, produce, stop, wait, text, prompt, transition, gate, formalName, checkTicket, advanceTicket } = c;
  const progress = receipt?.progress;
  s.status = progress?.status ?? "planning";
  s.activity =
    progress?.current?.operation ??
    (s.status === "planning" ? "主管正在规划" : undefined);
  s.role = progress?.current?.role;
  s.waiting =
    progress?.paused || progress?.waiting_recovery
      ? "等待内部恢复"
      : undefined;
  s.milestones =
    progress?.stages?.filter((x) => x.done).map((x) => x.name) ?? [];
  if (["cancelled", "terminated"].includes(s.status))
    return stop("原工作流已停止");
  const active = (receipt.decisions ?? []).filter((d) => d.signed);
  const h1 = active.find((d) => d.kind === "definition");
  s.bindings = receipt.bindings ?? [];
  if (h1 && !h1.authorized && h1.mode !== "direct") {
    // A newly signed definition replaces the one a live delegation was
    // issued for: stop that delegation first, so the old authority
    // cannot outlive the rework while the new one is being requested.
    const superseded = s.definition && s.definition.proof !== h1.proof;
    s.definition = h1;
    if (superseded && s.ticket) {
      s.delivered = null;
      s.adopted = null;
      return produce(
        "stopping",
        transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
        "核对原委托停止状态",
      );
    }
    if (s.declined === h1.proof)
      return wait("授权已退回，等待负责人核对当前定义", 30);
    if (!s.bindings.includes(prefix + formalName))
      return (receipt.stale_bindings ?? []).includes(prefix + formalName)
        ? wait("软件开发包已重装，等待重新授权服务绑定", 15, {
            waiting_for:
              "在工作流 implement 步骤的「研发委托授权」面板点击一键重新授权（原绑定指向重装前的包）",
          })
        : wait("等待运营方配置正式研发授权范围", 15, {
            waiting_for:
              "需要由管理员将依赖服务 " +
              prefix +
              formalName +
              " (v1) 绑定到目标软件开发项目",
          });
    return gate(h1, true);
  }
  // The workflow supervisor can reopen a failed agent step under the
  // existing recovery budget. Do not race it, duplicate it or retry a
  // side effect from this service. No resolution is implied by timeout.
  if (["failed", "needs_reconciliation"].includes(s.status)) {
    s.recoveryChecks = (s.recoveryChecks ?? 0) + 1;
    if (s.recoveryChecks <= 6 && s.status === "failed")
      return wait("原步骤未完成，等待主管恢复", 10);
    return wait("步骤执行中断", 30, {
      waiting_for: "在工作流程中点击「重试此步骤」，继续本次申请",
    });
  }
  s.recoveryChecks = 0;
  if (s.definition && s.definition.proof !== h1?.proof) {
    s.definition = null;
    s.delivered = null;
    s.adopted = null;
    if (s.ticket)
      return produce(
        "stopping",
        transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
        "核对原委托停止状态",
      );
  }
  if (s.ticket) return advanceTicket();
  if (receipt.questions?.length) {
    s.question = receipt.questions[0];
    const text = s.question.text ?? "请补充有关材料或说明";
    const marker = /^@study(?=\s|\{|$)/u.exec(text.trimStart());
    if (marker)
      return startStudy(c, text.trimStart().slice(marker[0].length).trim());
    return prompt("response", text, [], {
      binding: "respond",
      proof: s.question.proof,
    });
  }
  const pending = receipt.decisions.find(
    (d) => d.status === "waiting_confirmation" && !d.signed,
  );
  if (pending) {
    if (pending.scope_valid === false)
      return gate(pending, false, "试点范围与本次申请不一致，请退回更正。");
    if (pending.audit_ready === false)
      return gate(
        pending,
        false,
        "当前审批稿未通过独立核对，请退回重新设计和复核。" +
          (pending.audit_reason
            ? "未通过的原因：" + pending.audit_reason
            : ""),
      );
    if (s.studies.some((q) => q.open))
      return gate(
        pending,
        false,
        "存在尚未处置的技术问题，请退回分析师核对。",
      );
    if (
      pending.kind !== "definition" &&
      h1?.mode === "delegated" &&
      !s.delivered
    ) {
      s.definition = h1;
      return checkTicket();
    }
    if (pending.kind === "definition") {
      if (!pending.contract || pending.model_revision < s.model_revision)
        return gate(pending, false, "草案未覆盖最新技术结论，请退回更新。");
      s.model_revision = pending.model_revision;
      s.changes = pending.document.content.changes ?? s.changes;
    }
    return gate(pending);
  }
  if (!h1) return wait(progress ? "需求调研与独立复核" : "主管正在规划", 5);
  s.definition = h1;
  const job = receipt.jobs?.find(
    (j) => !["rolled_back", "cancelled"].includes(j.state),
  );
  if (
    !job &&
    active.some((d) => d.kind === "release") &&
    receipt.jobs?.some((j) => j.state === "rolled_back")
  )
    return wait("试点已回退，等待核对发布方案", 15, {
      release_status: "rolled_back",
      waiting_for: "尚未交接，可联系负责人处理或取消申请",
    });
  if (job) {
    if (job.state === "handed_over" && s.status === "completed") {
      if (
        !job.first ||
        !job.sha256 ||
        !job.digest ||
        !job.release_id ||
        job.service !== h1.contract.service ||
        job.service_version !== h1.contract.version ||
        !["definition", "acceptance", "release"].every(
          (kind) => active.filter((d) => d.kind === kind).length === 1,
        ) ||
        (h1.mode === "delegated" &&
          s.delivered?.archive_sha256 !== job.digest)
      )
        return stop("实际交付记录缺少签署或首单凭据");
      s.activity = "handover";
      const { business_id, service, version, first_use } = h1.contract;
      s.result = {
        business_id,
        package_version: job.version ?? s.delivered?.version,
        package_digest: job.digest,
        services: [{ id: service, version }],
        deployment_ref: job.release_id,
        first_use_ref: job.first,
        instructions: first_use,
      };
      if (!s.result.package_version) return wait("核对已安装版本");
      return produce(
        "handover",
        {
          kind: "file",
          name: "handover.json",
          content: {
            ...s.result,
            first_sha256: job.sha256,
            decisions: active.map(({ kind, proof }) => ({ kind, proof })),
          },
        },
        "封存交接回执",
      );
    }
    return wait(
      {
        awaiting_first: "等待试点首单",
        awaiting_discovery: "已完成首单，等待网站确认可用服务",
        handed_over: "等待独立核对首单",
        blocked: "发布中断，可在发布记录中恢复",
        rolling_back: "核对回退结果",
      }[job.state] ?? "正在受管发布",
      6,
      {
        release_status: job.state,
        service: h1.contract.service,
        version: h1.contract.version,
      },
    );
  }
  if (h1.mode === "direct") return wait("根据已签定义装配并试装");
  return advanceTicket();
}
