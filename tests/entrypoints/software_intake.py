"""Check the versioned request on an isolated real Host. No live model, remote or approval."""

import argparse
import json
import tempfile
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

import delegation_smoke as delegation
from domain_model_contract import ROOT, Client, activate, install, start, stop
from report_materials import material
from report_package import upload


def verify_capabilities_and_budget(archive, defaults):
    # Developers need material.process for OCR trials. Keep other readers
    # inspection-only so session recovery does not require effect review.
    with ZipFile(archive) as package:
        records = {}
        for path in package.namelist():
            if path.startswith("configurations/") and path.endswith(".json"):
                row = json.loads(package.read(path))
                if "identity" in row:
                    records[f"{row['identity']}:{row['revision']}"] = row
    verified = []
    developer_verified = False
    for role, ref in defaults["role_agent_bindings"].items():
        if not role.startswith("software-development.role-") or "team-manager:" in role:
            continue
        capability = records[records[ref]["capability_ref"]]
        tools = [
            tool
            for tool in capability["tools"]
            if tool.startswith("builtin-tool-material-")
        ]
        if role.startswith("software-development.role-developer:"):
            assert tools == ["builtin-tool-material-process:7"], (role, tools)
            developer_verified = True
            continue
        assert tools == ["builtin-tool-material-inspect:2"], (role, tools)
        verified.append(role)
    assert developer_verified and len(verified) >= 5
    plan = records[defaults["workflow_ref"]]["data"]
    budget = next(
        step["budget"] for step in plan["steps"] if step["key"] == "product_acceptance"
    )
    assert budget["timeout_seconds"] >= 1800
    return len(verified), budget


def exercise(client, archive):
    installed = install(client, archive)
    epoch = activate(client, installed)
    active = client.call("query.domain.active")
    defaults = active["defaults"]
    readers, review_budget = verify_capabilities_and_budget(archive, defaults)
    project = client.call(
        "domain.project.create",
        epoch=epoch,
        title="Intake contract",
        command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    workspace = client.call("query.execution_workspace", **scope)
    settings = {
        k: defaults[k]
        for k in (
            "workflow_ref",
            "role_agent_bindings",
            "standard_ref",
            "orchestration",
        )
    }
    assert defaults["orchestration"]["mode"] == "agent-auto"
    settings["orchestration"] = {"mode": "manual"}
    settings["test_configuration"] = {
        "language": "JavaScript",
        "independent_runner": "node_test",
        "regression": {
            "runner": "node_test",
            "files": ["tests/contract.test.mjs"],
            "image": "sha256:" + "a" * 64,
            "timeout_seconds": 30,
        },
    }
    saved = client.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=workspace["active_project"]["revision"],
        payload=settings,
    )
    refs = [
        upload(client, scope, material("notes.md", "样例说明".encode())),
        upload(client, scope, material("cases.csv", b"case,value\nA,0\n")),
    ]
    fields = {
        "title": "Controlled sample",
        "initial_requirement": "对照工区归集样例",
        "request_revision": 1,
        "origin": {"kind": "manual"},
        "materials": refs,
        "scope": "一个工区",
        "constraints": "不推断计量单位",
        "examples": "A 为空时单独列示",
        "acceptance": "A 的有效值为零",
        "deliverables": "结果报表",
    }
    owner = {
        "entity_id": str(uuid4()),
        "project_id": project,
        "epoch": epoch,
        "type_ref": "software-development.feature:1",
    }

    def put(data, expected=0):
        return client.call(
            "domain.entity.put",
            **owner,
            expected_revision=expected,
            data=data,
            command_id=uuid4().hex,
        )

    def reject(data, expected=0):
        try:
            put(data, expected)
        except RuntimeError:
            return
        raise AssertionError("unexpected acceptance of altered or stale request")

    reject(
        {
            **fields,
            "origin": {
                "kind": "delegated",
                "source_project": project,
                "delegation_id": "b" * 64,
                "requirement_digest": "f" * 64,
            },
        }
    )
    reject({**fields, "origin": {"kind": "improvement"}})
    reject({**fields, "materials": [{**refs[0], "sha256": "0" * 64}]})
    first = put(fields)
    assert first["data"] == fields
    reject(fields, first["revision"])
    updated = {
        **fields,
        "request_revision": 2,
        "materials": refs[1:],
        "summary": "范围已修订",
    }
    current = put(updated, first["revision"])
    assert current["data"] == updated and current["revision"] == 2
    selection = client.call(
        "query.work_configuration", **scope, owner_id=owner["entity_id"], view="start"
    )
    assert selection["configuration"]["id"] == saved["id"]
    assert (
        selection["configuration"]["data"]["role_agent_bindings"]
        == defaults["role_agent_bindings"]
    )
    # Manual driver keeps the initial stage and all external Harness calls idle.
    start = {
        "epoch": epoch,
        "project_id": project,
        "entity_id": owner["entity_id"],
        "mode": "manual",
        "expected_revision": current["revision"],
        "command_id": uuid4().hex,
    }
    launch = client.call("domain.workflow.start", **start)
    assert client.call("domain.workflow.start", **start) == launch
    view = client.call("query.workflow_instance", **scope, id=launch["execution_id"])
    runtime = view["runtime"]
    candidate_review = next(
        step
        for step in runtime["plan"]["document"]["steps"]
        if step["key"] == "product_acceptance"
    )
    assert candidate_review["budget"]["timeout_seconds"] == review_budget["timeout_seconds"]
    assert runtime["inputs"]["feature"] == updated
    assert runtime["role_agent_bindings"] == defaults["role_agent_bindings"]
    assert (
        runtime["inputs"]["test_configuration"]["regression"]
        == settings["test_configuration"]["regression"]
    )
    reject({**updated, "request_revision": 3}, current["revision"])
    # One dispatch grants exactly the PR phase. Its pending approval still
    # requires express permission to prepare, without signing or executing it.
    dispatch = {
        **scope,
        "expected_revision": view["record"]["revision"],
        "target": launch["execution_id"],
    }
    payload = {
        "steps": ["phase_delivery"],
        "reason": "Check bounded PR authorization",
        "plan_revision_id": runtime["active_plan_revision_id"],
        "control_version": runtime["control_version"],
    }
    try:
        client.call(
            "workflow.segment.dispatch",
            **dispatch,
            payload=payload,
            command_id=uuid4().hex,
        )
    except RuntimeError as error:
        assert "人审" in str(error), error
    else:
        raise AssertionError("phase escaped its human gate")
    grant = {
        **dispatch,
        "command_id": uuid4().hex,
        "payload": {**payload, "include_human": True, "prepare_human_requests": True},
    }
    receipt = client.call("workflow.segment.dispatch", **grant)
    assert receipt == client.call("workflow.segment.dispatch", **grant)
    members = [
        step["key"]
        for step in runtime["plan"]["document"]["steps"]
        if step.get("stage") == "phase_delivery"
    ]
    assert receipt["phases"] == ["phase_delivery"], receipt
    assert members and receipt["operation_count"] == len(members), (receipt, members)
    inbound = delegated_feature(client, scope, defaults, saved)
    return {
        "workflow": defaults["workflow_ref"],
        "inspection_only_roles": readers,
        "materials": len(refs),
        "revision": current["revision"],
        "delegation": inbound,
        "standard": defaults["standard_ref"],
        "dispatch": receipt["phases"],
        "included_operations": receipt["operation_count"],
    }


def delegated_feature(client, target, defaults, saved):
    """Use a real offer from a second domain and stop before any engineering work."""
    example = (
        (ROOT / "plugins/domain-onboarding/DELEGATION.md")
        .read_text()
        .split("```json")[1]
        .split("```")[0]
    )
    offer = json.loads(example)
    sender = "feature-sender"
    with tempfile.TemporaryDirectory(prefix="feature-sender-") as directory:
        binary = delegation.build(
            Path(directory), sender, True, nested=True, entry=offer["entry"]
        )
    delegation.install(client, sender, binary)
    source = delegation.project(client, sender)
    entry = {
        "name": offer["entry"],
        "sources": [source["project_id"]],
        "automatic": False,
        "origin_field": "origin",
        "result_ports": ["result"],
        "type_ref": "software-development.feature:1",
        "workflow_ref": defaults["workflow_ref"],
    }
    client.call(
        "workflow.delegation.publish", **target, entry=entry, expected_revision=0
    )
    entries = client.call("query.workflow_delegation", **target, view="entries")
    assert entries["items"][0]["value"] == {**entry, "trust": "external"}, entries
    attachment = upload(client, source, material("sample.csv", b"area,total\nA,15\n"))
    data = {**offer["data"], "materials": [attachment]}

    def submit(incomplete=False):
        owner = {
            "entity_id": str(uuid4()),
            "project_id": source["project_id"],
            "epoch": source["domain_epoch"],
        }
        ticket = client.call(
            "domain.entity.put",
            **owner,
            type_ref=sender + ".ticket:1",
            expected_revision=0,
            command_id=uuid4().hex,
            data={
                "destination": target["project_id"],
                "data": {
                    k: v for k, v in data.items() if not incomplete or k != "acceptance"
                },
            },
        )
        root = client.call(
            "domain.workflow.start",
            **owner,
            expected_revision=ticket["revision"],
            command_id=uuid4().hex,
        )["execution_id"]
        if incomplete:
            import time

            for _ in range(120):
                status = client.call("query.workflow_instance", **source, id=root)[
                    "runtime"
                ]["status"]
                if status == "failed":
                    break
                time.sleep(0.1)
            assert status == "failed", status
            assert not client.call("query.workflow_delegation", **source, root=root)[
                "items"
            ]
            assert not client.call(
                "query.workflow_delegation", **target, view="received"
            )["items"]
            return
        received = delegation.wait_for(client, source, root, "received")["value"]
        assert received["member"] != root
        inbox = client.call(
            "query.workflow_delegation",
            **target,
            view="received",
            delegation_id=received["id"],
        )
        assert inbox["value"]["id"] == received["id"]
        return root, {
            **target,
            "delegation_id": received["id"],
            "expected_revision": inbox["revision"],
            "command_id": uuid4().hex,
        }

    submit(incomplete=True)
    declined, decline = submit()
    client.call(
        "workflow.delegation.reject", **decline, reason="Out of scope for this trial"
    )
    declined_ticket = delegation.wait_for(client, source, declined, "rejected")["value"]
    assert not declined_ticket.get("target_root")
    root, admit = submit()
    accepted = client.call("workflow.delegation.accept", **admit)
    assert accepted == client.call("workflow.delegation.accept", **admit)
    running = delegation.wait_for(client, source, root, "running")
    started = running["value"]
    assert started["selection"] == saved["id"]
    child = client.call("query.workflow_instance", **target, id=started["target_root"])[
        "runtime"
    ]
    assert (
        child["workflow_ref"] == defaults["workflow_ref"]
        and child["owner_id"] == started["target_owner"]
    )
    feature = child["inputs"]["feature"]
    assert feature["origin"] == {
        "kind": "delegated",
        "delegation_id": started["id"],
        "source_project": source["project_id"],
        "requirement_digest": started["digest"],
    }
    (copied,) = feature["materials"]
    assert (
        copied["project_id"] == target["project_id"]
        and copied["sha256"] == attachment["sha256"]
    )
    assert {k: feature[k] for k in data if k != "materials"} == {
        k: v for k, v in data.items() if k != "materials"
    }
    assert all(step["status"] == "queued" for step in child["steps"])
    # Withdrawal prevents further delivery, including newly copied files,
    # but must not prevent cancellation of the admitted, exact child.
    client.call(
        "workflow.delegation.publish",
        **target,
        entry={**entry, "sources": []},
        expected_revision=entries["items"][0]["revision"],
    )
    running = delegation.wait_for(client, source, root, "blocked")
    assert running["value"]["target_root"] == started["target_root"]
    client.call(
        "workflow.delegation.cancel",
        **source,
        delegation_id=started["id"],
        expected_revision=running["revision"],
        command_id=uuid4().hex,
        reason="End admission test",
    )
    cancelled = delegation.wait_for(client, source, root, "cancelled")["value"]
    child = client.call("query.workflow_instance", **target, id=started["target_root"])[
        "runtime"
    ]
    assert child["status"] == "cancelled"
    return {
        "entry": entry["name"],
        "nested": True,
        "declined": declined_ticket["status"],
        "started": started["status"],
        "stopped": cancelled["status"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument(
        "--archive",
        type=Path,
        default=ROOT
        / "tests/fixtures/domain-packages/software-development-current.zip",
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="software-intake-") as directory:
        root = Path(directory)
        process, origin = start(args.host.resolve(), root / "dataset", None, root)
        try:
            # Match a cold worker's separate 45 s describe + 15 s request budgets.
            # Do not lower the workflow checks or replay an ambiguous activation.
            print(json.dumps(exercise(Client(origin, timeout=75), args.archive)))
        finally:
            stop(process)


if __name__ == "__main__":
    main()
