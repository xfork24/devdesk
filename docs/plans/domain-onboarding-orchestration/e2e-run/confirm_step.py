"""Human gate confirmation for a step in waiting_confirmation (what the workbench's confirm button sends)."""
import json, sys, uuid
from rpc import Client

c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
step_name, reason = sys.argv[1], (sys.argv[2] if len(sys.argv) > 2 else "测试流程验收，代业务方确认")
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step_name][-1]
comp = x["completion_status"].get(ex["id"], {})
print("status:", ex["status"], "| completion:", json.dumps(comp)[:200])
payload = {"step": ex["step"], "execution_id": ex["id"], "input_digest": ex["input_digest"], "outputs": ex.get("outputs", {}),
           "accept_result": comp.get("human_can_accept") is True, "reason": reason,
           "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]}
rev = (x.get("step_revisions") or {}).get(ex["id"])
if rev is not None: payload["expected_step_revision"] = rev
res = c.call("workflow.step.confirm", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
                                       "payload": payload, "command_id": str(uuid.uuid4())})
print("confirmed:", json.dumps(res, ensure_ascii=False)[:300])
