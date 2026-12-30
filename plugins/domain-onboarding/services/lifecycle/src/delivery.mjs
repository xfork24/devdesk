// 正式研发委托：发出、跟踪、采纳和停止委托。
// 阶段 stopping：核对原委托已停止。
export function stopping(c) {
  const { receipt, s, produce, stop, observe, wait, mark, same } = c;
  if (!same(s.ticket, receipt)) return stop("需核对原委托停止凭据");
  if (!["completed", "cancelled", "failed"].includes(receipt.status))
    return produce(
      "resumeStopping",
      { kind: "wait", until: "workflow", seconds: 60 },
      "等待原委托停止",
    );
  mark(s.ticket, "withdrawn");
  s.ticket = null;
  return observe();
}

// 阶段 resumeStopping：再次请求停止原委托。
export function resumeStopping(c) {
  const { s, produce, transition } = c;
  return produce(
    "stopping",
    transition(s.ticket, "cancel_call", { reason: "原业务定义已变化" }),
    "等待原委托停止",
  );
}

// 阶段 tickets：找到已授权的正式委托并发出调用。
export function tickets(c) {
  const {
    receipt, s, prefix, produce, wait, awaitBindings, panelRenewal, begin, formalName,
  } = c;
  const candidates = receipt.items.filter(
    (t) =>
      t.entry === "sdk.domain-package.v2" &&
      t.request_key === s.definition.domain &&
      t.definition === s.definition.confirmation_id &&
      t.definition &&
      t.request_revision > (s.latestRevision ?? 0) &&
      !["cancelled", "rejected", "failed", "expired"].includes(t.status) &&
      [prefix + formalName, prefix + "package-repair"].includes(t.service),
  );
  const latest = candidates.sort(
    (x, y) => y.request_revision - x.request_revision,
  )[0];
  if (!latest || latest.delegation_id === s.adopted)
    return wait(
      s.adopted ? "隔离试装与独立复核" : "等待工程岗位发出已授权委托",
    );
  const { service, request_key, request_revision, delegation_id } = latest;
  if (!s.bindings.includes(service))
    return awaitBindings(
      [service],
      "等待运营方配置本次正式研发授权范围",
      panelRenewal,
    );
  s.latestRevision = request_revision;
  const next = begin(
    service.slice(prefix.length),
    { request_key, request_revision },
    "delivery",
    { delegation_id, workflow_id: s.root },
  );
  s.ticket = { ...next.branch, ...latest };
  return produce("delivery", next.effect, "原委托已发出，核对研发受理");
}

// 签署稿、委托和签署条款都须与本次补问一致。文本只作复核。
function signedFact(s, data) {
  const { ticket, definition } = s;
  const fact = data?.signed_fact;
  if (
    !data?.question_id || !fact?.reference || !definition?.proof ||
    !ticket.delegation_id || !ticket.definition || !ticket.request_key ||
    !Number.isInteger(ticket.request_revision) ||
    fact.delegation_id !== ticket.delegation_id ||
    fact.request_key !== ticket.request_key ||
    fact.request_revision !== ticket.request_revision ||
    fact.definition !== ticket.definition ||
    ticket.definition !== definition.confirmation_id ||
    ticket.request_key !== definition.domain ||
    !Number.isInteger(s.model_revision) ||
    definition.model_revision !== s.model_revision
  ) return null;
  const matches = definition.contract.facts?.filter(
    (row) => row.question === data.question || row.reference === fact.reference,
  );
  if (matches?.length !== 1) return null;
  const [row] = matches;
  return row.question === data.question && row.reference === fact.reference && row.answer
    ? row : null;
}

// 阶段 delivery：跟踪受托工作，转发补问。
export function delivery(c) {
  const { input, receipt, s, produce, stop, wait, transition, mark, same } = c;
  if (!same(s.ticket, receipt)) return stop("研发回执与当前修订不一致");
  mark(s.ticket, receipt.status);
  if (receipt.interaction?.relay) {
    const { interaction_id, revision, data, allow_supervisor } =
      receipt.interaction;
    const answer = allow_supervisor === true && signedFact(s, data);
    const effect = answer
      ? {
          action: "answer",
          answer: { input: answer.answer },
          evidence: JSON.stringify([
            s.definition.proof, s.model_revision, s.ticket.delegation_id,
            s.ticket.request_key, s.ticket.request_revision, data.question_id,
            answer.reference,
          ]),
        }
      : {};
    return produce(
      "poll",
      transition(s.ticket, answer ? "answer" : "forward", {
        interaction_id,
        revision,
        ...effect,
      }),
      "核对研发补问",
    );
  }
  if (["cancelled", "failed"].includes(receipt.status)) {
    s.ticket = null;
    return wait("原委托停止，等待修订或重新核准");
  }
  if (receipt.status !== "completed")
    return wait(receipt.progress?.stage ?? "等待研发人员处理");
  const r = receipt.result;
  if (
    r.delegation_id !== s.ticket.delegation_id ||
    !r.report_digest ||
    !r.candidate?.commit ||
    !r.candidate.archive_sha256 ||
    r.request_key !== s.ticket.request_key ||
    r.request_revision !== s.ticket.request_revision ||
    r.service !== s.ticket.service
  )
    return stop("工程交付与原委托不一致");
  if (r.status !== "accepted")
    return wait("等待主管核对受管归档并按摘要签收");
  s.ticket.report_digest = r.report_digest;
  s.ticket.archive_sha256 = r.candidate.archive_sha256;
  return produce(
    "accepted",
    transition(s.ticket, "adopt"),
    "核对已签收的工程回报",
  );
}

// 阶段 accepted：核对采纳回执。
export function accepted(c) {
  const { receipt, s, stop, observe, mark, same } = c;
  if (
    !same(s.ticket, receipt) ||
    receipt.status !== "completed" ||
    receipt.result?.status !== "accepted" ||
    receipt.result.delegation_id !== s.ticket.delegation_id ||
    receipt.result.report_digest !== s.ticket.report_digest ||
    receipt.result.candidate?.archive_sha256 !== s.ticket.archive_sha256
  )
    return stop("采纳回执与原票或已签收的工程候选不一致");
  mark(s.ticket, "adopted");
  s.adopted = s.ticket.delegation_id;
  s.delivered = receipt.result.candidate;
  s.ticket = null;
  return observe();
}
