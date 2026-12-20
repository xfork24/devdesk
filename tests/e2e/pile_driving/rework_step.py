"""Operator rework of one step (what the workbench's “从此步骤返工” sends): rework_step.py <step> "<reason>" [--apply]"""
import json, sys, uuid
from rpc import Client

c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
step_name, reason = sys.argv[1], sys.argv[2]
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step_name][-1]
payload = {
    "step": ex["step"], "execution_id": ex["id"], "input_digest": ex["input_digest"], "outputs": ex.get("outputs", {}),
    "reason": reason, "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"],
}
rev = (x.get("step_revisions") or {}).get(ex["id"])
if rev is not None: payload["expected_step_revision"] = rev
print("payload", json.dumps({k: v for k, v in payload.items() if k != "outputs"}, ensure_ascii=False)[:600])
if "--apply" not in sys.argv: sys.exit()
res = c.call("workflow.step.rework", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
                                      "payload": payload, "command_id": str(uuid.uuid4())})
print("rework:", json.dumps(res, ensure_ascii=False)[:600])
