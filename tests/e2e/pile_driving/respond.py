"""Answer / decide the current interaction on the lifecycle request.
  respond.py show                      print the pending interaction
  respond.py answer "<text>" [file...] answer a clarification (action=answer), attaching files
  respond.py decide <action> ["<note>"]  signer decision (confirm|approve|return ...), binds the draft sha256
"""
import hashlib, json, os, sys, urllib.request, uuid
from rpc import Client


def upload(c, project, path):
    """Attach a file to the answer the way the service page does (service.upload.*)."""
    data = open(path, "rb").read()
    svc = {"service": "domain-onboarding.lifecycle", "version": 1}
    begin = c.call("service.upload.begin", {**svc, "project_id": project, "command_id": str(uuid.uuid4()),
        "purpose": "input", "name": os.path.basename(path), "size": len(data), "sha256": hashlib.sha256(data).hexdigest()})
    upload_id, offset, chunk = begin["upload_id"], begin["offset"], begin["chunk_size"]
    while offset < len(data):
        part = data[offset:offset + chunk]
        q = f"project_id={project}&upload_id={upload_id}&offset={offset}&sha256={hashlib.sha256(part).hexdigest()}&service={svc['service']}&version=1"
        req = urllib.request.Request(f"{c.base}/service/chunk?{q}", data=part, method="POST", headers={"Origin": c.base})
        with c.opener.open(req, timeout=120) as r:
            offset = json.loads(r.read())["offset"]
    return c.call("service.upload.commit", {**svc, "project_id": project, "upload_id": upload_id})["file_id"]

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
