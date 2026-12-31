"""Run the same frozen, public J2 requirement through the fixed Feature Standard.

A fresh private Host and a separately initialized loopback repository are
mandatory. Never copy project databases, origin attestations, approvals,
sessions, hidden examples or released engineering work into the comparison.
"""

import argparse
import hashlib
import os
import re
import subprocess
from pathlib import Path
from uuid import uuid4

import engineering_trial as trial
import intake
import settlement_sender
from client import Client
from engineering_approval import digest, reviewed_risks
from engineering_evidence_run import audit_agent_reads, audit_instance, collect_agents
from engineering_host import is_isolated_trial
from engineering_trial import load, write
from settlement_trial import HERE
from verify_project_regression import read_output
from workflow_observer import read_workflow_tree


def launch(out, reference, client):
    scope = load(trial.TARGET)
    project = load(out / "saved.json")
    assert project["data"]["orchestration"]["mode"] == "rust"
    assert not (out / "launch.json").exists()
    current = load(out / "discovery.json")["revision"]
    assert load(reference / "discovery.json")["revision"] == current
    assert load(reference / "unimplemented.json") == load(out / "unimplemented.json")
    assert load(reference / "fixtures.json") == load(out / "fixtures.json")
    tickets = load(reference / "ticket.json")["items"]
    (active,) = [t["value"] for t in tickets if t["value"]["request"]["revision"] == 2]
    assert (
        active["source_basis"]["output_id"]
        == load(reference / "sealed-2.json")["signed"]["output"]
    )
    assert active["request"]["entry"] == trial.ENTRY
    data = active["request"]["data"].copy()
    assert data["request_revision"] == 2
    allowed = {
        hashlib.sha256(f.read_bytes()).hexdigest(): f
        for f in (out / "samples/public").iterdir()
        if f.name in ("工程量.xlsx", "人工.xlsx", "口径示例.png")
    }
    public = digest(data)
    refs = data.pop("materials")
    assert refs and len({r["sha256"] for r in refs}) == len(refs)
    assert "origin" not in data
    # The fixed arm deliberately has a small, declared sender. Its official
    # offer leaves the software Feature and all approvals unchanged.
    sender = out / "sender"
    sender.mkdir(mode=0o700)
    binary = settlement_sender.build(sender)
    trial.delegation.install(client, trial.DOMAIN, binary)
    source = trial.delegation.project(client, trial.DOMAIN)
    write(out / "sender.json", source)
    assert intake.publish_software(client, trial.HOST, source) == scope["project_id"]
    uploaded = [
        trial.upload(
            client, source, trial.material(r["name"], allowed[r["sha256"]].read_bytes())
        )
        for r in refs
    ]
    assert [m["sha256"] for m in uploaded] == [r["sha256"] for r in refs]
    owner = {
        "project_id": source["project_id"],
        "epoch": source["domain_epoch"],
        "entity_id": str(uuid4()),
    }
    entity = client.call(
        "domain.entity.put",
        **owner,
        type_ref=trial.DOMAIN + ".ticket:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data={
            "destination": scope["project_id"],
            "data": dict(data, materials=uploaded),
        },
    )
    command = dict(
        **owner, expected_revision=entity["revision"], command_id=uuid4().hex
    )
    result = client.call("domain.workflow.start", **command)
    assert client.call("domain.workflow.start", **command) == result
    write(
        out / "launch.json",
        {
            **result,
            "command": command,
            "baseline": current,
            "reference": active["id"],
            "original_requirement_digest": public,
            "business_digest": digest(data),
            "materials": uploaded,
        },
    )
    print("Fixed Feature", result["execution_id"], current)


def inspect(out, client, root):
    tree = read_workflow_tree(client, root, representation="detail")
    assert all(v["runtime"]["project_id"] == client.project for v in tree.values())
    write(out / "tree.json", tree)
    approvals = out / "approvals"
    approvals.mkdir(exist_ok=True)
    pending = {}
    for ident, view in tree.items():
        run = view["runtime"]
        assert run["root_instance_id"] == root
        print(
            ident,
            run["status"],
            [
                (s["step"], s["status"], str(s.get("reason") or "")[:140])
                for s in run["steps"]
                if s["status"] != "queued"
            ],
        )
        for step in run["steps"]:
            if step["status"] != "waiting_confirmation":
                continue
            assert step["step"] in (
                "requirements_review",
                "design_review",
                "plan_review",
                "approval",
            )
            assert ident == root and step["outputs"]
            outputs = {}
            for source in run["steps"]:
                if source["status"] not in ("completed", "waiting_confirmation"):
                    continue
                for name in source["outputs"].values():
                    value = read_output(client, ident, name)
                    assert value["execution_id"] == source["id"]
                    outputs[name] = {
                        "step": source["step"],
                        "execution": source["id"],
                        "value": value["value"],
                    }
            proof = {
                "scope": {
                    "project": client.project,
                    "epoch": client.domain_epoch,
                    "root": ident,
                },
                "step": step["step"],
                "execution_id": step["id"],
                "input_digest": step["input_digest"],
                "outputs": step["outputs"],
                "evidence": outputs,
            }
            token = digest(proof)
            path = approvals / (token + ".json")
            if not path.exists():
                write(path, proof)
            assert load(path) == proof
            pending[token] = proof
            print("Review", step["step"], token)
    return tree, pending


def confirm(out, client, tree, root, proof, reason, risk_path=None):
    assert len(reason.strip()) >= 18
    payload = {k: proof[k] for k in ("step", "execution_id", "input_digest", "outputs")}
    if proof["step"] == "approval":
        gate = load(out / "candidate-proof.json")
        assert gate["request"] == digest(proof)
        items = reviewed_risks(
            proof["evidence"], risk_path, gate["instances"][0]["candidate"]
        )
        if items:
            payload["acknowledgements"] = items
    else:
        assert not risk_path
    payload.update(
        accept_result=False, reason="Codex 经授权仅代签本次隔离合成固定对照。" + reason
    )
    command = "synthetic-fixed-" + digest(payload)
    receipt = client.command(
        "workflow.step.confirm",
        root,
        tree[root]["record"]["revision"],
        payload,
        command_id=command,
    )
    assert receipt["accepted"]
    write(
        out / "approvals" / (command + "-receipt.json"),
        {
            "command_id": command,
            "snapshot": digest(proof),
            "request": payload,
            "result": receipt,
        },
    )
    print("Signed", proof["step"], digest(proof))


def recovery_handoff(out, client, root):
    """Identify a real Rust recovery handoff without switching drivers ourselves."""
    snapshot = client.rpc("query.workflow_driver", {"id": root})
    assert snapshot["root_instance_id"] == root
    driver = snapshot["driver"]
    data = driver["data"]
    if data["mode"] == "rust":
        assert not (out / "automatic-handoff.json").exists()
        return None
    assert (
        data["mode"] == "agent-workflow"
        and data["origin"]["kind"] == "driver"
        and data["origin"]["driver_id"] == driver["id"]
        and data["origin"]["epoch"] + 1 == data["epoch"]
        and data["recovery_execution_id"]
        and data["controller_id"]
    )
    path = out / "automatic-handoff.json"
    if not path.exists():
        write(path, driver)
    assert load(path)["data"]["controller_id"] == data["controller_id"]
    return data


def audit(out, client, tree, root, pending, preview):
    assert len(tree) == 3 and len(pending) == int(preview)
    repository = (
        out / "host/data/software-development/projects" / client.project / "repository"
    )
    audit_agent_reads(out, repository.parent, tree)
    rows = [
        audit_instance(
            client, out, repository, key, view, root, preview=preview and key == root
        )
        for key, view in tree.items()
    ]
    assert len({row["pull_number"] for row in rows}) == 3
    if preview:
        (token,) = pending.keys()
        assert pending[token]["step"] == "approval"
        write(out / "candidate-proof.json", {"instances": rows, "request": token})
        return
    assert (
        subprocess.check_output(
            ["git", "-C", out / "loopback/trial.git", "rev-parse", "main"], text=True
        ).strip()
        == rows[0]["candidate"]
    )
    driver = recovery_handoff(out, client, root)
    actors = collect_agents(client, out, tree, recovery_driver=driver)
    assert set(actors["signed_gates"]) == {
        "requirements_review",
        "design_review",
        "plan_review",
        "approval",
    }
    managers = [a for a in actors["actors"] if a["operation"] == "manager"]
    assert len(managers) == int(driver is not None)
    if driver:
        history = actors["revision_history"][root]["history"]
        assert any(
            r["type"] == "workflow_execution_history"
            and r["data"]["id"] == driver["recovery_execution_id"]
            and r["data"]["status"] == "failed"
            for r in history
        )
    assert len({a["harness"] for a in actors["actors"]}) == 5
    write(
        out / "fixed-proof.json",
        {
            "instances": rows,
            "source": load(out / "launch.json"),
            "pure_fixed": driver is None,
            "automatic_handoff": driver,
        },
    )


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "action",
        choices=(
            "setup",
            "launch",
            "inspect",
            "confirm",
            "return-plan",
            "candidate",
            "audit",
        ),
    )
    p.add_argument("--token")
    p.add_argument("--opinion")
    p.add_argument("--acknowledgements", type=Path)
    args = p.parse_args()
    out = HERE.with_name("p5-j2-fixed-20261214")
    assert (
        __debug__
        and is_isolated_trial(out.resolve())
        and not out.stat().st_mode & 0o077
    )
    trial.OUTPUT, trial.HOST, trial.TARGET = out, out / "host", out / "target.json"
    assert re.fullmatch(
        r"http://127\.0\.0\.1:[1-9]\d*", load(trial.HOST / "ready.json")["url"]
    )
    assert load(out / "bin/settings.json")["local"] == str(out / "loopback/trial.git")
    test = trial.connect()
    test.timeout = 90
    if args.action == "setup":
        return trial.setup(test, mode="rust")
    scope = load(trial.TARGET)
    cfg = test.call("query.workspace", **scope)["active_project"]
    assert cfg["id"] == scope["project_id"]
    assert cfg["title"] == "Synthetic construction package"
    assert cfg["connection"] == {"repository": trial.REPO, "mainline": "main"}
    if args.action == "launch":
        return launch(out, HERE, test)
    client = Client(
        test.origin, project=scope["project_id"], domain_epoch=scope["domain_epoch"]
    )
    launch_record = load(out / "launch.json")
    records = test.call(
        "query.workflow_delegation",
        **load(out / "sender.json"),
        root=launch_record["execution_id"],
    )
    write(out / "ticket.json", records)
    if not records["items"]:
        assert args.action == "inspect"
        print("Awaiting offer")
        return
    (ticket,) = [t["value"] for t in records["items"]]
    assert ticket["request"]["entry"] == trial.ENTRY
    assert ticket["request"]["destination"] == scope["project_id"]
    assert ticket["request"]["revision"] == 2
    data = ticket["request"]["data"].copy()
    assert data.pop("materials") == launch_record["materials"]
    assert digest(data) == launch_record["business_digest"]
    print("Fixed delegation", ticket["id"], ticket["status"], ticket.get("diagnostic"))
    root = ticket.get("target_root")
    if not root:
        assert args.action == "inspect"
        return
    tree, pending = inspect(out, client, root)
    driver = recovery_handoff(out, client, root)
    if driver and args.action in ("inspect", "confirm", "return-plan") and pending:
        # A controller can create a formal approval for this exact step. It must
        # be resolved through that request, not by bypassing the decision queue.
        import engineering_approval

        (proof,) = pending.values()
        waiting = client.rpc("query.orchestration", {"root_instance_id": root})
        for row in waiting["decisions"]:
            if row["data"]["status"] != "pending":
                continue
            operation = row["data"]["request"]
            assert operation["operation"] == "workflow.step.confirm"
            assert operation["arguments"]["execution_id"] == proof["execution_id"]
            if args.action == "confirm" and proof["step"] == "approval":
                gate = load(out / "candidate-proof.json")
                assert gate["request"] == digest(proof)
                reviewed_risks(
                    proof["evidence"],
                    args.acknowledgements,
                    gate["instances"][0]["candidate"],
                )
            args.task = {
                "inspect": "review",
                "confirm": "approve",
                "return-plan": "return-plan",
            }[args.action]
            return engineering_approval.run(args)
        if args.action == "confirm":
            raise ValueError("Wait for the controller's approval request")
    if args.action == "return-plan":
        raise ValueError("Only a pending controller request can be rejected here")
    if args.action == "confirm":
        return confirm(
            out,
            client,
            tree,
            root,
            pending[args.token],
            args.opinion,
            args.acknowledgements,
        )
    if args.action in ("candidate", "audit"):
        return audit(out, client, tree, root, pending, args.action == "candidate")


if __name__ == "__main__":
    main()
