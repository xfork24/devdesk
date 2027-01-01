"""Issue a genuine nested offer into the configured Feature workflow on a private Host."""

import argparse
import json
import os
import sys
import tempfile
from hashlib import sha256
from pathlib import Path
from urllib.error import HTTPError
from uuid import uuid4

from engineering_host import OUTPUT, REPO, ROOT, write
from local_engineering_git import ACTOR

sys.path.insert(0, str(ROOT / "tests/entrypoints"))
import delegation_smoke as delegation
from domain_client import Client
from report_materials import material
from report_package import upload

HOST = OUTPUT / "host"
ENTRY = "sdk.domain-package.v1"
DOMAIN = "engineering-sender"
TARGET = OUTPUT / "target.json"
DEFAULTS = ROOT / "plugins/software-development/catalog/defaults.json"


def load(path):
    return json.loads(path.read_text())


def connect():
    url = load(HOST / "ready.json")["url"]
    assert url.startswith("http://127.0.0.1:")
    return Client(url)


def setup(client, *, mode="agent-auto", bindings=None, managed_delivery=False):
    active = client.call("query.domain.active", domain_id="software-development")
    assert active["active"]["id"] == "software-development"
    defaults = active["defaults"]
    write(
        HOST / "data/core/github-publication-policy.json",
        {
            "targets": [
                {
                    "repository": REPO,
                    "branch": key,
                    "actor_id": ACTOR["id"],
                    "policy": {"mode": "local_unprotected"},
                }
                for key in ["main", "devdesk/features/*"]
            ]
        },
    )
    if not TARGET.exists():
        project = client.call(
            "domain.project.create",
            epoch=active["epoch"],
            domain_id="software-development",
            command_id=uuid4().hex,
            title="Synthetic construction package",
            connection={"repository": REPO, "mainline": "main"},
        )
        write(TARGET, {"project_id": project["id"], "domain_epoch": active["epoch"]})
    target = load(TARGET)
    work = client.call("query.workspace", **target)
    print("Workspace ready", work["repository_ready"], target["project_id"], flush=True)
    if not work["repository_ready"]:
        return
    discovery = client.call("query.project_test_configuration", **target)
    write(OUTPUT / "discovery.json", discovery)
    print("Discovery", discovery, flush=True)
    if (OUTPUT / "saved.json").exists():
        return
    config = {
        k: defaults[k]
        for k in [
            "workflow_ref",
            "standard_ref",
            "role_agent_bindings",
            "orchestration",
            "harness_permission_ref",
            "sandbox_permission_ref",
            "sandbox_ref",
        ]
    }
    if managed_delivery:
        config["standard_ref"] = json.loads(DEFAULTS.read_text())["standard_ref"]
        config["workflow_ref"] = "software-development.workflow-feature-development:28"
    if bindings is not None:
        assert OUTPUT.name.startswith("service-live-")
        config["role_agent_bindings"] = bindings
    assert config["orchestration"]["mode"] == "agent-auto"
    if mode == "rust":
        assert OUTPUT.name.startswith("p5-j2-fixed-")
        config["orchestration"] = {"mode": "rust"}
    else:
        assert mode == "agent-auto"
    saved = client.call(
        "project.configuration.update",
        **target,
        target=target["project_id"],
        command_id=uuid4().hex,
        expected_revision=work["active_project"]["revision"],
        payload=config,
    )
    write(OUTPUT / "saved.json", saved)
    print("Saved", saved["id"], saved["data"]["test_configuration"], flush=True)


def submit(client):
    target = load(TARGET)
    assert load(OUTPUT / "saved.json")["data"]["orchestration"]["mode"] == "agent-auto"
    path = OUTPUT / "sender.json"
    if not path.exists():
        with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
            binary = delegation.build(Path(tmp), DOMAIN, True, nested=True, entry=ENTRY)
        delegation.install(client, DOMAIN, binary)
        write(path, delegation.project(client, DOMAIN))
    source = load(path)
    entry = {
        "name": ENTRY,
        "sources": [source["project_id"]],
        "automatic": True,
        "origin_field": "origin",
        "result_ports": ["result"],
        "type_ref": "software-development.feature:1",
        "workflow_ref": load(OUTPUT / "saved.json")["data"]["workflow_ref"],
    }
    client.call(
        "workflow.delegation.publish",
        **target,
        entry=entry,
        expected_revision=0,
        command_id=uuid4().hex,
    )
    path = OUTPUT / "proposal.json"
    if not path.exists():
        hints = """施工日报公开提示规范。只修改两个既有的纯函数，每个文件单独交付一个 Task。两者已被 reports.mjs 页面调用，不需要改页面。
工程量 quantityHint(filename)：未传、非字符串或 trim 后空字符串返回「请上传工程量表（单位 m3）」；否则返回「工程量表：」拼接 trim 后原名。
人工 labourHint(filename)：未传、非字符串或 trim 后空字符串返回「请上传人工表（单位 h）」；否则返回「人工表：」拼接 trim 后原名。
书名号式的「」不是输出的一部分。文件名保留内部空格、大小写、扩展名。示例 quantityHint(' A.XLSX ') 返回「工程量表：A.XLSX」。"""
        ref = upload(client, source, material("hints.md", hints.encode()))
        data = {
            "title": "施工日报双表的上传提示",
            "request_revision": 1,
            "initial_requirement": hints,
            "objectives": "现场人员一眼区分工程量与人工输入，已选文件可核对。",
            "scope": "独立两个 Task，Task A 仅改 ui/web/quantity.mjs，Task B 仅改 ui/web/labour.mjs。各自另建正式 Node 回归测试文件放 tests/ 下，与独立 Red/Green 分开。无前后依赖。",
            "constraints": "不要触碰其他代码、配置、测试和行业模型，不增依赖、不改 DSL、不读取私有数据。临时独立测试只在平台授权路径中。"
            "这是隔离的本地合成示例，全部业务规则已明确，依照原审批门禁执行。",
            "model_ref": "construction-daily 1.0.0",
            "decisions": "只返回显示文本，不过滤后缀，更不做业务计算或上传；不需要更改前端路由。",
            "acceptance": "按公开的提示规范验证字符串、空白、无参和非字符串输入，分别验证两个独立模块，保持原始回归通过，双子任务通过后合入签核。",
            "deliverables": "提交变更、正式行为测试和可由 Host 从仓库根目录构建的 SDK 源码。",
            "implementation_context": {
                "package_path": ".",
                "instructions": "工程仓库是已生成的 SDK 1.0.0 制表包。Host 负责最终构建与签名。",
            },
            "materials": [ref],
            "target_branch": "main",
        }
        owner = {
            "entity_id": str(uuid4()),
            "project_id": source["project_id"],
            "epoch": source["domain_epoch"],
        }
        write(
            path,
            {
                "owner": owner,
                "data": data,
                "command": uuid4().hex,
                "launch": uuid4().hex,
            },
        )
    draft = load(path)
    owner = draft["owner"]
    ticket = client.call(
        "domain.entity.put",
        **owner,
        type_ref=DOMAIN + ".ticket:1",
        expected_revision=0,
        command_id=draft["command"],
        data={"destination": target["project_id"], "data": draft["data"]},
    )
    opened = client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=ticket["revision"],
        command_id=draft["launch"],
    )
    write(OUTPUT / "launch.json", opened)
    print("Issued nested offer", opened["execution_id"], flush=True)


def current_ticket():
    records = load(OUTPUT / "ticket.json")["items"]
    if OUTPUT.name.startswith("service-live-"):
        selected = load(OUTPUT / "selected-ticket.json")["id"]
        records = [row for row in records if row["value"]["id"] == selected]
    (selected,) = [
        row
        for row in records
        if row["value"]["status"] not in ("cancelled", "rejected")
    ]
    return selected


def observe(client, *, delegation_id=None):
    src = load(OUTPUT / "sender.json")
    target = load(TARGET)
    source_root = load(OUTPUT / "launch.json")["execution_id"]
    out = client.call("query.workflow_delegation", **src, root=source_root)
    write(OUTPUT / "ticket.json", out)
    for ticket in out["items"]:
        row = ticket["value"]
        # Keep the whole ledger for audit. Fetch execution details only for
        # the reviewed revision so old runs cannot replace its snapshots.
        if delegation_id is not None and row["id"] != delegation_id:
            continue
        print(
            "Delegation",
            row["status"],
            row.get("diagnostic"),
            row.get("target_root"),
            row.get("planning"),
        )
        if not row.get("target_root"):
            continue
        root = row["target_root"]
        try:
            workflow = client.call("query.workflow_instance", **target, id=root)
            write(OUTPUT / "workflow.json", workflow)
            runtime = workflow["runtime"]
            print("Run", runtime["status"], "paused", runtime["paused"])
            for step in runtime["steps"]:
                if step["status"] != "queued":
                    print(
                        "Step",
                        step["step"],
                        step["status"],
                        step.get("session_id"),
                        str(step.get("reason", ""))[:240],
                    )
            manager = client.call(
                "query.orchestration", **target, root_instance_id=root
            )
            write(OUTPUT / "manager.json", manager)
            print("Manager", manager.get("record", {}).get("data", {}).get("status"))
            print(
                "Decisions",
                [
                    (r["id"], r["data"].get("status"))
                    for r in manager.get("decisions", [])
                ],
            )
        except RuntimeError as failure:
            print(str(failure)[:180])


def isolation(client):
    """Probe both public input copies and a withheld synthetic answer in real target scope."""
    src = load(OUTPUT / "sender.json")
    target = load(TARGET)
    private = OUTPUT / "withheld.json"
    if not private.exists():
        sample = material(
            "reserved-answer.md", ("private synthetic answer " + uuid4().hex).encode()
        )
        write(private, upload(client, src, sample))
    withheld = load(private)
    ticket = load(OUTPUT / "ticket.json")["items"][0]["value"]
    rows = client.call(
        "query.domain.entities",
        epoch=target["domain_epoch"],
        project_id=target["project_id"],
        types=["software-development.feature:1"],
    )
    work = next(
        row["data"] for row in rows["records"] if row["id"] == ticket["target_owner"]
    )
    assert work["origin"]["delegation_id"] == ticket["id"]
    assert withheld["material_id"] not in json.dumps(work)
    (public,) = work["materials"]
    assert public["project_id"] == target["project_id"]
    assert (
        public["sha256"]
        == load(OUTPUT / "proposal.json")["data"]["materials"][0]["sha256"]
    )

    def check(scope, ref):
        assert (
            client.call("material.describe", **scope, material_id=ref["material_id"])
            == ref
        )
        with client.request(
            "/materials/content", {**scope, "reference": ref}
        ) as stream:
            assert sha256(stream.read()).hexdigest() == ref["sha256"]
        extraction = client.call(
            "material.process",
            **scope,
            command_id=uuid4().hex,
            operation="inspect",
            materials=[ref],
        )
        assert extraction["materials"][0]["sha256"] == ref["sha256"]

    check(src, withheld)
    check(target, public)
    errors = {}
    for name, kwargs in (
        ("material.describe", {"material_id": withheld["material_id"]}),
        (
            "material.process",
            {
                "command_id": uuid4().hex,
                "operation": "inspect",
                "materials": [withheld],
            },
        ),
    ):
        try:
            client.call(name, **target, **kwargs)
        except RuntimeError as e:
            errors[name] = e.args[0]["data"]["code"]
    try:
        with client.request("/materials/content", {**target, "reference": withheld}):
            raise AssertionError("Target read withheld answer")
    except HTTPError as e:
        errors["download"] = json.load(e)["data"]["code"]
    assert errors == {
        "material.describe": "not_found",
        "material.process": "blocked",
        "download": "blocked",
    }, errors
    write(
        OUTPUT / "isolation.json",
        {
            "delegation_id": ticket["id"],
            "feature": ticket["target_owner"],
            "public_sha256": public["sha256"],
            "withheld_sha256": withheld["sha256"],
            "negative": errors,
        },
    )
    print("Public input verified, withheld answer refused", errors)


def resume(client):
    """Reconnect a historical failed ticket to the exact same recovered Feature."""
    src = load(OUTPUT / "sender.json")
    target = load(TARGET)
    old = load(OUTPUT / "mistaken-terminal.json")
    record = client.call("query.workflow_delegation", **src, delegation_id=old["id"])
    row = record["value"]
    assert old["status"] == row["status"] == "failed"
    for key in ("id", "digest", "target_owner", "target_root", "report_digest"):
        assert row[key] == old[key], key
    runtime = client.call("query.workflow_instance", **target, id=row["target_root"])[
        "runtime"
    ]
    assert runtime["owner_id"] == row["target_owner"]
    assert runtime["status"] in ("running", "waiting_confirmation", "completed")
    request = {
        **src,
        "command_id": uuid4().hex,
        "delegation_id": row["id"],
        "expected_revision": record["revision"],
        "reason": "原软件团队恢复同一 Feature 的两条 Task 后，恢复对原委托的观察。",
    }
    result = client.call("workflow.delegation.resume", **request)
    write(
        OUTPUT / "resume.json",
        {"request": request, "result": result, "feature_status": runtime["status"]},
    )
    repeated = client.call("workflow.delegation.resume", **request)
    assert repeated["value"]["operator_command"] == result["value"]["operator_command"]
    assert repeated["value"]["target_root"] == old["target_root"]
    assert (
        sum(
            item.get("prior_revision") == record["revision"] and "resumed_by" in item
            for item in repeated["value"]["events"]
        )
        == 1
    )
    print("Reattached source ticket", row["id"], row["target_root"])


def settled(client):
    """Require both projects to close on the same signed archive."""
    proof = load(OUTPUT / "engineering-proof.json")
    source = load(OUTPUT / "sender.json")
    old = load(OUTPUT / "ticket.json")["items"]
    (row,) = [r for r in old if r["value"]["id"] == proof["delegation"]]
    assert row["value"]["status"] == "reported"
    cmd = dict(
        **source,
        command_id=uuid4().hex,
        delegation_id=proof["delegation"],
        expected_revision=row["revision"],
        report_digest=proof["report_digest"],
    )
    accepted = load(OUTPUT / "accepted.json")
    assert client.call("workflow.delegation.review", **cmd) == accepted
    live = client.call(
        "query.workflow_delegation", **source, delegation_id=proof["delegation"]
    )
    ticket = live["value"]
    assert ticket["status"] == "accepted"
    assert ticket["report"]["package"] == proof["package"]
    assert ticket["report_digest"] == proof["report_digest"]
    assert ticket["root"] == load(OUTPUT / "launch.json")["execution_id"]
    assert ticket["target_root"] == proof["root"]
    states = {}
    for key, scope in (("root", source), ("target_root", load(TARGET))):
        view = client.call(
            "query.workflow_instance", **scope, id=ticket[key], view="status"
        )
        states[key] = {
            "id": ticket[key],
            "status": view["runtime"]["status"],
            "steps": [s["status"] for s in view["runtime"]["steps"]],
        }
        assert states[key]["status"] == "completed", states[key]
        assert set(states[key]["steps"]) == {"completed"}
    assert (
        sha256((OUTPUT / "delivered.zip").read_bytes()).hexdigest()
        == proof["package"]["archive_sha256"]
    )
    write(
        OUTPUT / "settled.json", {"states": states, "ticket": live, "replay": accepted}
    )
    print(
        "Both projects completed on the accepted archive",
        proof["package"]["archive_sha256"],
    )


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "task", choices=("setup", "submit", "observe", "isolation", "resume", "settled")
    )
    fn = parser.parse_args().task
    {
        "setup": setup,
        "submit": submit,
        "observe": observe,
        "isolation": isolation,
        "resume": resume,
        "settled": settled,
    }[fn](connect())
