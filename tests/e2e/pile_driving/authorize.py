"""Human delegation authorization, same three actions as the workbench DelegationAuthorizationPanel."""
import json, sys
from rpc import Client
c = Client(); p = json.load(open("projects.json"))["onboarding"]; r = json.load(open("request.json"))
root = c.call("query.orchestration", {"project_id": p, "owner_id": r["request_id"], "view": "current", "workspace_only": False})["record"]["data"]["root_instance_id"]
x = c.call("query.workflow_instance", {"project_id": p, "id": root})
ex = [s for s in x["runtime"]["steps"] if s["step"] == "implement"][-1]
q = c.call("query.workflow_instance", {"project_id": p, "id": root, "execution_id": ex["id"], "view": "qualification"})
d = ((q.get("completion_status") or {}).get(ex["id"]) or {}).get("recovery", {}) or {}
det = d.get("delegation")
if len(sys.argv) < 2:
    print(json.dumps(d, ensure_ascii=False, indent=1)[:3500]); sys.exit()
dest = sys.argv[1]
cand = next(c_ for c_ in det["candidate_projects"] if c_["id"] == dest)
for spec in det.get("service_bindings", []):
    for dep in spec["dependencies"]:
        # As the workbench panel does: a stale binding (package reinstalled) is replaced by naming it.
        print("bind", c.call("service.bind", {"service": spec["service"], "version": spec["version"], "project_id": p, "enabled": True,
              "target_project_id": dest, "target_service": dep["service"], "target_version": dep["version"],
              **({"expected_binding_id": dep["binding_id"]} if dep.get("binding_id") else {})}))
if not cand["entry_ready"]:
    srcs = sorted(set(cand["entry_existing_sources"]) | {p})
    print("publish", c.call("workflow.delegation.publish", {"project_id": dest, "expected_revision": cand["entry_expected_revision"],
          "entry": {"name": det["entry_name"], "type_ref": cand["entry_type_ref"], "workflow_ref": cand["entry_workflow_ref"], "sources": srcs,
                    "automatic": True, "origin_field": "origin", "result_ports": ["result"],
                    # Both projects are on this Host: one operator, internal trust.
                    "trust": "internal"}}))
if not det["authorization_exists"]:
    print("grant", c.call("domain.entity.put", {"project_id": p, "epoch": det["domain_epoch"], "entity_id": det["confirmation_id"], "expected_revision": 0,
          "command_id": "authorize-" + det["confirmation_id"], "type_ref": det["grant_type"],
          "data": {"root": det["root"], "confirmation": det["confirmation_id"], "destination": dest, "environment": det.get("environment") or "managed",
                   "scope": det.get("scope") or "synthetic_only", "kind": "workflow.delegation.authorization"}}))
