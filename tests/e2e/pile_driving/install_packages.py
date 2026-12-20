"""Trust the local e2e key, then review/install/activate the two packages on the 4318 Host."""
import base64, json, os, sys
from rpc import Client

c = Client()
pub = open(os.path.expanduser("~/.devdesk-e2e/publisher.ed25519.pub")).read().strip()
print("trust", c.call("domain.trust.add", {"key_id": "e2e-local", "publisher": "DevDesk-E2E", "public_key": pub}))
# install_packages.py [package ...]: only the named packages (default both).
for name in (sys.argv[1:] or ["software-development", "domain-onboarding"]):
    archive = base64.b64encode(open(f"pkg/{name}.zip", "rb").read()).decode()
    review = c.call("domain.review", {"archive": archive})
    print(name, "review:", {k: review.get(k) for k in ("id", "version", "trusted", "signature", "warnings", "review_digest")})
    installed = c.call("domain.install", {"archive": archive, "approved_review_digest": review["review_digest"]})
    active = c.call("query.domain.active", {})
    activated = c.call("domain.activate", {"digest": installed["digest"], "epoch": active["epoch"]})
    print(name, "activated epoch", activated.get("epoch"))
print(json.dumps(c.call("query.domain.installed", {}), ensure_ascii=False)[:1500])
