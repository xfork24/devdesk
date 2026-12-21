"""Read-only watcher for both E2E projects. Prints one line per change that needs
attention or marks progress: lifecycle status and interactions, onboarding step
status, delegation tickets, the software root's steps, controller state.
Usage: sentinel.py [seconds]"""
import json, sys, time
from rpc import Client

c = Client()
pr = json.load(open("projects.json")); on, sw = pr["onboarding"], pr["software"]
r = json.load(open("request.json"))
end = time.time() + (float(sys.argv[1]) if len(sys.argv) > 1 else 1780)
seen: dict = {}


def emit(key, value, text):
    if seen.get(key) != value:
        seen[key] = value
        print(time.strftime("%H:%M:%S"), text, flush=True)


def steps(project, root):
    x = c.call("query.workflow_instance", {"project_id": project, "id": root})
    out = {}
    for s in x["runtime"]["steps"]:
        note = (s.get("failure") or {}).get("message") or s.get("summary") or ""
        if s["status"] in ("waiting_input", "waiting_confirmation"):
            note = str(s.get("reason") or note)
        out[s["step"]] = (s["status"], note)
    return out


def tag(status):
    return "[待处理]" if status in ("waiting_input", "waiting_confirmation", "awaiting_acceptance") else (
        "[异常]" if status in ("failed", "blocked", "cancelled") else "")


def controller(project, owner):
    o = c.call("query.orchestration", {"project_id": project, "owner_id": owner, "view": "current", "workspace_only": False})
    return (o.get("record") or {}).get("data", {})


while time.time() < end:
    try:
        g = c.call("service.get", {"project_id": on, "service": "domain-onboarding.lifecycle", "version": 1, "request_id": r["request_id"]})
        emit("svc", g["status"], f"[接入] 请求状态 {g['status']} · {g['progress'].get('activity', '')}")
        i = g.get("interaction")
        if i:
            d = i.get("data") or {}
            emit("ia", (i["interaction_id"], i["revision"]),
                 f"[待处理] 交互 {d.get('label') or d.get('title') or i.get('kind')} actions={i['actions']} · {str(d.get('question') or d.get('summary') or '')[:300]}")
        ctl = controller(on, r["request_id"])
        emit("ctl_on", ctl.get("status"), f"[接入] 主管 {ctl.get('status')} {ctl.get('reason') or ''}")
        if ctl.get("root_instance_id"):
            for name, (status, note) in steps(on, ctl["root_instance_id"]).items():
                if status in ("queued",):
                    continue
                emit(f"on:{name}", status, f"{tag(status)}[接入] 步骤 {name} → {status} {note[:300]}")
        items = c.call("query.workflow_delegation", {"project_id": on})["items"]
        for t in (row["value"] for row in items if row["key"].startswith("out:")):
            emit(f"tk:{t['id']}", t["status"], f"[委托] {t['id'][:8]} r{t['request']['revision']} → {t['status']} {t.get('diagnostic') or ''}")
            if t.get("target_owner"):
                sc = controller(sw, t["target_owner"])
                emit(f"ctl_sw:{t['id']}", sc.get("status"), f"[软件] 主管 {sc.get('status')} {sc.get('reason') or ''}")
                root = sc.get("root_instance_id") or t.get("target_root")
                if root:
                    for name, (status, note) in steps(sw, root).items():
                        if status in ("queued", "ready"):
                            continue
                        emit(f"sw:{name}", status, f"{tag(status)}[软件] 步骤 {name} → {status} {note[:300]}")
    except Exception as e:  # report and keep watching
        emit("err", str(e)[:160], f"[观察器] 读取失败 {str(e)[:160]}")
    time.sleep(20)
