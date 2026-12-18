"""Operate only the separate A23 fault drill through reviewed, exact IDs."""

import argparse
import os
import re
from pathlib import Path
from uuid import uuid4

import engineering_trial as trial
from client import Client
from engineering_approval import digest
from engineering_evidence_run import audit_agent_reads, audit_instance
from engineering_trial import load, write
from settlement_defect import probe
from settlement_fault import REPAIR
from settlement_fixed import confirm, inspect
from settlement_repair import copy_before_pr, git, introduce_fault
from settlement_trial import sha


def context():
    assert REPAIR.resolve() == REPAIR and not REPAIR.stat().st_mode & 0o077
    trial.OUTPUT, trial.HOST, trial.TARGET = (
        REPAIR,
        REPAIR / "host",
        REPAIR / "target.json",
    )
    settings = load(REPAIR / "bin/settings.json")
    assert settings["local"] == str(REPAIR / "loopback/trial.git")
    host = trial.connect()
    scope = load(trial.TARGET)
    assert host.call("query.workspace")["data_root"] == str(trial.HOST / "data/core")
    workspace = host.call("query.workspace", **scope)["active_project"]
    assert workspace["title"] == "Synthetic construction package"
    assert workspace["connection"] == {"repository": trial.REPO, "mainline": "main"}
    client = Client(
        host.origin, project=scope["project_id"], domain_epoch=scope["domain_epoch"]
    )
    return host, client


def tickets(host):
    run = load(REPAIR / "launch.json")["execution_id"]
    scope = load(REPAIR / "sender.json")
    receipt = host.call("query.workflow_delegation", **scope, root=run)
    ordered = sorted(receipt["items"], key=lambda r: r["value"]["request"]["revision"])
    assert len(ordered) in (1, 2)
    for revision, row in enumerate(ordered, 2):
        t = row["value"]
        assert t["root"] == run and t["source"] == scope["project_id"]
        request = t["request"]
        assert (
            request["entry"] == trial.ENTRY and request["request_key"] == "handoff-v1"
        )
        assert request["revision"] == request["data"]["request_revision"] == revision
        assert request["destination"] == load(trial.TARGET)["project_id"]
        print("Revision", revision, t["id"], t["status"], t.get("target_root"))
    write(REPAIR / "ticket.json", receipt)
    return ordered


def reject(host, old, token, opinion):
    assert len(opinion.strip()) >= 18
    frozen = load(REPAIR / "returned-v2/verified.json")
    assert digest(frozen) == token
    assert old["id"] == frozen["id"] and old["status"] == "reported"
    assert old["report_digest"] == frozen["report_digest"]
    assert old["report"]["package"]["archive_sha256"] == frozen["archive"]
    assert [frozen["cases"][str(i)]["verified"] for i in (12, 13, 20)] == [
        True,
        False,
        False,
    ]
    source = load(REPAIR / "sender.json")
    view = host.call("query.workflow_instance", **source, id=old["root"], view="detail")
    (step,) = [
        s for s in view["runtime"]["steps"] if s["status"] == "waiting_confirmation"
    ]
    assert step["step"] == "delegate" and step["outputs"]["result"]
    command = dict(
        **source,
        target=old["root"],
        expected_revision=view["record"]["revision"],
        command_id=uuid4().hex,
        payload={
            "step": step["step"],
            "execution_id": step["id"],
            "input_digest": step["input_digest"],
            "outputs": step["outputs"],
            "accept_result": False,
            "reason": "Codex 仅对独立合成缺陷副本确认退修。" + opinion,
        },
    )
    result = host.call("workflow.step.confirm", **command)
    assert result["accepted"]
    write(
        REPAIR / "returned-v2/decision.json",
        {"command": command, "result": result, "verified": token},
    )


def obsolete(host, old, repair):
    prior = old["value"]
    replacement = repair["value"]
    assert (
        prior["target_root"] != replacement["target_root"]
        and replacement["target_root"]
    )
    original = load(REPAIR / "returned-v2/verified.json")
    assert prior["report_digest"] == original["report_digest"]
    assert prior["status"] == "reported" and not prior.get("accepted")
    assert replacement["request"]["data"] == {
        **original["request"]["data"],
        "request_revision": 3,
        "repair_of": {
            "delegation_id": prior["id"],
            "report_digest": prior["report_digest"],
            "defect": original["defect"],
        },
    }
    command = dict(
        **load(REPAIR / "sender.json"),
        command_id=uuid4().hex,
        delegation_id=prior["id"],
        expected_revision=old["revision"],
        report_digest=prior["report_digest"],
    )
    try:
        host.call("workflow.delegation.review", **command)
    except RuntimeError as e:
        assert "委托已被后继修订取代" in str(e), e
        write(
            REPAIR / "returned-v2/obsolete.json",
            {"request": command, "error": str(e)[:400]},
        )
    else:
        raise AssertionError("Superseded version admitted")


def retry(client, tree, root, token, opinion):
    # Only retry a cleanly rejected merge of the stale target in this replica.
    view = tree[root]
    run = view["runtime"]
    (step,) = [s for s in run["steps"] if s["id"] == token]
    assert step["step"] in ("publication", "merge") and step["status"] == "failed"
    assert git("rev-parse", "main") == load(REPAIR / "fault.json")["to"]
    assert len(opinion.strip()) >= 18
    payload = {
        "step": step["step"],
        "execution_id": step["id"],
        "expected_step_revision": view["step_revisions"][step["id"]],
        "plan_revision_id": run["active_plan_revision_id"],
        "control_version": run["control_version"],
        "reason": opinion,
    }
    command = uuid4().hex
    result = client.command(
        "workflow.step.retry",
        root,
        view["record"]["revision"],
        payload,
        command_id=command,
    )
    write(
        REPAIR / "target-refresh.json",
        {"step": step, "request": payload, "command_id": command, "result": result},
    )


def accept_repair(host, old, current, token, opinion):
    """Only the offline A23 drill can be acknowledged by this test operator."""
    assert trial.HOST == REPAIR / "host"
    assert REPAIR.name == "p5-j2-fixed-2026121401"
    assert len(opinion.strip()) >= 18 and re.fullmatch("[a-f0-9]{64}", token)
    directory = REPAIR / "returned-v3"
    verified = load(directory / "verified.json")
    assert digest(verified) == token
    stale = load(REPAIR / "returned-v2/obsolete.json")
    assert stale["request"]["delegation_id"] == old["id"]
    assert "委托已被后继修订取代" in stale["error"]
    ticket = current["value"]
    assert ticket["status"] == "reported" and old["status"] == "reported"
    assert old["target_root"] != ticket["target_root"] == verified["target"]
    assert ticket["id"] == verified["id"]
    assert ticket["report_digest"] == verified["report_digest"]
    assert ticket["request"] == verified["request"]
    assert ticket["request"]["data"]["repair_of"]["delegation_id"] == old["id"]
    package = ticket["report"]["package"]
    prs = load(directory / "final-prs.json")
    assert prs["base"] == old["report"]["package"]["commit"]
    assert (
        package["commit"]
        == git("rev-parse", "main")
        == prs["instances"][0]["candidate"]
    )
    assert package["signature"]["status"] == "trusted"
    assert (
        sha(directory / "reported.zip")
        == package["archive_sha256"]
        == verified["archive"]
    )
    for count in (12, 13, 20):
        case = verified["cases"][str(count)]
        assert case["verified"]
        key = case["digest"]
        assert re.fullmatch("[a-f0-9]{64}", key)
        folder = directory / f"{count}-groups"
        evidence = load(folder / (key + ".json"))
        assert digest(evidence) == key and evidence["ok"]
        comparison = evidence["result"]["trial"]["comparison"]
        assert comparison["verified"] and comparison["checked_cells"] == 6 + count * 5
        assert comparison["actual_sha256"] == sha(folder / (key + ".xlsx"))
        assert comparison["expected_sha256"] == sha(
            REPAIR / "isolated-cases" / folder.name / "预期日报.xlsx"
        )
    command = dict(
        **load(REPAIR / "sender.json"),
        delegation_id=ticket["id"],
        expected_revision=current["revision"],
        report_digest=ticket["report_digest"],
        command_id=uuid4().hex,
    )
    record = {
        "command": command,
        "token": token,
        "opinion": opinion,
        "scope": "isolated fault repair only",
    }
    path = directory / "review.json"
    assert not path.exists()
    write(path, record)
    first = host.call("workflow.delegation.review", **command)
    again = host.call("workflow.delegation.review", **command)
    assert first == again and first["status"] == "accepted"
    old_after, new_after = tickets(host)
    assert old_after["value"] == old
    assert (
        new_after["value"] == first and new_after["revision"] == current["revision"] + 1
    )
    assert first["report_digest"] == ticket["report_digest"]
    write(path, {**record, "receipt": first, "replay": again})
    print("Isolated repair reviewed once", first["report_digest"])


def audit_repair(client, tree, root, pending, old, new, *, preview):
    """A single regression and repair Task on top of the defective report."""
    assert len(pending) == int(preview) and len(tree) == 2
    frozen = load(REPAIR / "returned-v2/verified.json")
    assert old["id"] == frozen["id"] and old["report_digest"] == frozen["report_digest"]
    assert new["request"]["data"]["repair_of"] == {
        "delegation_id": old["id"],
        "report_digest": old["report_digest"],
        "defect": frozen["defect"],
    }
    assert old["target_root"] != root == new["target_root"]
    base = old["report"]["package"]["commit"]
    assert (
        base
        == load(REPAIR / "returned-v2/candidate-proof.json")["instances"][0][
            "candidate"
        ]
    )
    directory = REPAIR / "returned-v3"
    directory.mkdir(mode=0o700, exist_ok=True)
    repository = (
        REPAIR
        / "host/data/software-development/projects"
        / client.project
        / "repository"
    )
    audit_agent_reads(REPAIR, repository.parent, tree)
    rows = [
        audit_instance(
            client,
            REPAIR,
            repository,
            key,
            view,
            root,
            preview=preview and key == root,
            repair_base=base,
        )
        for key, view in tree.items()
    ]
    assert rows[0]["instance"] == root
    assert len({r["pull_number"] for r in rows}) == 2
    candidate = rows[0]["candidate"]
    assert git("rev-parse", candidate + "^1") == base
    assert git("rev-parse", "main") == (base if preview else candidate)
    assert "groups.slice(0, 12)" in git("show", base + ":runtime/worker.mjs")
    assert "groups.slice(0, 12)" not in git("show", candidate + ":runtime/worker.mjs")
    if preview:
        (token,) = pending.keys()
        assert pending[token]["step"] == "approval"
        write(REPAIR / "candidate-proof.json", {"instances": rows, "request": token})
    else:
        assert candidate == new["report"]["package"]["commit"]
        assert rows == load(REPAIR / "candidate-proof.json")["instances"]
        write(directory / "final-prs.json", {"base": base, "instances": rows})


def main():
    assert __debug__
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "action",
        choices=(
            "backup",
            "fault",
            "inspect",
            "confirm",
            "retry",
            "probe",
            "return",
            "obsolete",
            "candidate",
            "audit",
            "accept-repair",
        ),
    )
    parser.add_argument("--token")
    parser.add_argument("--opinion")
    parser.add_argument("--acknowledgements", type=Path)
    args = parser.parse_args()
    if args.action == "backup":
        return copy_before_pr(args.token)
    host, client = context()
    if args.action == "fault":
        return introduce_fault()
    rows = tickets(host)
    current = rows[-1]["value"]
    if args.action == "probe":
        return probe(host, current)
    if args.action == "return":
        assert len(rows) == 1
        return reject(host, current, args.token, args.opinion)
    if args.action == "obsolete":
        old, new = rows
        return obsolete(host, old, new)
    if args.action == "accept-repair":
        old, new = rows
        return accept_repair(host, old["value"], new, args.token, args.opinion)
    root = current.get("target_root")
    if not root:
        assert args.action == "inspect"
        return
    tree, pending = inspect(REPAIR, client, root)
    if args.action == "confirm":
        assert re.fullmatch(r"[a-f0-9]{64}", args.token)
        return confirm(
            REPAIR,
            client,
            tree,
            root,
            pending[args.token],
            args.opinion,
            args.acknowledgements,
        )
    if args.action == "retry":
        assert len(rows) == 1
        return retry(client, tree, root, args.token, args.opinion)
    if args.action in ("candidate", "audit"):
        from settlement_fixed import audit

        if len(rows) == 1:
            assert args.action == "candidate"
            return audit(REPAIR, client, tree, root, pending, True)
        return audit_repair(
            client,
            tree,
            root,
            pending,
            rows[0]["value"],
            current,
            preview=args.action == "candidate",
        )


if __name__ == "__main__":
    main()
