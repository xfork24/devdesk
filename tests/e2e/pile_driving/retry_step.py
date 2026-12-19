"""Operator retry of one failed step (what the workbench's “重试此步骤” sends), then dispatch if required."""
import json, sys, uuid
from rpc import Client

c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
step_name = sys.argv[1]
reason = sys.argv[2] if len(sys.argv) > 2 else "用户选择重试，接受重新执行可能造成的重复操作"
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step_name][-1]
payload = {
    "step": ex["step"], "execution_id": ex["id"], "input_digest": ex["input_digest"], "outputs": ex.get("outputs", {}),
    "reason": reason, "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"],
}
rev = (x.get("step_revisions") or {}).get(ex["id"])
if rev is not None: payload["expected_step_revision"] = rev
res = c.call("workflow.step.retry", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
                                     "payload": payload, "command_id": str(uuid.uuid4())})
print("retry:", json.dumps(res, ensure_ascii=False)[:400])
if res.get("dispatch_required") and res.get("execution", {}).get("id"):
    e2 = res["execution"]
    x = c.call("query.workflow_instance", {"project_id": p, "id": root})
    d = c.call("workflow.step.dispatch", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
                                         "payload": {"step": step_name, "execution_id": e2["id"], "input_digest": e2.get("input_digest"),
                                                     "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]},
                                         "command_id": str(uuid.uuid4())})
    print("dispatch:", json.dumps(d, ensure_ascii=False)[:400])
