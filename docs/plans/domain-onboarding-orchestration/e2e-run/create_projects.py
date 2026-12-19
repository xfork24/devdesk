"""Create the two e2e projects (software 'chec-integration' bound to the real repo, onboarding 'CHEC集成')."""
import json, uuid
from rpc import Client

c = Client()
active = c.call("query.domain.active", {})
print("active epoch", active["epoch"])
epoch = active["epoch"]
sd = c.call("domain.project.create", {
    "domain_id": "software-development", "command_id": str(uuid.uuid4()), "epoch": epoch,
    "title": "chec-integration",
    "connection": {"mainline": "main", "repository": "xfork24/chec-integration"},
})
print("software project:", json.dumps(sd, ensure_ascii=False)[:600])
do = c.call("domain.project.create", {
    "domain_id": "domain-onboarding", "command_id": str(uuid.uuid4()), "epoch": epoch, "title": "CHEC集成",
})
print("onboarding project:", json.dumps(do, ensure_ascii=False)[:600])
json.dump({"software": sd["id"], "onboarding": do["id"]}, open("projects.json", "w"))
