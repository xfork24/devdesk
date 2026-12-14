"""Freeze or individually confirm an inspected approval in the synthetic engineering trial.

Only run 'approve' after explicit human delegation AND reviewing the listed snapshot.
There is no approve-all operation. Never sign for a user's actual repository.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path

import engineering_trial as trial
from client import Client
from verify_project_regression import read_output
from workflow_observer import check_human_request, read_workflow_tree


def digest(value):
    encoded = json.dumps(
        value, sort_keys=True, ensure_ascii=False, separators=(",", ":")
    ).encode()
    return hashlib.sha256(encoded).hexdigest()


def context():
    out = trial.OUTPUT
    if out.resolve() not in [
        (trial.ROOT / "target/domain-onboarding" / key).resolve()
        for key in ("engineering-live", "joint-live")
    ]:
        raise ValueError("Only isolated trial directories may be reviewed")
    if out.stat().st_mode & 0o077:
        raise ValueError("Private trial directory required")
    settings = trial.load(out / "bin/settings.json")
    if Path(settings["local"]).resolve() != (out / "loopback/trial.git").resolve():
        raise ValueError("Wrong trial repository")
    target = trial.load(trial.TARGET)
    host = trial.connect()
    client = Client(
        host.origin, project=target["project_id"], domain_epoch=target["domain_epoch"]
    )
    project = host.call("query.workspace", **target)["active_project"]
    if (
        project["id"] != target["project_id"]
        or project.get("connection") != {"repository": trial.REPO, "mainline": "main"}
        or project.get("title") != "Synthetic construction package"
    ):
        raise ValueError("Refusing to review outside the synthetic local project")
    root = trial.current_ticket()["value"]["target_root"]
    tree = read_workflow_tree(client, root, representation="detail")
    if any(v["runtime"]["project_id"] != client.project for v in tree.values()):
        raise ValueError("Workflow tree crosses target project")
    view = client.rpc("query.orchestration", {"root_instance_id": root})
    trial.write(out / "tree.json", tree)
    return (
        out,
        client,
        tree,
        [row for row in view["decisions"] if row["data"]["status"] == "pending"],
    )


def freeze(client, tree, row):
    check_human_request(client, tree, row)
    evidence = {}
    links = row["data"]["request"]["interaction"]
    for ref in links["materials"] + links["evidence"]:
        output = ref.get("output_id")
        if not output or output in evidence:
            continue
        item = read_output(client, ref["instance_id"], output)
        if item["execution_id"] != ref["execution_id"]:
            raise ValueError("Output belongs to a superseded execution")
        evidence[output] = {
            "execution_id": item["execution_id"],
            "value": item["value"],
            "sha256": digest(item["value"]),
        }
    return {
        "project": client.project,
        "epoch": client.domain_epoch,
        "request": row,
        "outputs": evidence,
    }


def run(args):
    out, client, tree, pending = context()
    folder = out / "approvals"
    folder.mkdir(exist_ok=True)
    for key, view in tree.items():
        print(
            key,
            view["runtime"]["status"],
            [
                (step["step"], step["status"])
                for step in view["runtime"]["steps"]
                if step["status"] != "queued"
            ],
        )
    if args.task == "review":
        for row in pending:
            snapshot = freeze(client, tree, row)
            token = digest(snapshot)
            trial.write(folder / (token + ".json"), snapshot)
            print(
                "Pending",
                row["id"],
                row["data"]["request"]["interaction"]["title"],
                token,
            )
        return
    if not args.token or not args.opinion or len(args.opinion.strip()) < 18:
        raise ValueError(
            "Specify an inspected snapshot digest and individual review opinion"
        )
    for row in pending:
        snapshot = freeze(client, tree, row)
        if digest(snapshot) != args.token:
            continue
        if snapshot != trial.load(folder / (args.token + ".json")):
            raise ValueError("Snapshot no longer matches reviewed material")
        reason = "Codex 受用户授权，仅代办隔离合成项目当前审批。" + args.opinion
        payload = {"approved": True, "reason": reason}
        command_basis = [args.token, reason]
        if getattr(args, "acknowledgements", None):
            packets = [
                item["value"]["inputs"]
                for item in snapshot["outputs"].values()
                if isinstance(item["value"], dict)
                and "product_acceptance" in item["value"].get("inputs", {})
            ]
            (packet,) = packets
            recommendation = packet["product_acceptance"]
            candidate = packet["publication"]["revision"]
            issues = recommendation["open_issues"]
            items = trial.load(args.acknowledgements)
            if (
                recommendation["recommendation"] not in ("ready", "needs_attention")
                or not issues
                or not isinstance(items, list)
                or len(items) != len(issues)
                or not all(
                    item.get("candidate") == candidate
                    and item.get("issue") == issue
                    and item.get("decision") == "accept_risk"
                    and len(item.get("reason", "").strip()) >= 18
                    for item, issue in zip(items, issues)
                )
            ):
                raise ValueError(
                    "Acknowledge every reviewed issue against this exact candidate"
                )
            payload["acknowledgements"] = items
            command_basis.append(items)
        command = "synthetic-" + digest(command_basis)
        result = client.command(
            "workflow.decision.resolve",
            row["id"],
            row["revision"],
            payload,
            command_id=command,
        )
        receipt = {
            "actual_actor": "Codex",
            "user_delegated": True,
            "request": row["id"],
            "snapshot": args.token,
            "opinion": reason,
            "acknowledgements": payload.get("acknowledgements", []),
            "command_id": command,
            "result": result,
        }
        trial.write(folder / (row["id"] + "-receipt.json"), receipt)
        print("Approved", row["id"], result["status"])
        return
    raise ValueError("No pending human decision matches the exact snapshot")


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=("review", "approve"))
    parser.add_argument("--token")
    parser.add_argument("--opinion")
    parser.add_argument("--acknowledgements", type=Path)
    run(parser.parse_args())
