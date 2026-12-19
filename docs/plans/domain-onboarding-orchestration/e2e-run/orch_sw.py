"""Operator actions on the software-development team manager of the active delegation: resume | takeover | input "<text>"."""
import json, sys, uuid
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]; on = pr["onboarding"]
items = c.call("query.workflow_delegation", {"project_id": on})["items"]
out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
owner = out["target_owner"]
record = c.call("query.orchestration", {"project_id": sw, "owner_id": owner, "view": "current", "workspace_only": False})["record"]
action = sys.argv[1]
payload = {"epoch": record["data"]["epoch"]}
if action == "input":
    payload.update({"input": sys.argv[2], "message_source": {"kind": "user"}})
print("controller:", record["data"]["status"], "|", (record["data"].get("reason") or "")[:120])
res = c.call(f"orchestration.{action}", {"project_id": sw, "target": record["id"], "expected_revision": record["revision"],
                                         "payload": payload, "command_id": str(uuid.uuid4())})
print(json.dumps(res, ensure_ascii=False)[:300])
