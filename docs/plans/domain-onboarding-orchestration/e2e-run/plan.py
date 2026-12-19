"""One-shot: print the coordinator-authored plan (step, executor, deps, gate, delivery) for review."""
import json
from rpc import Client
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
o = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})
root = o["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
print("plan revisions:", [h["data"].get("reason") for h in x["history"]])
for s in x["plan"]["steps"]:
    ex = s["executor"]; outs = {k: v.get("delivery_ref") for k, v in (s.get("outputs") or {}).items()}
    print(f'- {s["key"]:18} {s.get("stage","?"):8} {ex.get("type"):5} {ex.get("role_ref") or ex.get("tool_ref")} deps={s.get("dependencies")} conf={s.get("confirmation")} out={list(outs.values())}')
print("--- profiles")
for s in x["plan"]["steps"]:
    print(s["key"], s.get("tags"), s.get("budget"))
print("review_policies", json.dumps(x["plan"].get("review_policies"), ensure_ascii=False))
print("rework_policies", json.dumps(x["plan"].get("rework_policies"), ensure_ascii=False))
print("--- inputs")
for s in x["plan"]["steps"]:
    print(s["key"], {k:(v.get("source") or {}).get("step") for k,v in (s.get("inputs") or {}).items()} if s["executor"].get("type")!="tool" else s["executor"].get("arguments") and {k:(v.get("source") or {}).get("step") for k,v in s["executor"]["arguments"].items()})
