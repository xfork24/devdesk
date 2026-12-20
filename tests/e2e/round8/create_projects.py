"""Create the round 8 projects: software development bound to the e2e repository, and domain onboarding."""
import json, uuid
from rpc import Client

c = Client()
epoch = c.call("query.domain.active", {})["epoch"]
sd = c.call("domain.project.create", {
    "domain_id": "software-development", "command_id": str(uuid.uuid4()), "epoch": epoch,
    "title": "差旅报销研发", "connection": {"mainline": "main", "repository": "xfork24/chec-integration"},
})
do = c.call("domain.project.create", {
    "domain_id": "domain-onboarding", "command_id": str(uuid.uuid4()), "epoch": epoch, "title": "差旅报销接入",
})
json.dump({"software": sd["id"], "onboarding": do["id"]}, open("projects.json", "w"))
print(json.dumps({"software": sd["id"], "onboarding": do["id"]}))
