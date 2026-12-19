"""Human retry of a software-side step: retry_sw.py <step> [reason]"""
import json, sys, uuid
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]
items = c.call("query.workflow_delegation", {"project_id": pr["onboarding"]})["items"]
out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
d = c.call("query.orchestration", {"project_id": sw, "owner_id": out["target_owner"], "view": "current", "workspace_only": False})["record"]["data"]
root = d["root_instance_id"]
step = sys.argv[1]; reason = sys.argv[2] if len(sys.argv) > 2 else "用户选择重试，接受重新执行可能造成的重复操作"
x = c.call("query.workflow_instance", {"project_id": sw, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step][-1]
payload = {"step": step, "execution_id": ex["id"], "input_digest": ex["input_digest"], "outputs": ex.get("outputs", {}), "reason": reason,
           "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]}
rev = (x.get("step_revisions") or {}).get(ex["id"])
if rev is not None: payload["expected_step_revision"] = rev
res = c.call("workflow.step.retry", {"project_id": sw, "target": x["record"]["id"], "expected_revision": x["record"]["revision"], "payload": payload, "command_id": str(uuid.uuid4())})
print("retry:", json.dumps(res, ensure_ascii=False)[:300])
if res.get("dispatch_required") and res.get("execution", {}).get("id"):
    e2 = res["execution"]; x = c.call("query.workflow_instance", {"project_id": sw, "id": root})
    r = c.call("workflow.step.dispatch", {"project_id": sw, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
        "payload": {"step": step, "execution_id": e2["id"], "input_digest": e2.get("input_digest"), "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]},
        "command_id": str(uuid.uuid4())})
    print("dispatch:", json.dumps(r, ensure_ascii=False)[:300])
