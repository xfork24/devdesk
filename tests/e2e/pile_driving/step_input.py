"""Answer an onboarding step waiting for input, as the workbench's "补充本次任务" box does.
Usage: step_input.py <step> "<text>" [project=onboarding|software] [owner_request_id]"""
import json, sys, uuid
from rpc import Client

c = Client()
step_name, text = sys.argv[1], sys.argv[2]
side = sys.argv[3] if len(sys.argv) > 3 else "onboarding"
p = json.load(open("projects.json"))[side]
owner = sys.argv[4] if len(sys.argv) > 4 else json.load(open("request.json"))["request_id"]
root = c.call("query.orchestration", {"project_id": p, "owner_id": owner, "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == step_name][-1]
assert ex["status"] == "waiting_input", f"{step_name} is {ex['status']}, not waiting_input"
payload = {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"],
           "expected_step_revision": (x.get("step_revisions") or {})[ex["id"]], "execution_id": ex["id"],
           "step": ex["step"], "input": text}
res = c.call("workflow.step.input", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
                                     "payload": payload, "command_id": str(uuid.uuid4())})
print("answered:", json.dumps(res, ensure_ascii=False)[:300])
