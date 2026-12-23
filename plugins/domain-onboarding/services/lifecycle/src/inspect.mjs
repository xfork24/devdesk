// 阶段 inspect：读原工作流快照，决定下一步（补问、技术探索、审批、委托或交接）。
import { startStudy } from "./study.mjs";

const kinds = { definition: "H1", acceptance: "H2", release: "H3" };

// 主管此刻是否还会处理原工作流。不靠等待次数推断。
function managed(controller) {
  return (
    controller?.status === "active" &&
    controller.run_state !== "needs_attention"
  );
}

// 原步骤失败或结果未知。主管在处理就等它的下一个状态；主管已停下时说明停因和恢复入口。
function interrupted(c) {
  const { receipt, s, wait } = c;
  const { controller } = receipt;
  // 主管清单里已没有它能做的动作时，写明在等什么，不说成正在恢复。
  const others =
    controller?.turn === "others" ? controller.waiting?.[0]?.missing : undefined;
  if (managed(controller))
    return wait(
      s.status !== "failed"
        ? "正在核对结果未知的操作"
        : others
          ? "原步骤未完成，正在等" + others
          : "原步骤未完成，主管正在恢复",
    );
  if (controller)
    return wait("主管已停下，等待恢复", 600, {
      person: true,
      waiting_for:
        "请在主管页恢复主管，原步骤会从断点继续" +
        (controller.reason ? "。停因：" + controller.reason : ""),
    });
  return wait("步骤执行中断", 600, {
    person: true,
    waiting_for: "本流程没有主管，请在工作流程中处理未完成的步骤后继续",
  });
}

// 分析师没有得到支持结论的技术问题，如实写给审批人，由其决定是否接受。
function unsettled(studies) {
  const open = studies.filter((q) => q.open).map((q) => q.question);
  return open.length
    ? "以下技术问题没有得到支持的结论，接纳即表示接受这些限制：" +
        open.join("；") +
        "。"
    : "";
}

export function inspect(c) {
  const { receipt, s, prefix, produce, stop, wait, work, prompt, transition, gate, formalName, checkTicket, advanceTicket } = c;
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
      return wait("授权已退回，等待负责人核对当前定义", 60, { person: true });
    if (!s.bindings.includes(prefix + formalName))
      return (receipt.stale_bindings ?? []).includes(prefix + formalName)
        ? wait("软件开发包已重装，等待重新授权服务绑定", 15, {
            person: true,
            waiting_for:
              "在工作流 implement 步骤的「研发委托授权」面板点击一键重新授权（原绑定指向重装前的包）",
          })
        : wait("等待运营方配置正式研发授权范围", 15, {
            person: true,
            waiting_for:
              "需要由管理员将依赖服务 " +
              prefix +
              formalName +
              " (v1) 绑定到目标软件开发项目",
          });
    // Accepting H1 granted the default scope; only a wider one is asked for.
    if (h1.development_granted)
      return produce(
        "applied",
        work("authorize", { proof: h1.proof, service: prefix + formalName }),
        "按 H1 接纳登记默认范围的研发授权",
      );
    return gate(h1, { authorization: true });
  }
  // The manager reopens a failed step under its recovery budget. Do not race
  // it or repeat a side effect from this service: wait for its next state.
  if (["failed", "needs_reconciliation"].includes(s.status))
    return interrupted(c);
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
    if (
      pending.kind !== "definition" &&
      h1?.mode === "delegated" &&
      !s.delivered
    ) {
      s.definition = h1;
      return checkTicket();
    }
    if (pending.kind === "definition") {
      if (!pending.contract || pending.model_revision < s.model_revision) {
        // Nobody can accept a draft older than the last technical finding.
        if (s.outdated === pending.proof)
          return wait("签署稿落后于最新技术结论，主管正在安排更新");
        s.outdated = pending.proof;
        return produce(
          "applied",
          work("askManager", {
            message:
              "H1 签署稿的 model_revision 是 " +
              pending.model_revision +
              "，最新技术结论是第 " +
              s.model_revision +
              " 版。请退回设计步骤按最新结论更新后重新复核，不要提交审批。",
          }),
          "签署稿落后于最新技术结论，已请主管安排更新",
        );
      }
      s.model_revision = pending.model_revision;
      s.changes = pending.document.content.changes ?? s.changes;
    }
    return gate(pending, {
      note: pending.kind === "definition" ? unsettled(s.studies) : "",
    });
  }
  const held = receipt.held?.[0];
  if (held)
    return wait(
      `${kinds[held.kind]} ${held.reason}`,
      60,
      { held: receipt.held },
    );
  if (!h1) return wait(progress ? "需求调研与独立复核" : "主管正在规划");
  s.definition = h1;
  const job = receipt.jobs?.find(
    (j) => !["rolled_back", "cancelled"].includes(j.state),
  );
  if (
    !job &&
    active.some((d) => d.kind === "release") &&
    receipt.jobs?.some((j) => j.state === "rolled_back")
  )
    return wait("试点已回退，等待核对发布方案", 60, {
      person: true,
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
        awaiting_review: "首单答复与签署不同，等待交接步骤核对",
        handed_over: "等待独立核对首单",
        blocked: "发布中断，可在发布记录中恢复",
        rolling_back: "核对回退结果",
      }[job.state] ?? "正在受管发布",
      60,
      {
        // The first order and its discovery are the pilot's to do.
        person: ["awaiting_first", "awaiting_discovery", "blocked"].includes(
          job.state,
        ),
        release_status: job.state,
        service: h1.contract.service,
        version: h1.contract.version,
      },
    );
  }
  if (h1.mode === "direct") return wait("根据已签定义装配并试装");
  return advanceTicket();
}
