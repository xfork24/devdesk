// Each call talks to one Host with its own operator's session. The comparison
// consumes two restricted exports and cannot sign for either side.
import { createHash } from "node:crypto";
import { Failure } from "./sdk.mjs";

function check(test, reason) {
  if (!test) throw new Failure(reason);
}
const hash = (...parts) =>
  createHash("sha256").update(JSON.stringify(parts)).digest("hex");
const present = (value) => typeof value === "string" && value.trim().length > 0;

function exactly(rows, test) {
  const found = rows.filter(test);
  check(found.length === 1, "原件缺失或重复");
  return found[0];
}
function message(audit, kind, parent) {
  const entry = exactly(
    audit.records,
    (r) =>
      r.kind === kind &&
      (kind === "delegate" ? r.id === parent : r.reply_to === parent),
  );
  check(
    !entry.stopped &&
      present(entry.digest) &&
      Number.isSafeInteger(entry.received_at) &&
      (entry.direction === "incoming" ||
        (entry.direction === "outgoing" && entry.state === "received")),
    "缺少对方收妥回执",
  );
  return entry;
}
async function channel(call, spec) {
  const { project_id, epoch, session_id, delegation_id, binding, digest } =
    spec;
  check(
    [project_id, session_id, delegation_id, binding, digest].every(present) &&
      Number.isSafeInteger(epoch),
    "需要双方核对的项目、通道和委托原件",
  );
  const { audit } = await call("query.agent_messages", {
    project_id,
    domain_epoch: epoch,
    session_id,
    view: "audit",
    compare: { binding, id: delegation_id, digest },
  });
  check(
    audit?.binding === binding &&
      audit.comparison?.receipt_recorded &&
      audit.contract_digest &&
      !audit.revoked_at &&
      !audit.records.some(
        (r) =>
          r.reply_to === delegation_id && ["cancel", "reject"].includes(r.kind),
      ),
    "委托已取消、拒绝或未核实",
  );
  const offer = message(audit, "delegate", delegation_id);
  const accept = message(audit, "accept", delegation_id);
  check(
    offer.digest === digest && offer.direction !== accept.direction,
    "缺少对方接单",
  );
  return { audit, offer, accept };
}

export async function startJoint(call, spec) {
  const {
    project_id,
    epoch,
    domain_id,
    package_digest,
    session_id,
    delegation_id,
    digest,
    rules,
    user_request,
    command_id,
    expected_revision,
  } = spec;
  check(
    [
      domain_id,
      package_digest,
      rules?.session_id,
      rules?.digest,
      command_id,
      user_request,
    ].every(present) && Number.isSafeInteger(expected_revision),
    "请冻结本方业务规则、目标和已保存的选择",
  );
  const state = await call("query.domain.active", { domain_id });
  check(
    state.active?.digest === package_digest && state.epoch === epoch,
    "当前业务包与已审阅版本不同",
  );
  const { audit } = await channel(call, spec);
  check(audit.expires_at > Date.now(), "委托已过期");
  const receipt = await call("domain.workflow.start", {
    project_id,
    epoch,
    domain_id,
    mode: "agent_auto",
    user_request,
    command_id,
    expected_revision,
    rule_handoff: {
      rules,
      peer: { session_id, message_id: delegation_id, digest },
    },
  });
  check(
    receipt.project_id === project_id &&
      receipt.digest === package_digest &&
      present(receipt.execution_id),
    "规划回执与本项目不一致，请核对原命令",
  );
  return receipt;
}

export async function exportJoint(call, spec) {
  const { project_id, epoch, root, delegation_id, binding } = spec;
  check(present(root), "需要实际根实例");
  const { audit, offer, accept } = await channel(call, spec);
  const result = message(audit, "result", delegation_id);
  check(
    result.direction === accept.direction &&
      (result.direction === "outgoing" || result.accepted === true),
    "原委托人尚未签收这份结果",
  );
  const page = await call("query.project_workflow_summary", {
    project_id,
    domain_epoch: epoch,
    view: "operations",
    root_instance_id: root,
  });
  const task = exactly(page.tasks, (t) => t.root_instance_id === root);
  const peer = task.peer;
  check(
    page.project_id === project_id &&
      task.mode === "agent_auto" &&
      task.admission_id === "workflow-plan-admission:" + root &&
      present(task.proposal_digest) &&
      peer?.binding === binding &&
      peer.delegation_id === delegation_id &&
      peer.message_id === offer.id &&
      peer.kind === "delegate" &&
      peer.digest === offer.digest &&
      peer.acceptance_id === accept.id,
    "原计划与委托不匹配",
  );
  check(
    task.status === "completed" &&
      present(task.completion_id) &&
      present(task.plan_revision_id) &&
      task.pending === 0 &&
      !task.alerts.includes("effect_unknown") &&
      !task.truncated.length,
    "仍有未完成事项、未知作用或缺失明细",
  );
  const scope = task.usage.scope_totals;
  const model = task.usage.complete ? scope.known_micros_by_currency : null;
  return {
    schema: 1,
    project: hash(project_id),
    root: hash(project_id, root),
    binding,
    contract: audit.contract_digest,
    side: offer.direction,
    messages: [offer, accept, result].map((r) => ({
      id: r.id,
      digest: r.digest,
      at: r.received_at,
    })),
    signed: result.direction === "incoming" && result.accepted === true,
    completion: hash(
      project_id,
      task.completion_id,
      task.plan_revision_id,
      task.proposal_digest,
    ),
    elapsed_ms: task.delivery_ms,
    model,
    unknown_turns: scope.unknown_cost_turns,
    observed_calls: scope.observed_calls,
  };
}

export function compareJoint(a, b) {
  check(
    a.schema === 1 &&
      b.schema === 1 &&
      present(a.binding) &&
      a.binding === b.binding &&
      present(a.contract) &&
      a.contract === b.contract &&
      present(a.project) &&
      present(b.project) &&
      a.project !== b.project &&
      a.root !== b.root &&
      [a, b].every((s) => present(s.root) && present(s.completion)),
    "不能把同一方或不同委托的交付计为联合交付",
  );
  const [origin, recipient] = a.side === "outgoing" ? [a, b] : [b, a];
  check(
    origin.side === "outgoing" &&
      recipient.side === "incoming" &&
      origin.signed === true &&
      recipient.signed === false,
    "缺少原发起方签收",
  );
  check(
    [a, b].every(
      (s) =>
        s.messages.length === 3 &&
        new Set(s.messages.map((r) => r.id)).size === 3,
    ) &&
      a.messages.every(
        ({ id, digest, at }, i) =>
          present(id) &&
          present(digest) &&
          Number.isSafeInteger(at) &&
          b.messages[i].id === id &&
          b.messages[i].digest === digest &&
          b.messages[i].at === at,
      ),
    "双方的委托、接单或签收原件不一致",
  );
  const known = {};
  for (const site of [origin, recipient]) {
    for (const [currency, amount] of Object.entries(site.model ?? {})) {
      const total = (known[currency] ?? 0) + amount;
      check(
        /^[A-Z]{3}$/.test(currency) &&
          Number.isSafeInteger(amount) &&
          amount >= 0 &&
          Number.isSafeInteger(total),
        "单方模型账单错误",
      );
      known[currency] = total;
    }
  }
  return {
    joint_id: hash(a.binding, a.messages[0].id),
    root_goals: 1,
    completed: [origin.completion, recipient.completion],
    known_model_micros: known,
    model_complete: [a, b].every(
      (s) => s.model != null && s.unknown_turns === 0 && s.observed_calls > 0,
    ),
    receipt_span_ms: a.messages[2].at - a.messages[0].at,
  };
}
