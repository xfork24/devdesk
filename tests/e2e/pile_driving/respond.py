"""Answer / decide the current interaction on the lifecycle request.
  respond.py show                      print the pending interaction
  respond.py answer "<text>" [file...] answer a clarification (action=answer), attaching files
  respond.py decide <action> ["<note>"]  signer decision (confirm|approve|return ...), binds the draft sha256
"""
import json, sys, uuid
from rpc import Client
from respond_upload import upload



c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
base = {"project_id": p, "service": "domain-onboarding.lifecycle", "version": 1, "request_id": r["request_id"]}
g = c.call("service.get", base)
i = g.get("interaction")
mode = sys.argv[1]
if mode == "show" or not i:
    print(json.dumps(i, ensure_ascii=False, indent=1)[:6000] if i else "no interaction; status=" + g["status"])
    sys.exit(0)
if mode == "answer":
    action, answer = "answer", {"input": sys.argv[2]}
else:
    action = sys.argv[2]
    answer = {"suggestion": sys.argv[3]} if len(sys.argv) > 3 else {}
    if "reason" in (i["schema"].get("properties") or {}) and len(sys.argv) > 3:
        answer = {"reason": sys.argv[3]}
files = [upload(c, p, f) for f in sys.argv[3:]] if mode == "answer" else []
payload = {**base, "interaction_id": i["interaction_id"], "revision": i["revision"], "command_id": "respond-" + uuid.uuid4().hex[:12],
           "action": action, "answer": answer}
if (i.get("data") or {}).get("sha256"):
    payload["sha256"] = i["data"]["sha256"]
if files:
    payload["files"] = files
out = c.call("service.respond", payload)
print("responded:", action, "->", out.get("status"))
