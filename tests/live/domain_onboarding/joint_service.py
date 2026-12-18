"""Real delegated Feature on a loopback repository. No workflow submission or dispatch."""

import inspect
import json
import re
import time
from pathlib import Path
from uuid import uuid4

import engineering_approval
import engineering_evidence_run as evidence
import engineering_host
import engineering_trial as trial
from engineering_host import ROOT, write

TASKS = tuple(
    f"{name}-v2"
    for name in (
        "host",
        "setup",
        "observe",
        "review",
        "approve",
        "return-prd",
        "return-plan",
        "candidate",
        "audit",
    )
)
ENTRY = "sdk.domain-package.v2"
PI = "builtin-harness-pi-managed:2"
DSH = "builtin-harness-dsh-multi-provider:3"
GLM = "builtin-model-glm-5-3-flash:1"


def add_arguments(parser):
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--port",
        type=int,
        default=56803,
        help="Loopback Host port for host-v2 (0 for a parallel trial)",
    )
    parser.add_argument(
        "--host", type=Path, default=ROOT / "target/release/devdesk-host"
    )
    parser.add_argument(
        "--archive", type=Path, default=ROOT / "target/web/software-development.zip"
    )
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--web", type=Path)
    parser.add_argument("--domain", default="work-area-summary")
    parser.add_argument("--seconds", type=int, default=10800)
    parser.add_argument("--release-credentials", action="store_true")
    parser.add_argument("--credentials", type=Path, default=ROOT / ".env")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument(
        "--mixed", action="store_true", help="Use the original package role bindings"
    )
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--source-project")
    parser.add_argument("--workflow-id")
    parser.add_argument("--delegation-id")


def service_seed(root, args):
    """Only a development baseline and regression checks. No candidate implementation."""
    if not re.fullmatch(r"[a-z][a-z0-9-]{1,80}", args.domain):
        raise ValueError("Invalid synthetic package ID")
    seed = root / "seed"
    marker = root / "trial.json"
    info = {"domain": args.domain, "mixed": args.mixed}
    if args.resume:
        assert trial.load(marker) == info and (seed / ".git").is_dir()
        return seed
    if marker.exists() or seed.exists():
        raise ValueError("New trial requires a fresh private directory")
    write(marker, info)
    seed.mkdir(mode=0o700)
    (seed / ".devdesk").mkdir()
    (seed / "tests").mkdir()
    write(
        seed / ".devdesk/tests.json",
        {
            "language": "JavaScript",
            "independent_runner": "node_test",
            "regression": {
                "runner": "node_test",
                "files": ["tests/contract.test.mjs", "tests/report.test.mjs"],
                "timeout_seconds": 60,
            },
        },
    )
    (seed / "README.md").write_text(
        f"# {args.domain}\n\n本仓为隔离的空白 SDK 工程，不含服务实现。"
        "根据已签研发输入交付完整领域源码。不要提交 ZIP、密钥、来源凭据或独立留验答案。"
        "根目录 domain.json 使用 id、字符串 version、runtime.entry、runtime.handlers、businesses 和 services。"
        "无界面包声明 workbench:false。runtime.handlers 以处理器 ID 为键、权限对象为值，无权限用 {}。"
        "services 每项需 id、正整数 version、handler、title、modes、input_schema 和 output_schema。"
        "modes 取签署的 delivery_modes（none 或 interactive），与网站来源无关。"
        "businesses 每项声明 id、title、services:[{id,version}]。新建省略 upgrade，升级才填 {intent,digest,business}。"
        "Host 从真实合入提交装配 source 和受管签名。"
        "runtime/worker.mjs 单文件导出 handlers，不依赖本地模块或第三方包，不读写文件系统。"
        "处理器接收 {input,files,state,receipt,mode,request_id}，返回 {state,progress:{stage},effect}。"
        "effect.kind=file 时给出 name、content。complete 使用 result 对象，files 仅列出之前取得的 receipt.file_id 字符串。"
        "fail 给出 message，不交付部分结果。"
        "每次变更在 tests/ 增加真实 node:test 用例，用 node --test 或显式指定各测试文件。"
        "原回归、独立测试与新增测试分别举证，不改原始基线测试或测试配置。\n"
    )
    common = """import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync,existsSync} from 'node:fs';
const file = new URL('../domain.json',import.meta.url);
const manifest = existsSync(file) ? JSON.parse(readFileSync(file)) : null;
"""
    (seed / "tests/contract.test.mjs").write_text(
        common
        + f"""
test('the baseline carries the original project and repository checks', () => {{
  assert.match(readFileSync(new URL('../README.md',import.meta.url),'utf8'), /^# {args.domain}\\b/);
  if (!manifest) return;
  assert.equal(manifest.id, '{args.domain}');
  assert.equal(typeof manifest.version, 'string');
  assert.ok(manifest.version.length);
  assert.ok(manifest.services?.length && manifest.businesses?.length);
  if (Object.hasOwn(manifest, 'upgrade')) {{
    assert.ok(['extend', 'modify'].includes(manifest.upgrade.intent));
    assert.match(manifest.upgrade.digest, /^[a-f0-9]{{64}}$/);
    assert.ok(manifest.businesses.some(b => b.id === manifest.upgrade.business));
  }}
}});
"""
    )
    (seed / "tests/report.test.mjs").write_text(
        common
        + """
test('no untracked handler in an offered service contract', () => {
  const project = JSON.parse(readFileSync(new URL('../.devdesk/tests.json',import.meta.url)));
  assert.equal(project.independent_runner,'node_test');
  for (const service of manifest?.services ?? []) {
    const grant = manifest.runtime.handlers[service.handler];
    assert.ok(grant && typeof grant === 'object' && !Array.isArray(grant));
    assert.ok(Number.isInteger(service.version) && service.version > 0);
    assert.ok(service.modes.length && service.modes.every(m => ['none', 'interactive'].includes(m)));
    assert.ok(manifest.businesses.some(b => b.services.some(s => s.id === service.id && s.version === service.version)));
    assert.ok(service.input_schema && service.output_schema);
  }
});
"""
    )
    return seed


def _rpc(client, method, **params):
    if hasattr(client, "call"):
        return client.call(method, **params)
    if any(
        p.kind == inspect.Parameter.VAR_KEYWORD
        for p in inspect.signature(client.rpc).parameters.values()
    ):
        return client.rpc(method, **params)
    return client.rpc(method, params)


def _check_root(root):
    if not (
        root.resolve() == root
        and engineering_host.is_isolated_trial(root)
        and root.name.startswith("service-live-")
        and not root.stat().st_mode & 0o077
    ):
        raise ValueError(
            "Use a private target/domain-onboarding/service-live-<8 to 12 digits> directory"
        )
    return trial.load(root / "trial.json")


def harness_for_role(role):
    # A disabled tool network requires an independent execution boundary. Pi
    # cannot supply it. Keep the frozen permissions, change only the delegate.
    confined = ("analyst", "architect", "engineer", "developer")
    key = role.split(":")[0].split(".")[-1].removeprefix("role-")
    return DSH if key in confined else PI


def setup_onboarding_v2(root, client, scope, defaults):
    root = Path(root).absolute()
    settings = _check_root(root)
    assert _rpc(client, "query.workspace")["data_root"] == str(root / "host/data/core")
    active = _rpc(client, "query.workspace", **scope)["active_project"]
    assert active["id"] == scope["project_id"]
    config = {
        key: defaults[key]
        for key in (
            "workflow_ref",
            "standard_ref",
            "role_agent_bindings",
            "orchestration",
            "orchestrator_role_ref",
        )
    }
    if not settings["mixed"]:
        config["role_agent_bindings"] = {
            role: agent.split(":")[0].removesuffix(".pi").removesuffix(".dsh")
            + (".dsh:1" if harness_for_role(role) == DSH else ".pi:1")
            for role, agent in config["role_agent_bindings"].items()
        }
    assert config["orchestration"]["mode"] == "agent_auto"
    saved = _rpc(
        client,
        "project.configuration.update",
        **scope,
        target=active["id"],
        expected_revision=active["revision"],
        command_id=uuid4().hex,
        payload=config,
    )
    assert saved["data"]["role_agent_bindings"] == config["role_agent_bindings"]
    write(root / "onboarding-saved.json", saved)
    return saved


def software_bindings(root):
    configs = trial.load(root / "host/sources.json")
    caps = {
        f"{row['identity']}:{row['revision']}": row["harness_ref"]
        for row in configs
        if row.get("type") == "capability"
        and row.get("harness_ref") in (DSH, PI)
        and row.get("model_ref") == GLM
    }
    selected = {}
    for row in configs:
        if row.get("type") != "agent" or row.get("capability_ref") not in caps:
            continue
        role = row["role_ref"]
        if caps[row["capability_ref"]] != harness_for_role(role):
            continue
        if role not in selected or selected[role]["revision"] < row["revision"]:
            selected[role] = row
    assert len(selected) == 7, selected.keys()
    return {
        key: f"{value['identity']}:{value['revision']}"
        for key, value in selected.items()
    }


def configure(root, client, source, settings):
    if not source:
        raise ValueError("--source-project is required")
    active = client.call("query.domain.active", domain_id="domain-onboarding")
    sender = {"project_id": source, "domain_epoch": active["epoch"]}
    assert source in [
        row["id"]
        for row in client.call("query.project_directory", domain_epoch=active["epoch"])[
            "projects"
        ]
    ]
    assert active["active"]["id"] == "domain-onboarding"
    write(root / "sender.json", sender)
    defaults = client.call("query.domain.active", domain_id="software-development")[
        "defaults"
    ]
    bindings = dict(defaults["role_agent_bindings"])
    if not settings["mixed"]:
        bindings.update(software_bindings(root))
    for _ in range(90):
        if (root / "saved.json").exists():
            break
        trial.setup(client, bindings=bindings, managed_delivery=True)
        time.sleep(1)
    saved = trial.load(root / "saved.json")["data"]
    assert saved["role_agent_bindings"] == bindings
    target = trial.load(root / "target.json")
    entry = {
        "name": ENTRY,
        "sources": [source],
        "automatic": True,
        "origin_field": "origin",
        "result_ports": ["result"],
        "type_ref": "software-development.feature:1",
        "workflow_ref": saved["workflow_ref"],
    }
    published = client.call(
        "workflow.delegation.publish",
        **target,
        entry=entry,
        expected_revision=0,
        command_id=uuid4().hex,
    )
    write(root / "published.json", published)
    assert published["value"] == entry
    print(
        "Ready",
        json.dumps(
            {
                **target,
                "baseline_commit": trial.load(root / "discovery.json")["revision"],
            }
        ),
    )


def run(args):
    if args.output is None:
        raise ValueError("--output is required")
    root = args.output = args.output.absolute()
    if args.task == "host-v2":
        if (
            not engineering_host.is_isolated_trial(root)
            or not root.name.startswith("service-live-")
            or root.resolve() != root
        ):
            raise ValueError(
                "Use target/domain-onboarding/service-live-<8 to 12 digits>"
            )
        return engineering_host.run(args)
    settings = _check_root(root)
    trial.OUTPUT = root
    trial.HOST = root / "host"
    trial.TARGET = root / "target.json"
    client = trial.connect()
    assert client.call("query.workspace").get("data_root") == str(
        root / "host/data/core"
    )
    if args.task == "setup-v2":
        return configure(root, client, args.source_project, settings)
    if not args.workflow_id:
        raise ValueError("--workflow-id must identify the original source workflow")
    write(root / "launch.json", {"execution_id": args.workflow_id})
    trial.observe(client, delegation_id=args.delegation_id)
    if args.task == "observe-v2":
        return
    target = trial.load(trial.TARGET)["project_id"]
    (ticket,) = [
        row["value"]
        for row in trial.load(root / "ticket.json")["items"]
        if row["value"]["root"] == args.workflow_id
        and row["value"]["request"]["entry"] == ENTRY
        and row["value"]["request"]["destination"] == target
        and (not args.delegation_id or row["value"]["id"] == args.delegation_id)
        and row["value"]["status"] not in ("cancelled", "rejected")
    ]
    assert ticket["service_binding"] and ticket["target_root"]
    write(root / "selected-ticket.json", {"id": ticket["id"]})
    args.task = args.task.removesuffix("-v2")
    if args.task in ("review", "approve", "return-prd", "return-plan"):
        return engineering_approval.run(args)
    args.candidate = args.task == "candidate"
    args.review_digest = None
    evidence.audit(args, service=settings)
