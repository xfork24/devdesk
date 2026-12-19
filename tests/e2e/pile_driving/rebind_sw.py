"""Swap the agent bound to one role of the running software workflow (role_agent_bindings only): rebind_sw.py <role_ref> <agent_ref> [reason]"""
import json, sys, uuid
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]
role, agent = sys.argv[1], sys.argv[2]; reason = sys.argv[3] if len(sys.argv) > 3 else "更换岗位 Agent"
items = c.call("query.workflow_delegation", {"project_id": pr["onboarding"]})["items"]
out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
root = c.call("query.orchestration", {"project_id": sw, "owner_id": out["target_owner"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": sw, "id": root})
bindings = dict(x["runtime"]["role_agent_bindings"]); print("old", bindings.get(role)); bindings[role] = agent
changeset = {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "operations": [{"type": "set_bindings", "bindings": bindings}], "reason": reason}
prev = c.call("query.workflow_change_preview", {"project_id": sw, "id": root, "changeset": changeset})
print("affected", prev.get("affected"), "hash", str(prev.get("preview_hash"))[:12])
if "--apply" in sys.argv:
    r = c.call("workflow.change.apply", {"project_id": sw, "command_id": str(uuid.uuid4()), "target": root, "expected_revision": x["record"]["revision"],
        "payload": {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "changeset": prev["changeset"], "preview_hash": prev["preview_hash"]}})
    print("applied", json.dumps(r, ensure_ascii=False)[:300])
