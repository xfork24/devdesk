"""Poll the lifecycle request, supervisor and step states; print a line whenever the visible state changes."""
import json, sys, time
from rpc import Client

c = Client()
r = json.load(open("request.json")); p = json.load(open("projects.json"))["onboarding"]
last = None
deadline = time.time() + (float(sys.argv[1]) if len(sys.argv) > 1 else 240)
while time.time() < deadline:
    try:
        g = c.call("service.get", {"project_id": p, "service": "domain-onboarding.lifecycle", "version": 1, "request_id": r["request_id"]})
        o = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})
        rec = (o.get("record") or {}).get("data", {})
        steps = []
        if rec.get("root_instance_id"):
            x = c.call("query.workflow_instance", {"project_id": p, "id": rec["root_instance_id"]})
            steps = [f'{s["step"]}:{s["status"]}' for s in x["runtime"]["steps"] if s["status"] not in ("queued",)]
    except Exception as e:
        print("ERR", str(e)[:300], flush=True); time.sleep(15); continue
    pr = g.get("progress") or {}
    snap = {
        "status": g["status"], "stage": pr.get("stage"), "activity": pr.get("activity"), "wf": pr.get("workflow_status"),
        "ctl": rec.get("status"), "steps": steps, "pending": g.get("pending"), "interaction": g.get("interaction"),
        "q": pr.get("open_questions"), "decisions": len(g.get("decisions") or []), "error": g.get("error"), "result": bool(g.get("result")),
    }
    if snap != last:
        print(time.strftime("%H:%M:%S"), json.dumps(snap, ensure_ascii=False)[:1600], flush=True)
        last = snap
    if g["status"] in ("completed", "failed", "cancelled"):
        break
    time.sleep(15)
