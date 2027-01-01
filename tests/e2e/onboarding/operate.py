"""What an operator does before a run and the submission itself. Every action is safe to repeat."""
import base64
import functools
import hashlib
import json
import sys
import time
import uuid
from pathlib import Path

import followup
import scenario
from host import DOMAINS, KEYS, SERVICE, Applicant, Client
from scenario import ROOT

sys.path.insert(0, str(ROOT / "tests/live"))
import probe_default_combinations as defaults  # noqa: E402

ENTRY = "sdk.domain-package.v2"
# What dev.sh built for this checkout and handed to the Host.
BUILT = ROOT / "target/web/builtin"
RECEIPT_WAITS = 60
CONFIGURATION = ("workflow_ref", "standard_ref", "role_agent_bindings", "orchestrator_role_ref", "orchestration")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def package(name, path):
    return json.loads((ROOT / "plugins" / name / path).read_text())


def entry_type():
    """The entity type that carries the software package's default workflow."""
    workflow = package("software-development", "catalog/defaults.json")["workflow_ref"]
    for path in sorted((ROOT / "plugins/software-development/entity-types").rglob("*.json")):
        for type_ref, entity in json.loads(path.read_text()).items():
            if isinstance(entity, dict) and workflow in (entity.get("workflows") or {}):
                return type_ref, workflow
    raise SystemExit(f"没有实体类型使用 {workflow}")


def harnesses(only=""):
    """The Harness images the bindings of this run need. Empty: those of the factory bindings."""
    return [only] if only else sorted({item["harness"] for name in defaults.PACKAGES for item in defaults.combinations(package=name)})


def twin(records, role, agent, harness="", model=""):
    """The shipped Agent that differs from the factory one in its Harness and model and nothing else."""
    def capability(name):
        return records[records[name]["capability_ref"]]

    def duties(name):
        own = capability(name)
        return sorted(own["skills"]), sorted(own.get("spec_refs") or []), sorted(tool for tool in own["tools"] if "-native:" not in tool)

    def runs_on(name):
        own, factory = capability(name), capability(agent)
        return (f"harness-{harness}-" in own["harness_ref"] if harness else own["harness_ref"] == factory["harness_ref"]) and \
            (own["model_ref"].rsplit(":", 1)[0].endswith(f"-model-{model}") if model else own["model_ref"] == factory["model_ref"])
    if runs_on(agent):
        return agent
    found = [name for name, record in records.items() if record.get("role_ref") == role
             and record.get("capability_ref") in records and runs_on(name) and duties(name) == duties(agent)]
    if not found:
        raise SystemExit(f"{role} 没有与出厂职责相同、使用 {harness or '出厂执行环境'} 和 {model or '出厂模型'} 的智能体")
    return max(found, key=lambda name: (int(name.rsplit(":", 1)[1]), name))


def newest(roles):
    """The newest revision of each role. Older ones only serve workflows that an earlier package started."""
    found = {}
    for role in roles:
        name, revision = role.rsplit(":", 1)
        found[name] = max(found.get(name, 0), int(revision))
    return {f"{name}:{revision}" for name, revision in found.items()}


def bindings(package_name, shipped, harness="", model=""):
    """The factory role bindings, or the same roles on one Harness and one model."""
    records, current = defaults.catalog(package_name), newest(shipped)
    return {role: twin(records, role, agent, harness, model) if (harness or model) and role in current and agent in records else agent
            for role, agent in shipped.items()}


def attempt(label, action, exists=("already", "exists", "conflict")):
    """Report one operator action. A repeated setup may find its own earlier result."""
    try:
        action()
        print(f"完成  {label}")
        return True
    except RuntimeError as error:
        known = any(word in str(error).lower() for word in exists)
        print(f"{'已有' if known else '失败'}  {label}：{str(error)[:400]}")
        return known


def configure(client, side, harness="", model="", driver="agent-auto"):
    """Save the configuration as the package ships it; at most the Harness, the model and the onboarding driver differ."""
    active = client.call("query.domain.active", domain_id=DOMAINS[side])
    project = client.call("query.workspace", side)["active_project"]
    payload = {key: active["defaults"][key] for key in CONFIGURATION if key in active["defaults"]}
    if side == "onboarding":
        payload["orchestration"] = {"mode": driver}
    payload["role_agent_bindings"] = bindings(DOMAINS[side], payload["role_agent_bindings"], harness, model)
    client.call("project.configuration.update", side, target=project["id"], expected_revision=project["revision"],
                command_id=str(uuid.uuid4()), payload=payload)


def enable(client, side):
    """Enable the package a new data set lacks. A Host start only upgrades enabled ones."""
    if client.call("query.domain.active", domain_id=DOMAINS[side]).get("active"):
        return
    archive = base64.b64encode((BUILT / f"{DOMAINS[side]}.zip").read_bytes()).decode()
    review = client.call("domain.review", archive=archive)
    installed = client.call("domain.install", archive=archive, approved_review_digest=review["review_digest"])
    epoch = client.call("query.domain.active", domain_id=DOMAINS[side])["epoch"]
    client.call("domain.activate", digest=installed["digest"], epoch=epoch)


def setup(run):
    case = scenario.settings(run.case)
    client = Client(run)
    policy = run.data / "core/github-publication-policy.json"
    kept = json.loads(policy.read_text()) if policy.exists() else None
    policy.write_text(json.dumps(scenario.publication_policy(run.repository, run.actor_id, kept), indent=2))
    public = Path(KEYS, "publisher.ed25519.pub").read_text().strip()
    done = [attempt("信任发布公钥", lambda: client.call("domain.trust.add", key_id="e2e-local", publisher="DevDesk-E2E", public_key=public))]
    done.extend([attempt(f"启用领域包 {DOMAINS[side]}", lambda side=side: enable(client, side)) for side in ("software", "onboarding")])
    client = Client(run)
    if not run.projects:
        run = run.updated(projects={side: client.call(
            "domain.project.create", domain_id=domain, epoch=client.epochs[side], command_id=str(uuid.uuid4()),
            title=case["projects"][side])["id"] for side, domain in DOMAINS.items()})
        client = Client(run)
    for side in DOMAINS:
        done.append(attempt(f"保存出厂配置 {side}", lambda side=side: configure(client, side, run.harness, run.model, run.driver)))
    for provider in harnesses(run.harness):
        done.append(attempt(f"准备执行镜像 {provider}", lambda provider=provider: client.call("runtime.prepare", provider=provider)))
    type_ref, workflow = entry_type()
    entry = {"name": ENTRY, "type_ref": type_ref, "workflow_ref": workflow, "sources": [run.projects["onboarding"]],
             "automatic": True, "origin_field": "origin", "result_ports": ["result"], "trust": "internal"}
    done.append(attempt("发布研发委托入口", lambda: client.call("workflow.delegation.publish", "software", expected_revision=0, entry=entry)))
    contract = package("domain-onboarding", "services/lifecycle/service.json")
    for needed in contract["dependencies"]:
        done.append(attempt(f"授权服务 {needed['service']}", lambda needed=needed: client.call(
            "service.bind", "onboarding", service=contract["id"], version=contract["version"], enabled=True,
            target_project_id=run.projects["software"], target_service=needed["service"], target_version=needed["version"])))
    if run.previous:
        done.append(attempt("允许本机申请修改已交付的领域包", lambda: followup.allow(client, run)))
    if not all(done):
        raise SystemExit("准备没有完成，修好上面标“失败”的项后重跑 setup")
    return run


def submit(run):
    if run.request_id:
        raise SystemExit(f"这次运行已提交申请 {run.request_id}")
    case, inputs = scenario.settings(run.case), run.home / "inputs"
    client = Client(run)
    asked = followup.request_input(client, run, case) if run.previous else {
        **case["input"], "repository_request": {"mode": "create", "repository": run.repository, "private": True}}
    apart = Applicant(client) if run.approval_mode == "interactive" else None
    upload = apart.upload if apart else functools.partial(client.upload, "onboarding")
    send = apart.call if apart else functools.partial(client.call, side="onboarding")
    files = [upload(name, (inputs / name).read_bytes(), digest) for name in case["files"]]
    got = send("service.submit", service=SERVICE, version=1, request_key=f"{run.name}-{uuid.uuid4().hex[:8]}",
                      interaction_mode="interactive", files=files, input={
                          **asked, "request": (inputs / "request.md").read_text(), "approval_mode": run.approval_mode})
    run = run.updated(request_id=got["request_id"], submitted_ms=int(time.time() * 1000), commit=scenario.head())
    print(f"已提交 {run.request_id}")
    return run


def preflight(run):
    """What the platform itself found missing. Only rows that are not ready are printed."""
    client = Client(run)
    # The Host checks a request after it has accepted the call, so the receipt may still be missing.
    for _ in range(RECEIPT_WAITS):
        receipt = client.call("query.domain.preflight", "onboarding", entity_id=run.request_id, epoch=client.epochs["onboarding"])
        if receipt:
            break
        time.sleep(2)
    else:
        raise SystemExit("平台一直没有给出预检结果，查看 Host 日志")
    rows = (receipt.get("receipt") or receipt).get("items") or []
    for row in rows:
        if row["status"] != "passed":
            print(f"{row['status']}  {row['title']}：{row.get('detail') or ''} {row.get('fix') or row.get('when') or ''}")
    print(f"预检 {len(rows)} 项")
