"""Trust the local e2e key, then review/install/activate both packages built from this branch."""
import base64, json, os
from rpc import Client

c = Client()
pub = open(os.path.expanduser("~/.devdesk-e2e/publisher.ed25519.pub")).read().strip()
print("trust", c.call("domain.trust.add", {"key_id": "e2e-local", "publisher": "DevDesk-E2E", "public_key": pub}))
for name in ("software-development", "domain-onboarding"):
    archive = base64.b64encode(open(f"pkg/{name}.zip", "rb").read()).decode()
    review = c.call("domain.review", {"archive": archive})
    print(name, {k: review.get(k) for k in ("id", "version", "trusted", "signature", "review_digest")})
    installed = c.call("domain.install", {"archive": archive, "approved_review_digest": review["review_digest"]})
    active = c.call("query.domain.active", {})
    print(name, "activated epoch", c.call("domain.activate", {"digest": installed["digest"], "epoch": active["epoch"]}).get("epoch"))
