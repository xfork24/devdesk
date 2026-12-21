"""Operator plan change: raise every step time limit below LIMIT seconds to LIMIT on a running root.
Only raises, never lowers. Usage: raise_step_limits.py software|onboarding [--apply] [--limit 3600]"""
import copy, json, sys, uuid
from rpc import Client

LIMIT = int(sys.argv[sys.argv.index("--limit") + 1]) if "--limit" in sys.argv else 3600
c = Client(); pr = json.load(open("projects.json")); side = sys.argv[1]
if side == "software":
    project = pr["software"]
    items = c.call("query.workflow_delegation", {"project_id": pr["onboarding"]})["items"]
    out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
    root = out.get("target_root") or out["execution"]
else:
    project = pr["onboarding"]; r = json.load(open("request.json"))
    root = c.call("query.orchestration", {"project_id": project, "owner_id": r["request_id"], "view": "current",
                                          "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": project, "id": root})
status = {s.get("step"): s.get("status") for s in x["runtime"]["steps"]}
operations = []
for s in x["plan"]["steps"]:
    budget = s.get("budget") or {}
    if isinstance(budget.get("timeout_seconds"), int) and budget["timeout_seconds"] < LIMIT \
            and status.get(s["key"]) not in ("completed", "cancelled", "skipped"):
        step = copy.deepcopy(s); step["budget"]["timeout_seconds"] = LIMIT
        operations.append({"type": "upsert_step", "step": step})
print(side, root, "raise", [(o["step"]["key"], status.get(o["step"]["key"])) for o in operations])
if not operations:
    sys.exit(0)
changeset = {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "operations": operations,
             "reason": f"运营者将步骤时限统一提高到 {LIMIT} 秒（仅提高，不降低），其余定义与冻结计划一致"}
prev = c.call("query.workflow_change_preview", {"project_id": project, "id": root, "changeset": changeset})
print("affected", prev.get("affected"), "issues", json.dumps(prev.get("issues") or prev.get("rejections"), ensure_ascii=False)[:800])
if "--apply" in sys.argv:
    res = c.call("workflow.change.apply", {"project_id": project, "command_id": str(uuid.uuid4()), "target": root,
        "expected_revision": x["record"]["revision"],
        "payload": {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "changeset": prev["changeset"],
                    "preview_hash": prev.get("preview_hash")}})
    print("applied", json.dumps(res, ensure_ascii=False)[:400])
