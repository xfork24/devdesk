"""Operator actions on the team supervisor: resume | takeover | input "<text>" (same RPCs the workbench uses)."""
import json, sys, uuid
from rpc import Client

c = Client()
project = json.load(open("projects.json"))["onboarding"]
request = json.load(open("request.json"))
record = c.call("query.orchestration", {"project_id": project, "owner_id": request["request_id"],
                                        "view": "current", "workspace_only": False})["record"]
action = sys.argv[1]
payload = {"epoch": record["data"]["epoch"]}
if action == "input":
    payload.update({"input": sys.argv[2], "message_source": {"kind": "user"}})
print("controller:", record["data"]["status"], "|", (record["data"].get("reason") or "")[:120])
out = c.call(f"orchestration.{action}", {
    "project_id": project, "target": record["id"], "expected_revision": record["revision"],
    "payload": payload, "command_id": str(uuid.uuid4()),
})
print(json.dumps(out, ensure_ascii=False)[:500])
