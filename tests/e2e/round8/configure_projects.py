"""Save project configurations: package defaults, with Codex+GPT roles replaced by Pi + GLM 5.3 Flash."""
import json, uuid, copy
from rpc import Client

ROOT = "../../../plugins"
c = Client()
p = json.load(open("projects.json"))


def save(project, payload):
    ap = c.call("query.workspace", {"project_id": project})["active_project"]
    out = c.call("project.configuration.update", {
        "command_id": str(uuid.uuid4()), "project_id": project, "target": project,
        "expected_revision": ap["revision"], "payload": payload,
    })
    ws = c.call("query.workspace", {"project_id": project})
    print(project[:8], "->", ws["configuration_status"])
    return out


# onboarding
d = json.load(open(f"{ROOT}/domain-onboarding/catalog/defaults.json"))
b = copy.deepcopy(d["role_agent_bindings"])
b["domain-onboarding.plan.coordinator:1"] = "domain-onboarding.agent.plan.coordinator.pi-glm-5-3-flash:32"
b["domain-onboarding.role.engineer:1"] = "domain-onboarding.agent.role.engineer.pi-glm-5-3-flash:16"
b["domain-onboarding.role.analyst:1"] = "domain-onboarding.agent.role.analyst.pi-glm-5-3-flash:12"
b["domain-onboarding.role.architect:1"] = "domain-onboarding.agent.role.architect.pi-glm-5-3-flash:20"
d["role_agent_bindings"] = b
save(p["onboarding"], d)

# software development
s = json.load(open(f"{ROOT}/software-development/catalog/defaults.json"))
sb = s["role_agent_bindings"]
sb["software-development.role-analyst:2"] = "software-development.agent-analyst-pi-glm-5-3-flash:10"
sb["software-development.role-architect:2"] = "software-development.agent-architect-pi-glm-5-3-flash:12"
sb["software-development.role-product-project-manager:1"] = "software-development.agent-product-project-manager-pi-glm-5-3-flash:9"
sb["software-development.role-developer:2"] = "software-development.agent-developer-pi-glm-5-3-flash:32"
sb["software-development.role-team-manager:2"] = "software-development.agent-team-manager-pi-glm-5-3-flash:48"
s.setdefault("extension_configurations", {})["test_configuration"] = {"independent_runner": "node_test", "language": "JavaScript / Node.js", "regression": {"runner": "node_test", "files": ["tests/service.test.mjs"], "timeout_seconds": 120}}
s["model_ref"] = "builtin-model-glm-5-3-flash:1"
s["harness_ref"] = "builtin-harness-pi-managed:2"
s["capability_ref"] = "software-development.capability-developer-pi-glm-5-3-flash:19"
save(p["software"], s)
