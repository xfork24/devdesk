import json, uuid
from rpc import Client
import rpc
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == "implement"][-1]
try:
    d = c.call("workflow.step.dispatch", {"project_id": p, "target": x["record"]["id"], "expected_revision": x["record"]["revision"],
        "payload": {"step": "implement", "execution_id": ex["id"], "input_digest": ex.get("input_digest"),
                    "plan_revision_id": x["runtime"]["active_plan_revision_id"], "control_version": x["runtime"]["control_version"]},
        "command_id": str(uuid.uuid4())})
    print("dispatched", json.dumps(d,ensure_ascii=False)[:300])
except RuntimeError as e:
    print(str(e)[:3000])
