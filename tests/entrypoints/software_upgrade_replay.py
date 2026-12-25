"""Compare frozen and new Feature revisions on an upgraded isolated Host."""

import argparse
import json
import tempfile
import time
from hashlib import sha256
from pathlib import Path
from uuid import uuid4

from domain_model_contract import ROOT, Client, activate, install, start, stop


def launch(c, epoch, defaults, title):
    project = c.call(
        "domain.project.create", epoch=epoch, title=title, command_id=uuid4().hex
    )["id"]
    scope = {"domain_epoch": epoch, "project_id": project}
    revision = c.call("query.execution_workspace", **scope)["active_project"][
        "revision"
    ]
    config = {
        k: defaults[k] for k in ("workflow_ref", "role_agent_bindings", "standard_ref")
    }
    config["orchestration"] = {"mode": "manual"}
    config["test_configuration"] = {
        "language": "JavaScript",
        "independent_runner": "node_test",
        "regression": {
            "runner": "node_test",
            "files": ["tests/contract.test.mjs"],
            "timeout_seconds": 30,
        },
    }
    saved = c.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=revision,
        payload=config,
    )
    request = {"title": title, "initial_requirement": "核对原工作流与新配置的隔离性"}
    owner = {"entity_id": str(uuid4()), "project_id": project, "epoch": epoch}
    item = c.call(
        "domain.entity.put",
        **owner,
        type_ref="software-development.feature:1",
        expected_revision=0,
        data=request,
        command_id=uuid4().hex,
    )
    started = c.call(
        "domain.workflow.start",
        **owner,
        expected_revision=item["revision"],
        mode="manual",
        command_id=uuid4().hex,
    )
    runtime = c.call("query.workflow_instance", **scope, id=started["execution_id"])[
        "runtime"
    ]
    assert runtime["role_agent_bindings"] == defaults["role_agent_bindings"]
    assert runtime["inputs"]["feature"] == request
    assert runtime["workflow_ref"] == saved["data"]["workflow_ref"]
    assert all(step["status"] == "queued" for step in runtime["steps"])
    return project, started["execution_id"], runtime


def verify_reviewer(runtime, revision):
    role = "software-development.role-reviewer:2"
    ident = "software-development.agent-reviewer-opencode-glm-5-3-flash:" + str(
        revision
    )
    assert runtime["role_agent_bindings"][role] == ident
    steps = runtime["plan"]["document"]["steps"]
    checked = {}
    for step in steps:
        if step["executor"].get("role_ref") != role:
            continue
        refs = step["access"]["tool_refs"]
        assert ("builtin-tool-spec-lint:2" in refs) == (revision == 6)
        assert (
            step["harness_permission_ref"] == "builtin-permission-harness-read-only:2"
        )
        checked[step["key"]] = refs
    assert set(checked) == {
        "requirements_review",
        "design_review",
        "plan_review",
        "review",
    }
    return {"agent": ident, "access": checked}


def exercise(host, previous, current, output, *, reviewer_upgrade=False, silent_upgrade=False):
    root = output / "data"
    child, url = start(host, root, None, output)
    try:
        c = Client(url, timeout=90)
        first = activate(c, install(c, previous))
        old = c.call("query.domain.active")["defaults"]
        expected = ":28" if silent_upgrade else ":20" if reviewer_upgrade else ":19"
        assert old["workflow_ref"].endswith(expected)
        assert old["standard_ref"].endswith(expected)
        project, execution, initial = launch(
            c, first, old, "Frozen previous software package"
        )
        installed = install(c, current)
        if silent_upgrade:
            # A compatible contract may activate in flight. It must never replace
            # the old project's frozen execution or its unstarted step contracts.
            epoch = activate(c, installed)
            assert epoch > first
            historical = c.call("query.workflow_instance", project_id=project,
                                domain_epoch=epoch, id=execution)["runtime"]
            for field in ("status", "active_plan_revision_id", "plan", "workflow_ref", "steps"):
                assert historical[field] == initial[field], field
        else:
            try:
                activate(c, installed)
            except RuntimeError as failure:
                assert failure.args[0]["data"]["code"] == "domain_busy", failure
            else:
                raise AssertionError("Package upgrade displaced an active workflow")
            scope = {"project_id": project, "domain_epoch": first}
            frozen = c.call("query.workflow_instance", **scope, id=execution)
            c.call(
                "workflow.cancel",
                **scope,
                command_id=uuid4().hex,
                target=execution,
                expected_revision=frozen["record"]["revision"],
                payload={
                    "plan_revision_id": initial["active_plan_revision_id"],
                    "control_version": initial["control_version"],
                    "reason": "End isolated historical run before upgrading",
                },
            )
            deadline = time.monotonic() + 30
            while True:
                historical = c.call("query.workflow_instance", **scope, id=execution)[
                    "runtime"
                ]
                if historical["status"] == "cancelled":
                    break
                if time.monotonic() >= deadline:
                    raise AssertionError("Cancel did not settle: " + historical["status"])
                time.sleep(0.4)
            epoch = activate(c, installed)
        new = c.call("query.domain.active")["defaults"]
        current_revision = ":29" if silent_upgrade else ":20"
        assert new["workflow_ref"].endswith(current_revision)
        assert new["standard_ref"].endswith(current_revision)
        _, _, latest = launch(c, epoch, new, "New software package")
    finally:
        stop(child)
    child, url = start(host, root, None, output)
    try:
        c = Client(url, timeout=90)
        replayed = c.call(
            "query.workflow_instance",
            project_id=project,
            domain_epoch=epoch,
            id=execution,
        )["runtime"]
        for key in (
            "workflow_ref",
            "plan",
            "active_plan_revision_id",
            "role_agent_bindings",
            "inputs",
        ):
            assert replayed[key] == initial[key], key
        assert (
            replayed["status"] == (initial["status"] if silent_upgrade else "cancelled")
            and replayed["steps"] == historical["steps"]
        )
        assert latest["active_plan_revision_id"] != replayed["active_plan_revision_id"]
        proof = {}
        if silent_upgrade:
            for runtime, lint, reviewer in [(replayed, 2, 8), (latest, 3, 9)]:
                role = "software-development.role-reviewer:2"
                agent = runtime["role_agent_bindings"][role]
                assert agent == f"software-development.agent-reviewer-opencode-glm-5-3-flash:{reviewer}"
                tools = {t for s in runtime["plan"]["document"]["steps"]
                         if s["executor"].get("role_ref") == role
                         for t in s["access"]["tool_refs"] if t.startswith("builtin-tool-spec-lint:")}
                assert tools == {f"builtin-tool-spec-lint:{lint}"}, tools
                proof[agent] = sorted(tools)
        if reviewer_upgrade:
            proof["previous_reviewer"] = verify_reviewer(replayed, 5)
            proof["latest_reviewer"] = verify_reviewer(latest, 6)
            for field in ("workflow_ref", "standard_ref"):
                assert old[field] == new[field]
            for role, agent in old["role_agent_bindings"].items():
                if role != "software-development.role-reviewer:2":
                    assert new["role_agent_bindings"][role] == agent
        return {
            **proof,
            "project": project,
            "execution": execution,
            "frozen": replayed["workflow_ref"],
            "latest": latest["workflow_ref"],
            "frozen_plan": replayed["active_plan_revision_id"],
            "previous_sha256": sha256(previous.read_bytes()).hexdigest(),
            "current_sha256": sha256(current.read_bytes()).hexdigest(),
        }
    finally:
        stop(child)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument(
        "--current",
        type=Path,
        default=ROOT
        / "tests/fixtures/domain-packages/software-development-current.zip",
    )
    parser.add_argument("--output", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--reviewer-upgrade", action="store_true")
    mode.add_argument("--silent-upgrade", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=args.output, prefix="replay-") as directory:
        result = exercise(
            args.host.resolve(),
            args.previous,
            args.current,
            Path(directory),
            reviewer_upgrade=args.reviewer_upgrade,
            silent_upgrade=args.silent_upgrade,
        )
    print(json.dumps(result))
    if args.output:
        report = (
            "silent-replay.json" if args.silent_upgrade else
            "reviewer-replay.json" if args.reviewer_upgrade else "legacy-replay.json"
        )
        (args.output / report).write_text(json.dumps(result, indent=2))
