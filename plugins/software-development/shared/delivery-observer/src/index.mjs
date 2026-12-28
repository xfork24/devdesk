// 三个受托交付服务（package-delivery、package-change、package-repair）的共同实现：
// 只观察 Host 提供的正式委托，不自己创建、签署或合入 Feature。
const refuse = (code, message) => Object.assign(new Error(message), { code });

// The Host supplies the authoritative, freshly checked original ticket.
// No child service is allowed to create, sign for or merge a Feature itself.
export function observeDelivery(service) {
  return ({ delegation, mode }) => {
    if (
      !delegation ||
      delegation.service !== service ||
      !delegation.delegation_id
    )
      throw refuse("invalid_delegation", "缺少本次服务的正式委托");
    const {
      delegation_id,
      status,
      report_digest,
      target_owner,
      target_root,
      report,
      question,
    } = delegation;
    const state = { delegation_id, status, revision: delegation.revision };
    const progress = { stage: "研发受理", status, ...delegation.progress };
    if (status === "waiting_input" && question?.id && mode === "interactive")
      return {
        state,
        progress: { stage: "研发需要补充事实" },
        effect: {
          kind: "interaction",
          relay: true,
          allow_supervisor: question.allow_supervisor === true,
          role: "requester",
          actions: ["answer"],
          data: {
            question_id: question.id,
            question: question.text,
            ...(question.allow_supervisor === true && question.reference
              ? { signed_fact: {
                  reference: question.reference,
                  definition: question.definition,
                  delegation_id,
                  request_key: delegation.request_key,
                  request_revision: delegation.request_revision,
                } }
              : {}),
          },
          schema: {
            type: "object",
            additionalProperties: false,
            required: ["input"],
            properties: {
              input: { type: "string", pattern: "\\S", maxLength: 8192 },
              intent: { enum: ["supplement", "change_requirements"] },
            },
          },
        },
      };
    if (["cancelled", "rejected", "failed", "expired"].includes(status))
      return {
        state,
        progress,
        effect: {
          kind: "fail",
          message: "本次研发委托未完成，请重试或重新授权",
        },
      };
    if (status === "reported")
      return {
        state,
        progress: { stage: "等待主管核对并签收", status, report_digest },
        effect: { kind: "wait", until: "delegation", seconds: 300 },
      };
    if (status !== "accepted")
      return {
        state,
        progress: {
          ...progress,
          stage:
            progress.status === "needs_reconciliation"
              ? "研发步骤中断，可在工作流程中重试"
              : status === "blocked" || progress.status === "failed" || progress.waiting_recovery
                ? "等待研发恢复"
                : progress.status === "planning"
                  ? "研发规划中"
                  : target_root
                    ? "研发执行中"
                    : "等待研发受理",
        },
        effect: { kind: "wait", until: "delegation", seconds: 300 },
      };
    const pkg = report?.package;
    if (
      !target_owner ||
      !target_root ||
      !report_digest ||
      !pkg?.candidate ||
      pkg.archive?.sha256 !== pkg.archive_sha256 ||
      pkg.candidate.commit !== pkg.commit
    )
      throw refuse("candidate_missing", "受托回报缺少受管候选及其来源");
    return {
      state,
      progress: { stage: "研发交付已回报" },
      effect: {
        kind: "complete",
        files: [],
        result: {
          service,
          delegation_id,
          status,
          feature_id: target_owner,
          workflow_id: target_root,
          report_digest,
          request_key: delegation.request_key,
          request_revision: pkg.request_revision,
          candidate: { ...pkg.candidate, archive_sha256: pkg.archive_sha256 },
        },
      },
    };
  };
}
