"""One-shot: print every step's status / failure reason for the onboarding root, plus controller state."""
import json
from rpc import Client
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
o = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})
print("controller:", o["record"]["data"]["status"], (o["record"]["data"].get("reason") or "")[:150])
root = o["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
names = {s["key"]: s for s in x["plan"]["steps"]}
for i, s in enumerate(x["runtime"]["steps"]):
    f = s.get("failure") or {}
    print(f'{i:2} {s.get("step") or "?":22} {s.get("status"):14} r{s.get("round")}', (f.get("message") or s.get("reason") or "")[:140].replace("\n", " "))
print("calls:", [(k["method"], k["status"], (k.get("error") or "")[:80]) for k in o["calls"][:8]])
