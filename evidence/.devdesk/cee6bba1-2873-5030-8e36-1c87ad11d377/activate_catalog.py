#!/usr/bin/env python3
"""Task cee6bba1: activate the repaired trial-acceptance contract chain.

Creates new catalog revisions (spec:6 / delivery:6 / workflow:27 / standard:33 /
coordinator:31 + cascade caps & agents + tester v13) and switches the default
launch chain to onboarding:27. Old revisions are appended, never rewritten.
"""
import copy
import json
import re
import sys
from pathlib import Path

ROOT = Path("/work")
CATALOG = ROOT / "plugins/domain-onboarding/catalog"

SKILL_COORD31 = "domain-onboarding.skill.coordinator:31"
SPEC6 = "domain-onboarding.spec.trial_acceptance:6"
DT6 = "domain-onboarding.trial_acceptance:6"
WF27 = "domain-onboarding.onboarding:27"
STD33 = "domain-onboarding.standard:33"
SPEC5 = "domain-onboarding.spec.trial_acceptance:5"

CASCADE_CAPS = """capability/cap.plan.coordinator-v24.json
capability/cap.plan.coordinator.claude-code-fable-5-2-high-v8.json
capability/cap.plan.coordinator.claude-code-opus-5-6-high-v8.json
capability/cap.plan.coordinator.claude-code-sonnet-5-6-high-v8.json
capability/cap.plan.coordinator.codex-gpt-6-2-sol-high-v9.json
capability/cap.plan.coordinator.dsh-deepseek-flash-v15.json
capability/cap.plan.coordinator.dsh-deepseek-pro-v15.json
capability/cap.plan.coordinator.dsh-glm-5-3-flash-v15.json
capability/cap.plan.coordinator.dsh-glm-5-3-v15.json
capability/cap.plan.coordinator.dsh-minimax-m3-1-flash-v15.json
capability/cap.plan.coordinator.dsh-minimax-m3-v15.json
capability/cap.plan.coordinator.mcode-minimax-m3-1-flash-v15.json
capability/cap.plan.coordinator.mcode-minimax-m3-v15.json
capability/cap.plan.coordinator.mcode-minimax-m4-v8.json
capability/cap.plan.coordinator.opencode-deepseek-flash-v15.json
capability/cap.plan.coordinator.opencode-deepseek-pro-v15.json
capability/cap.plan.coordinator.opencode-glm-5-3-flash-v15.json
capability/cap.plan.coordinator.opencode-glm-5-3-v15.json
capability/cap.plan.coordinator.opencode-glm-5-4-v8.json
capability/cap.plan.coordinator.opencode-minimax-m3-1-flash-v15.json
capability/cap.plan.coordinator.opencode-minimax-m3-v15.json
capability/cap.plan.coordinator.opencode-minimax-m4-v8.json
capability/cap.plan.coordinator.pi-deepseek-flash-v15.json
capability/cap.plan.coordinator.pi-deepseek-pro-v15.json
capability/cap.plan.coordinator.pi-glm-5-3-flash-v28.json
capability/cap.plan.coordinator.pi-glm-5-3-v15.json
capability/cap.plan.coordinator.pi-minimax-m3-1-flash-v15.json
capability/cap.plan.coordinator.pi-minimax-m3-v15.json
capability/cap.plan.coordinator.pi-v15.json
capability/cap.plan.coordinator.zcode-glm-5-3-flash-v15.json
capability/cap.plan.coordinator.zcode-glm-5-3-v15.json
capability/cap.plan.coordinator.zcode-glm-5-4-v8.json""".split()

CASCADE_AGENTS = """agent/agent.plan.coordinator.claude-code-fable-5-2-high-v8.json
agent/agent.plan.coordinator.claude-code-opus-5-6-high-v8.json
agent/agent.plan.coordinator.claude-code-sonnet-5-6-high-v8.json
agent/agent.plan.coordinator.codex-gpt-6-2-sol-high-v9.json
agent/agent.plan.coordinator.dsh-deepseek-flash-v15.json
agent/agent.plan.coordinator.dsh-deepseek-pro-v15.json
agent/agent.plan.coordinator.dsh-glm-5-3-flash-v15.json
agent/agent.plan.coordinator.dsh-glm-5-3-v15.json
agent/agent.plan.coordinator.dsh-minimax-m3-1-flash-v15.json
agent/agent.plan.coordinator.dsh-minimax-m3-v15.json
agent/agent.plan.coordinator.mcode-minimax-m3-1-flash-v15.json
agent/agent.plan.coordinator.mcode-minimax-m3-v15.json
agent/agent.plan.coordinator.mcode-minimax-m4-v8.json
agent/agent.plan.coordinator.opencode-deepseek-flash-v15.json
agent/agent.plan.coordinator.opencode-deepseek-pro-v15.json
agent/agent.plan.coordinator.opencode-glm-5-3-flash-v15.json
agent/agent.plan.coordinator.opencode-glm-5-3-v15.json
agent/agent.plan.coordinator.opencode-glm-5-4-v8.json
agent/agent.plan.coordinator.opencode-minimax-m3-1-flash-v15.json
agent/agent.plan.coordinator.opencode-minimax-m3-v15.json
agent/agent.plan.coordinator.opencode-minimax-m4-v8.json
agent/agent.plan.coordinator.pi-deepseek-flash-v15.json
agent/agent.plan.coordinator.pi-deepseek-pro-v15.json
agent/agent.plan.coordinator.pi-glm-5-3-flash-v28.json
agent/agent.plan.coordinator.pi-glm-5-3-v15.json
agent/agent.plan.coordinator.pi-minimax-m3-1-flash-v15.json
agent/agent.plan.coordinator.pi-minimax-m3-v15.json
agent/agent.plan.coordinator.pi-v15.json
agent/agent.plan.coordinator.zcode-glm-5-3-flash-v15.json
agent/agent.plan.coordinator.zcode-glm-5-3-v15.json
agent/agent.plan.coordinator.zcode-glm-5-4-v8.json""".split()

TESTER_CAP = "capability/cap.role.tester.zcode-glm-5-3-flash-v13.json"
TESTER_AGENT = "agent/agent.role.tester.zcode-glm-5-3-flash-v13.json"


def load(rel):
    return json.loads((CATALOG / rel).read_text())


def save(rel, record):
    path = CATALOG / rel
    path.write_text(json.dumps(record, ensure_ascii=False, indent=1) + "\n")


def revision_of(rel):
    return int(rel.rsplit("-v", 1)[1].removesuffix(".json"))


def identity_of(rel):
    record = load(rel)
    return record["identity"]


def latest_identity_record(identity, type_dir):
    """Latest registered revision of identity within a catalog type directory."""
    manifest = load("manifest.json")
    best = None
    for rel in manifest["types"][type_dir]:
        record = load(rel)
        if record["identity"] == identity and (best is None or record["revision"] > best[1]["revision"]):
            best = (rel, record)
    assert best, f"no existing revision of {identity}"
    return best


def insert_after_family(manifest, type_dir, rel):
    family = re.sub(r"-v\d+\.json$", "", rel)
    files = manifest["types"][type_dir]
    index = max((i for i, f in enumerate(files) if re.sub(r"-v\d+\.json$", "", f) == family), default=len(files) - 1)
    files.insert(index + 1, rel)


manifest = load("manifest.json")
new_files = []  # (type_dir, rel)

# ---- 1. spec.trial_acceptance:6 ----
spec5 = load("spec/spec.trial_acceptance-v5.json")
spec6 = copy.deepcopy(spec5)
spec6["revision"] = 6
spec6["checks_instructions"] = None
spec6["data"]["checks"][0]["instructions"] = (
    "receipts 照抄 candidate.evidence.receipts 的全部 id；opinions 只覆盖 candidate.evidence.open，"
    "每个 id 一条且有依据；只有已签条款本身表明只有正式首单才能观察的事项才写 not_reviewed，"
    "且必须带 defer（reason 依赖理由、first_order_check 首单核验内容）并在 evidence 注明首单核验内容；"
    "试装即可取证的已签事项缺证或证据不符按 failed 处理，报错写明签署项、缺失或不符证据、补证责任岗、"
    "退回步骤、复验要求；逐字复制 build_id、archive.sha256、sample.sha256；不重做回执已判定的核对。"
)
del spec6["checks_instructions"]
save("spec/spec.trial_acceptance-v6.json", spec6)
new_files.append(("spec", "spec/spec.trial_acceptance-v6.json"))

# ---- 2. delivery_type trial_acceptance:6 ----
dt5 = load("delivery_type/trial_acceptance-v5.json")
dt6 = copy.deepcopy(dt5)
dt6["revision"] = 6
dt6["spec_refs"] = [SPEC6]
save("delivery_type/trial_acceptance-v6.json", dt6)
new_files.append(("delivery_type", "delivery_type/trial_acceptance-v6.json"))

# ---- 3. workflow onboarding:27 ----
wf26 = load("workflow/onboarding-v26.json")
wf27 = copy.deepcopy(wf26)
wf27["revision"] = 27
for step in wf27["data"]["steps"]:
    if step["key"] == "acceptance":
        step["spec_refs"] = [SPEC6]
        step["outputs"]["result"]["delivery_ref"] = DT6
save("workflow/onboarding-v27.json", wf27)
new_files.append(("workflow", "workflow/onboarding-v27.json"))

# ---- 4. standard:33 ----
std32 = load("standard/standard-v32.json")
std33 = copy.deepcopy(std32)
std33["revision"] = 33
std33["root_workflow_refs"] = [WF27]
std33["default_workflow_ref"] = WF27
save("standard/standard-v33.json", std33)
new_files.append(("standard", "standard/standard-v33.json"))

# ---- 5. skill.coordinator:31 ----
coord30 = load("skill/skill.coordinator-v30.json")
coord31 = copy.deepcopy(coord30)
coord31["revision"] = 31
assert coord31["data"]["body"].count("domain-onboarding.trial_acceptance:5") == 1
coord31["data"]["body"] = coord31["data"]["body"].replace(
    "domain-onboarding.trial_acceptance:5", DT6
)
save("skill/skill.coordinator-v31.json", coord31)
new_files.append(("skill", "skill/skill.coordinator-v31.json"))

# ---- 6. coordinator capability/agent cascade ----
DRIVERS = ["codex", "claude-code", "dsh", "pi", "opencode", "mcode", "zcode"]
CODEX_TEMPLATE_CAP = load("capability/cap.plan.coordinator-v23.json")   # Codex · GPT-6.2 Sol High
CODEX_TEMPLATE_AGENT = load("agent/agent.plan.coordinator-v23.json")


def cap_identity(rel):
    family = rel.rsplit("-v", 1)[0].split("/")[-1]  # cap.plan.coordinator[.family]
    return "domain-onboarding." + family


def base_record(identity, type_dir, fallback):
    try:
        return latest_identity_record(identity, type_dir)[1]
    except AssertionError:
        return fallback


for rel in CASCADE_CAPS:
    revision = revision_of(rel)
    identity = cap_identity(rel)
    path = CATALOG / rel
    if path.exists():
        record = json.loads(path.read_text())
        assert record["identity"] == identity and record["revision"] == revision, rel
        assert record["skills"] == [SKILL_COORD31], rel
    else:
        suffix = identity.removeprefix("domain-onboarding.cap.plan.coordinator.")
        driver = next((d for d in DRIVERS if suffix.startswith(d + "-")), None)
        fallback = copy.deepcopy(CODEX_TEMPLATE_CAP) if driver == "codex" else None
        record = copy.deepcopy(base_record(identity, "capability", fallback))
        record["identity"] = identity
        record["revision"] = revision
        record["skills"] = [SKILL_COORD31]
    save(rel, record)
    new_files.append(("capability", rel))

for rel in CASCADE_AGENTS:
    revision = revision_of(rel)
    identity = "domain-onboarding." + rel.rsplit("-v", 1)[0].split("/")[-1]
    cap_family = identity.replace("domain-onboarding.agent.", "domain-onboarding.cap.")
    path = CATALOG / rel
    if path.exists():
        record = json.loads(path.read_text())
        assert record["identity"] == identity and record["revision"] == revision, rel
    else:
        suffix = identity.removeprefix("domain-onboarding.agent.plan.coordinator.")
        driver = next((d for d in DRIVERS if suffix.startswith(d + "-")), None)
        fallback = copy.deepcopy(CODEX_TEMPLATE_AGENT) if driver == "codex" else None
        record = copy.deepcopy(base_record(identity, "agent", fallback))
        record["identity"] = identity
        record["revision"] = revision
        record["capability_ref"] = f"{cap_family}:{revision}"
    save(rel, record)
    new_files.append(("agent", rel))

# ---- 7. tester v13 (capability carries spec:6) ----
tcap_prev_rel, tcap_prev = latest_identity_record("domain-onboarding.cap.role.tester.zcode-glm-5-3-flash", "capability")
tcap = copy.deepcopy(tcap_prev)
tcap["revision"] = 13
tcap["spec_refs"] = [SPEC6, "domain-onboarding.spec.first_review:4"]
save(TESTER_CAP, tcap)
new_files.append(("capability", TESTER_CAP))

tagent_prev_rel, tagent_prev = latest_identity_record("domain-onboarding.agent.role.tester.zcode-glm-5-3-flash", "agent")
tagent = copy.deepcopy(tagent_prev)
tagent["revision"] = 13
tagent["capability_ref"] = "domain-onboarding.cap.role.tester.zcode-glm-5-3-flash:13"
save(TESTER_AGENT, tagent)
new_files.append(("agent", TESTER_AGENT))

# ---- 8. manifest registration (append-only) ----
for type_dir, rel in new_files:
    insert_after_family(manifest, type_dir, rel)
save("manifest.json", manifest)

# ---- 9. defaults.json ----
defaults = load("defaults.json")
defaults["standard_ref"] = STD33
defaults["workflow_ref"] = WF27
defaults["role_agent_bindings"]["domain-onboarding.plan.coordinator:1"] = "domain-onboarding.agent.plan.coordinator.pi-glm-5-3-flash:28"
defaults["role_agent_bindings"]["domain-onboarding.role.tester:1"] = "domain-onboarding.agent.role.tester.zcode-glm-5-3-flash:13"
save("defaults.json", defaults)

# ---- 10. role-coverage ----
coverage_path = ROOT / "scripts/check/role-coverage.json"
coverage = json.loads(coverage_path.read_text())
tester_rule = coverage["roles"]["domain-onboarding.role.tester"]
tester_rule["spec_refs"] = [SPEC6, "domain-onboarding.spec.first_review:4"]
tester_rule["skills"] = ["domain-onboarding.skill.tester:10"]
coord_rule = coverage["roles"]["domain-onboarding.plan.coordinator"]
coord_rule["skills"] = [SKILL_COORD31 if s == "domain-onboarding.skill.coordinator:30" else s for s in coord_rule["skills"]]
coverage_path.write_text(json.dumps(coverage, ensure_ascii=False, indent=1) + "\n")

# ---- 11. lifecycle launch.fixed ----
lifecycle_path = ROOT / "plugins/domain-onboarding/services/lifecycle/service.json"
lifecycle = json.loads(lifecycle_path.read_text())
lifecycle["operations"]["launch"]["fixed"]["workflow_ref"] = WF27
lifecycle["operations"]["launch"]["fixed"]["standard_ref"] = STD33
lifecycle_path.write_text(json.dumps(lifecycle, ensure_ascii=False, indent=1) + "\n")

# ---- 12. entity startup key :27 ----
entity_path = ROOT / "plugins/domain-onboarding/configurations/entity-types/model.json"
entity = json.loads(entity_path.read_text())
workflows = entity["domain-onboarding.onboarding:11"].setdefault("workflows", {})
workflows[WF27] = {"input": "request", "outputs": {}}
entity_path.write_text(json.dumps(entity, ensure_ascii=False, indent=1) + "\n")

# ---- 13. released-workflows: append :27 ----
released_path = ROOT / "scripts/check/released-workflows.json"
released = json.loads(released_path.read_text())
key = "entity type domain-onboarding.onboarding:11"
entries = released["packages"]["domain-onboarding"][key]
assert entries[-1] == "domain-onboarding.onboarding:26", entries[-1]
entries.append(WF27)
released_path.write_text(json.dumps(released, ensure_ascii=False, indent=1) + "\n")

print("created", len(new_files), "catalog files; chain switched to", WF27, "/", STD33)
