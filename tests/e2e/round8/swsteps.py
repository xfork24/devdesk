"""Software-development side of the delegation: controller + step table + recent controller calls."""
import json, sys
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]; on = pr["onboarding"]
items = c.call("query.workflow_delegation", {"project_id": on})["items"]
out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
owner = out.get("target_owner") or out["owner"]
print("ticket", out["id"][:10], [e["status"] for e in out["events"]][-4:], "owner", owner)
root = out.get("target_root") or out["execution"]
o = {"calls": []}
try:
    o = c.call("query.orchestration", {"project_id": sw, "owner_id": root, "view": "current", "workspace_only": False})
    d = o["record"]["data"]; print("controller:", d["status"], (d.get("reason") or "")[:120]); root = d["root_instance_id"]
except Exception as e:
    print("no orchestration via execution id:", str(e)[:100])
x = c.call("query.workflow_instance", {"project_id": sw, "id": root})
for i, s in enumerate(x["runtime"]["steps"]):
    f = s.get("failure") or {}
    print(f'{i:2} {s.get("step") or "?":22} {s.get("status"):20} r{s.get("round")}', (f.get("message") or s.get("reason") or "")[:110].replace("\n", " "))
print("calls:", [(k["method"], k["status"], (k.get("error") or "")[:70]) for k in o["calls"][:6]])
