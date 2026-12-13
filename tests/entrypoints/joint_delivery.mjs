import assert from "node:assert/strict";
import test from "node:test";
import {
  startJoint,
  exportJoint,
  compareJoint,
} from "../../sdk/domain/lib/joint-delivery.mjs";

function site(id, origin) {
  const spec = {
    project_id: id,
    epoch: 3,
    session_id: "private-session-" + id,
    delegation_id: "task",
    binding: "channel",
    digest: "letter",
    domain_id: id,
    package_digest: "package-" + id,
    expected_revision: 5,
    rules: { session_id: "local-" + id, digest: "rules-" + id },
    command_id: "start-" + id,
    user_request: "local private goal",
    root: "local-root-" + id,
  };
  const audit = {
    binding: "channel",
    contract_digest: "same-contract",
    expires_at: Date.now() + 60000,
    comparison: { receipt_recorded: true },
    records: ["delegate", "accept", "result"].map((kind, i) => {
      const incoming = (i === 0) !== origin;
      return {
        id: ["task", "ok", "delivered"][i],
        kind,
        reply_to: i ? "task" : undefined,
        direction: incoming ? "incoming" : "outgoing",
        state: incoming ? null : "received",
        digest: i ? kind : "letter",
        received_at: 100 + i,
        accepted: i === 2 && origin,
      };
    }),
  };
  const task = {
    root_instance_id: spec.root,
    mode: "agent_auto",
    admission_id: "workflow-plan-admission:" + spec.root,
    status: "completed",
    completion_id: "signed-" + id,
    plan_revision_id: "active-" + id,
    proposal_digest: "plan-" + id,
    peer: {
      binding: "channel",
      kind: "delegate",
      message_id: "task",
      digest: "letter",
      delegation_id: "task",
      acceptance_id: "ok",
    },
    pending: 0,
    truncated: [],
    alerts: [],
    delivery_ms: 11,
    usage: {
      scope_totals: {
        observed_calls: 1,
        unknown_cost_turns: 0,
        known_micros_by_currency: { USD: origin ? 15 : 8 },
      },
      complete: true,
    },
  };
  const starts = [];
  async function call(method, params) {
    if (method === "query.domain.active")
      return { active: { digest: spec.package_digest }, epoch: 3 };
    assert.equal(params.project_id, id);
    if (method === "query.agent_messages") return { audit };
    if (method === "query.project_workflow_summary")
      return { project_id: id, tasks: [task] };
    assert.equal(method, "domain.workflow.start");
    assert.deepEqual(params.rule_handoff.rules, spec.rules);
    assert.equal(params.mode, "agent_auto");
    starts.push(params);
    return {
      project_id: id,
      digest: spec.package_digest,
      execution_id: spec.root,
    };
  }
  return { spec, call, starts, audit, task };
}

test("independent project authority and bilateral receipts count one goal", async () => {
  const sites = [site("venue", true), site("material", false)];
  const reservations = await Promise.all(
    sites.map((s) => startJoint(s.call, s.spec)),
  );
  assert.notEqual(reservations[0].execution_id, reservations[1].execution_id);
  const [a, b] = await Promise.all(
    sites.map((s) => exportJoint(s.call, s.spec)),
  );
  assert(!JSON.stringify(a).includes("private"));
  const joined = compareJoint(b, a);
  assert.equal(joined.root_goals, 1);
  assert.deepEqual(joined.known_model_micros, { USD: 23 });
  assert.equal(joined.model_complete, true);
  assert.equal(compareJoint(a, { ...b, model: null }).model_complete, false);
  assert.throws(() => compareJoint(a, a));
  assert.throws(() => compareJoint(a, { ...b, binding: "other" }));
  b.messages[2].digest = "different";
  assert.throws(() => compareJoint(a, b));
});
test("revocation, lost ACK, mismatched plan and unsigned result prevent joining", async () => {
  const local = site("venue", true),
    other = site("material", false);
  local.audit.revoked_at = 1;
  await assert.rejects(startJoint(local.call, local.spec));
  assert.equal(local.starts.length, 0);
  await startJoint(other.call, other.spec);
  assert.equal(other.starts.length, 1);
  for (const change of [
    (s) => (s.task.peer.digest = "other"),
    (s) => (s.task.mode = "manual"),
    (s) => (s.audit.records[0].state = "pending"),
    (s) => (s.audit.records[2].accepted = false),
    (s) => (s.task.alerts = ["effect_unknown"]),
    (s) => (s.task.pending = 1),
    (s) => s.audit.records.push({ kind: "cancel", reply_to: "task" }),
  ]) {
    const current = site("venue", true);
    change(current);
    await assert.rejects(exportJoint(current.call, current.spec));
  }
});
