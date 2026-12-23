"""Check the two production packages through their workbench and bearer boundaries.

Use an isolated Host, saved manual orchestration and no model, GitHub or signing
credentials. The test stops the actual submitted workflow before any approval.
It makes no claim of an approved design, a signed definition or delivery.

An onboarding request is accepted only where its work can run, so the second package
runs on a site prepared like an operator's (`operator_site`). Before that, the same
request on a bare Host must be refused with every gap in one message.
"""

import argparse
import json
import sys
import tempfile
import time
import urllib.request
from pathlib import Path
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "support"))
from operator_site import delegate_project, launcher, prepare_images, trust_publisher

from domain_client import onboarding_type
from domain_model_contract import ROOT, Client, activate, install, start, stop


def rejected(call, *args, **kwargs):
    try:
        call(*args, **kwargs)
    except RuntimeError as error:
        return error.args[0]["data"]["code"]
    raise AssertionError("Unexpected acceptance of an invalid operation")


def bearer(client, scope, role):
    grant = client.call(
        "service.grant", **scope, source="workbench-check", subject=role, role=role
    )

    def call(method, **params):
        request = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": {**scope, **params},
        }
        with urllib.request.urlopen(
            urllib.request.Request(
                client.origin + "/rpc",
                data=json.dumps(request).encode(),
                headers={
                    "Content-Type": "application/json",
                    "Authorization": "Bearer " + grant["token"],
                },
            ),
            timeout=20,
        ) as response:
            data = json.load(response)
        if "error" in data:
            raise RuntimeError(data["error"])
        return data["result"]

    def download(path):
        return urllib.request.urlopen(
            urllib.request.Request(
                client.origin + path,
                headers={"Authorization": "Bearer " + grant["token"]},
            ),
            timeout=20,
        )

    call.download = download
    return call


def configure(client, software, epoch, project, scope, noun):
    active = client.call("query.domain.active")
    defaults = active["defaults"]
    selection = {
        k: defaults[k] for k in ("standard_ref", "workflow_ref", "role_agent_bindings")
    }
    selection["orchestration"] = {"mode": "manual"}
    query = "query.execution_workspace" if software else "query.workspace"
    current = client.call(query, project_id=project, domain_epoch=epoch)[
        "active_project"
    ]
    if software:
        selection["test_configuration"] = {
            "language": "JavaScript",
            "independent_runner": "node_test",
            "regression": {
                "runner": "node_test",
                "files": ["tests/contract.test.mjs"],
                "image": "sha256:" + "a" * 64,
                "timeout_seconds": 30,
            },
        }
    client.call(
        "service.command",
        **scope,
        operation=noun + ".configure",
        command_id=uuid4().hex,
        expected_revision=current["revision"],
        input={"target": project, "payload": selection},
    )
    return selection


def wait_for(call, rid, expected):
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        current = call("service.get", request_id=rid)
        if expected(current):
            return current
        if current["status"] in ("completed", "failed", "cancelled"):
            raise AssertionError(
                (current["status"], current["error"], current["progress"])
            )
        time.sleep(0.3)
    raise AssertionError(
        ("timeout", current["status"], current["progress"], current["error"])
    )


def refused(client, archive):
    """One request on a Host that has nothing ready: one refusal that names all of it."""
    epoch = activate(client, install(client, archive))
    project = client.call(
        "domain.project.create", epoch=epoch, title="Bare", command_id=uuid4().hex
    )["id"]
    scope = {"project_id": project, "service": "domain-onboarding.intake", "version": 1}
    receipt = client.call(
        "service.submit",
        **scope,
        request_key=uuid4().hex,
        interaction_mode="interactive",
        files=[],
        input={"title": "归集验收资料", "request": "按工区归集。", "frontend": "workbench"},
    )
    request = receipt["request_id"]
    call = lambda method, **params: client.call(method, **scope, **params)
    try:
        wait_for(call, request, lambda r: False)
    except AssertionError:
        pass
    state = call("service.get", request_id=request)
    assert state["status"] == "failed", state["status"]
    stored = client.call(
        "query.domain.preflight", epoch=epoch, project_id=project, entity_id=request
    )
    gaps = [item for item in stored["items"] if item["status"] == "missing"]
    assert {gap["id"] for gap in gaps} == {
        "delegate.project",
        "github.identity",
        "images",
        "browser",
    }, stored
    assert not stored["passed"] and state["error"]["message"] == stored["message"]
    for gap in gaps:
        assert gap["detail"] in stored["message"] and gap["fix"] in stored["message"]
    workflow = client.call("query.domain.active")["defaults"]["workflow_ref"]
    records = client.call(
        "query.domain.entities",
        epoch=epoch,
        project_id=project,
        types=[onboarding_type(archive, workflow)],
    )["records"]
    assert not records, "a refused request registers nothing"


def exercise(client, archive, name):
    software = name == "software-development"
    noun = "feature" if software else "matter"
    epoch = activate(client, install(client, archive))
    project = client.call(
        "domain.project.create",
        epoch=epoch,
        title="Service intake",
        command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "service": name + ".intake", "version": 1}
    saved = configure(client, software, epoch, project, scope, noun)
    client.call("service.publish", **scope)
    submit = bearer(client, scope, "requester")
    review = bearer(client, scope, "reviewer")
    assert submit("service.describe")["modes"] == ["interactive"]
    assert rejected(client.call, "service.query", **scope, operation="launch", input={})
    assert rejected(
        client.call, "service.command", **scope, operation="receive", input={}
    )
    assert rejected(
        client.call,
        "service.query",
        **scope,
        operation=noun + ".list",
        input={"project_id": "other"},
    )
    assert rejected(submit, "service.command", operation=noun + ".configure", input={})
    request = {
        "request_key": uuid4().hex,
        "interaction_mode": "interactive",
        "input": {"title": "归集验收资料", "request": "按工区归集日报，独立核算总数。"},
    }
    receipt = submit("service.submit", **request)
    assert submit("service.submit", **request) == receipt
    request_id = receipt["request_id"]
    prompt = wait_for(
        submit, request_id, lambda r: r["status"] == "waiting_interaction"
    )["interaction"]
    decision = {
        "request_id": request_id,
        "command_id": uuid4().hex,
        "interaction_id": prompt["interaction_id"],
        "revision": prompt["revision"],
        "action": "confirm",
        "answer": {"clarification": "统计来源是本项目的样例，按来源编号去重。"},
    }
    assert rejected(submit, "service.respond", **decision) == "permission_denied"
    answer = review("service.respond", **decision)
    assert review("service.respond", **decision) == answer
    pending = wait_for(
        submit,
        request_id,
        lambda r: (r["progress"] or {}).get("workflow_status") is not None,
    )
    refs = (
        ["software-development.feature:1"]
        if software
        else [
            onboarding_type(archive, client.call("query.domain.active")["defaults"]["workflow_ref"]),
            "domain-onboarding.tracking:1",
        ]
    )
    records = client.call(
        "service.query",
        **scope,
        operation=noun + ".list",
        input={"types": refs, "limit": 100},
    )["records"]
    owners = [row for row in records if row["type_ref"] == refs[0]]
    assert [row["id"] for row in owners] == [request_id]
    original = owners[0]["data"]
    assert (
        request["input"]["request"]
        in original["initial_requirement" if software else "request"]
    )
    assert (
        decision["answer"]["clarification"]
        in original["summary" if software else "request"]
    )
    if not software:
        links = [row for row in records if row["type_ref"] == refs[1]]
        assert len(links) == 1 and links[0]["data"]["matter"] == request_id
    config = client.call(
        "service.query",
        **scope,
        operation=noun + ".configuration",
        input={"owner_id": request_id, "view": "start"},
    )["configuration"]
    for key in ("workflow_ref", "standard_ref", "role_agent_bindings"):
        assert saved[key] == config["data"][key]
    assert pending["result"] is None
    command = {"command_id": uuid4().hex, "request_id": request_id}
    cancel = submit("service.cancel", **command)
    assert submit("service.cancel", **command) == cancel
    state = wait_for(submit, request_id, lambda r: r["status"] == "cancelled")
    assert state["result"] is None and not state["files"]
    assert rejected(
        review, "service.respond", **{**decision, "command_id": uuid4().hex}
    )
    return {
        "domain": name,
        "epoch": epoch,
        "project": project,
        "service": scope["service"],
        "request_id": request_id,
        "configuration": config["id"],
        "standalone_workflow": saved["workflow_ref"],
        "enterprise_queue": len(owners),
        "before_cancel": pending["progress"],
        "after_cancel": state["status"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument(
        "--software", type=Path, default=ROOT / "target/web/software-development.zip"
    )
    parser.add_argument(
        "--onboarding", type=Path, default=ROOT / "target/web/domain-onboarding.zip"
    )
    args = parser.parse_args()
    for archive, name in [
        (args.software, "software-development"),
        (args.onboarding, "domain-onboarding"),
    ]:
        with tempfile.TemporaryDirectory(prefix="workbench-services-") as directory:
            root = Path(directory)
            onboarding = name == "domain-onboarding"
            host = args.host.resolve()
            if onboarding:
                bare = root / "bare"
                bare.mkdir()
                process, origin = start(host, bare / "dataset", None, bare)
                try:
                    refused(Client(origin, timeout=75), archive)
                finally:
                    stop(process)
                host = launcher(host, root)
            process, origin = start(host, root / "dataset", None, root)
            try:
                if onboarding:
                    operator = Client(origin, timeout=75)
                    delegate_project(operator, args.software, install, activate)
                    prepare_images(operator, args.software, args.onboarding)
                    trust_publisher(operator, root)
                print(
                    json.dumps(
                        exercise(Client(origin, timeout=75), archive, name),
                        ensure_ascii=False,
                    ),
                    flush=True,
                )
            finally:
                stop(process)


if __name__ == "__main__":
    main()
