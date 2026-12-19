import json, sys, time
from rpc import Client
c = Client(); pr = json.load(open("projects.json")); sw = pr["software"]; on = pr["onboarding"]
end = time.time() + float(sys.argv[1]); last = None
while time.time() < end:
    try:
        items = c.call("query.workflow_delegation", {"project_id": on})["items"]
        out = max((i["value"] for i in items if i["key"].startswith("out:")), key=lambda v: v["created_at"])
        o = c.call("query.orchestration", {"project_id": sw, "owner_id": out["target_owner"], "view": "current", "workspace_only": False})
        d = o["record"]["data"]
        x = c.call("query.workflow_instance", {"project_id": sw, "id": d.get("root_instance_id") or out["target_root"]})
        steps = [f'{s["step"]}:{s["status"]}' for s in x["runtime"]["steps"] if s["status"] not in ("queued", "completed")]
        done = sum(1 for s in x["runtime"]["steps"] if s["status"] == "completed")
        state = {"tk": [e["status"] for e in out["events"]][-1], "ctl": d["status"], "done": done, "active": steps}
    except Exception as e:
        state = {"err": str(e)[:120]}
    if state != last:
        print(time.strftime("%H:%M:%S"), json.dumps(state, ensure_ascii=False), flush=True); last = state
    time.sleep(20)
