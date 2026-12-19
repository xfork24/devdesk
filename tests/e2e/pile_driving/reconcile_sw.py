"""Human reconciliation of a software-side step: reconcile_sw.py <step> [inspect|not_applied|applied] ["<evidence>"]"""
import json, sys, uuid
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]
items = c.call("query.workflow_delegation", {"project_id": pr["onboarding"]})["items"]
import os
outs = sorted((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
out = outs[int(os.environ.get("TICKET", "-1"))]
d = c.call("query.orchestration", {"project_id": sw, "owner_id": out["target_owner"], "view": "current", "workspace_only": False})["record"]["data"]
root = d["root_instance_id"]
step = sys.argv[1]; resolution = sys.argv[2] if len(sys.argv) > 2 else "inspect"
x = c.call("query.workflow_instance", {"project_id": sw, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step][-1]
payload = {"step": step, "execution_id": ex["id"], "input_digest": ex["input_digest"], "resolution": resolution,
           "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]}
evidence = sys.argv[3] if len(sys.argv) > 3 else None
if evidence: payload["evidence"] = evidence
rev = (x.get("step_revisions") or {}).get(ex["id"])
if rev is not None: payload["expected_step_revision"] = rev
res = c.call("workflow.step.reconcile", {"project_id": sw, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
             "payload": payload, "command_id": str(uuid.uuid4())})
print("reconcile:", json.dumps(res, ensure_ascii=False)[:600])
