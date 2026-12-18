"""A28. Exercise a missing Role binding and a missing managed runtime in one new project."""

import argparse
from pathlib import Path
from uuid import uuid4

from rsi import TASKS, Client, read, revision, scenario, workflow, write
from rsi_accounting import account
from rsi_host import installed_harnesses

ROLE = "domain-onboarding.role.analyst:1"
HARNESS = "builtin-harness-codex-managed:2"


def check(output, evidence):
    folder = output / "missing-runtime"
    folder.mkdir(mode=0o700)
    url = read(output / "ready.json")["url"]
    active = read(output / "active.json")
    epoch = active["epoch"]
    host = Client(url, timeout=600)
    assert not installed_harnesses(host, {HARNESS})
    project = host.rpc(
        "domain.project.create",
        {"epoch": epoch, "command_id": uuid4().hex, "title": "A28 未准备运行环境"},
    )["id"]
    agent = active["defaults"]["role_agent_bindings"][ROLE]
    c = Client(url, project, domain_epoch=epoch)
    flow = workflow(c, ROLE, *TASKS["analyst"][:2])
    data = {
        "epoch": epoch,
        "project": project,
        "role": ROLE,
        "agent": agent,
        "workflow": flow,
        "harness": HARNESS,
    }

    def save(bindings):
        return c.command(
            "project.configuration.update",
            project,
            revision(c),
            {
                "workflow_ref": flow,
                "role_agent_bindings": bindings,
                "orchestration": {"mode": "rust"},
            },
        )

    def execute(config):
        return c.command(
            "workflow.start",
            project,
            revision(c),
            {
                "work_configuration_ref": config["id"],
                "inputs": scenario("analyst", "P85"),
            },
        )

    try:
        missing = save({})
        data["missing_selection"] = missing["id"]
        execute(missing)
    except RuntimeError as error:
        assert "未绑定 Agent" in str(error)
        data["missing_binding"] = str(error)
        write(evidence, data)
    else:
        raise AssertionError("Unbound Role silently dispatched")
    assert not c.rpc("query.sessions")["sessions"]
    selected = save({ROLE: agent})
    data["selection"] = selected["id"]
    assert selected["data"]["role_agent_bindings"] == {ROLE: agent}
    try:
        c.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:999999"})
    except RuntimeError as error:
        assert "not_found" in str(error)
        data["missing_harness_revision"] = str(error)
        write(evidence, data)
    else:
        raise AssertionError("Unexpected fallback for a nonexistent Harness")
    assert not installed_harnesses(host, {HARNESS})

    def open_session():
        return c.command(
            "session.open",
            project,
            revision(c),
            {"agent": agent, "force_new": True, "work_type": "discussion"},
        )

    try:
        result = open_session()
        data["runtime_recovery"] = "automatic_first_use"
    except RuntimeError as error:
        data["missing_runtime"] = str(error)
        write(evidence, data)
        assert not c.rpc("query.sessions")["sessions"]
        host.rpc("runtime.prepare_harness", {"id": HARNESS})
        result = open_session()
        data["runtime_recovery"] = "explicit_prepare"
    assert installed_harnesses(host, {HARNESS}) == {HARNESS}
    assert c.rpc("query.project_configuration")["configuration"]["id"] == selected["id"]
    sid = result["id"]
    session = c.rpc("query.session", {"id": sid})["session"]
    assert session["agent"] == agent
    cfg = session["runtime_binding"]["agent_configuration"]
    assert cfg["harness_revision_id"] == HARNESS
    data["prepared_session"] = sid
    write(evidence, data)
    run = execute(selected)
    final = c.wait(
        lambda: c.rpc("query.workflow_instance", {"id": run["id"]})["record"]["data"],
        lambda d: (
            d["status"]
            in ("completed", "failed", "cancelled", "blocked", "needs_reconciliation")
        ),
        600,
    )
    write(folder / "run.json", final)
    assert final["status"] == "completed"
    step = final["steps"][-1]
    [receipt] = c.rpc(
        "workflow.outputs.read", {"id": run["id"], "ids": [step["outputs"]["receipt"]]}
    )["outputs"]
    usage = account(c, onboarding_root=output)
    binding = usage["sessions"][step["session_id"]]
    assert not binding["mismatches"] and binding["agent"] == agent
    assert binding["harness_ref"] == HARNESS and binding["effort"] == "high"
    assert binding["model"] == "gpt-6.2-sol" and usage["totals"]["observed_calls"] > 0
    assert receipt["immutable"] and receipt["data"]["value"]["extra_check"] is False
    data.update(
        run=run["id"], binding=binding, receipt=receipt["id"], totals=usage["totals"]
    )
    write(evidence, data)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--evidence", type=Path, required=True)
    args = p.parse_args()
    if not __debug__:
        p.error("Verification requires Python assertions")
    check(args.output.resolve(), args.evidence.resolve())
