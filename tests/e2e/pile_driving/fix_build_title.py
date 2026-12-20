"""Operator plan change on the onboarding root: add the missing required `title` argument to the build step
(package.prepare schema requires definition, implementation, review and title). Usage: fix_build_title.py [--apply]"""
import copy, json, sys, uuid
from rpc import Client
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
step = None
for s in x["plan"]["steps"]:
    if s.get("key") == "build": step = copy.deepcopy(s)
assert step, "build step not found"
step["executor"]["arguments"]["title"] = {"type": "source", "source": {"step": "$input", "port": "request", "pointer": "/title"}}
changeset = {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "operations": [{"type": "upsert_step", "step": step}],
             "reason": "build 步骤缺少 package.prepare 必填参数 title；补上取自申请标题的来源绑定，其余定义与冻结计划一致"}
prev = c.call("query.workflow_change_preview", {"project_id": p, "id": root, "changeset": changeset})
print("affected", prev.get("affected"), "issues", json.dumps(prev.get("issues") or prev.get("rejections"), ensure_ascii=False)[:800])
if "--apply" in sys.argv:
    res = c.call("workflow.change.apply", {"project_id": p, "command_id": str(uuid.uuid4()), "target": root, "expected_revision": x["record"]["revision"],
        "payload": {"plan_revision_id": x["runtime"]["active_plan_revision_id"], "changeset": prev["changeset"], "preview_hash": prev.get("preview_hash")}})
    print("applied", json.dumps(res, ensure_ascii=False)[:400])
