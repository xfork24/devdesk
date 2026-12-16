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
from engineering_host import is_isolated_trial
from verify_project_regression import read_output
from workflow_observer import check_human_request, read_workflow_tree


def digest(value):
    encoded = json.dumps(
        value, sort_keys=True, ensure_ascii=False, separators=(",", ":")
    ).encode()
    return hashlib.sha256(encoded).hexdigest()


def context():
    out = trial.OUTPUT
    if not is_isolated_trial(out.resolve()) or out.name == "change-live":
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


def reviewed_risks(evidence, path, expected_candidate=None):
    packets = [
        item["value"]["inputs"]
        for item in evidence.values()
        if isinstance(item["value"], dict)
        and "product_acceptance" in item["value"].get("inputs", {})
    ]
    (packet,) = packets
    recommendation = packet["product_acceptance"]
    candidate = packet["publication"]["revision"]
    issues = recommendation["open_issues"]
    if expected_candidate is not None and candidate != expected_candidate:
        raise ValueError("PR candidate changed after the independent check")
    if recommendation["recommendation"] not in ("ready", "needs_attention"):
        raise ValueError("Blocked product acceptance cannot be approved")
    if not issues and not path:
        return []
    items = trial.load(path) if path else None
    if (
        not issues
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
    return items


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
            if row["data"]["request"]["operation"] == "workflow.step.input":
                # The software manager can expose the analyst's question while
                # the source has an outstanding delegated request. It must be
                # answered once through delegation.answer, never as a signoff.
                print(
                    "Question",
                    row["id"],
                    "Use the source delegation and original question ID",
                )
                continue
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
        if args.task in ("return-prd", "return-plan"):
            ticket = trial.current_ticket()["value"]
            stage = row["data"]["request"]["arguments"]
            first = args.task == "return-prd"
            required = "requirements_review" if first else "plan_review"
            allowed = {"p5-j2-20261214"}
            if not first:
                allowed.add("p5-j2-fixed-20261214")
            legacy = out.name in allowed and ticket["request"]["revision"] == (
                1 if first else 2
            )
            service = (
                out.name.startswith("service-live-")
                and ticket["id"] == getattr(args, "delegation_id", None)
                and ticket["root"] == getattr(args, "workflow_id", None)
                and ticket["request"]["entry"] == "sdk.domain-package.v2"
                and ticket["request"]["revision"]
                == ticket["request"]["data"]["request_revision"]
                and ticket["status"] == "running"
                and bool(ticket.get("service_binding"))
            )
            if (
                not (legacy or service)
                or row["data"]["request"]["operation"] != "workflow.step.confirm"
                or stage["step"] != required
                or stage["instance_id"] != ticket["target_root"]
                or getattr(args, "acknowledgements", None)
                or not any(
                    s["step"] == required
                    and s["status"] == "waiting_confirmation"
                    and s["id"] == stage["execution_id"]
                    and s["outputs"] == stage["outputs"]
                    and s["input_digest"] == stage["input_digest"]
                    for s in tree[ticket["target_root"]]["runtime"]["steps"]
                )
            ):
                raise ValueError("Only the exact reviewed gate can be returned here")
            reason = "Codex 经授权仅退回隔离合成试点本次审批。" + args.opinion
            payload = {"approved": False, "reason": reason}
            command = "synthetic-return-" + digest([args.token, payload])
            result = client.command(
                "workflow.decision.resolve",
                row["id"],
                row["revision"],
                payload,
                command_id=command,
            )
            trial.write(
                folder / (row["id"] + "-return.json"),
                {
                    "snapshot": args.token,
                    "request": payload,
                    "command_id": command,
                    "result": result,
                },
            )
            assert result["status"] == "rejected"
            print("Returned", row["id"], args.token)
            return
        if args.task != "approve":
            raise ValueError("Unexpected approval action")
        synthetic = out.name.startswith("service-live-")
        reason = (
            "Codex 技术验证。本次仅在隔离合成项目模拟审阅人签署。"
            if synthetic
            else "Codex 受用户授权，仅代办隔离合成项目当前审批。"
        ) + args.opinion
        payload = {"approved": True, "reason": reason}
        command_basis = [args.token, reason]
        risk_path = getattr(args, "acknowledgements", None)
        final_approval = row["data"]["request"]["arguments"].get("step") == "approval"
        if final_approval and (
            out.name == "p5-j2-20261214" or out.name.startswith("service-live-")
        ):
            proof = trial.load(out / "candidate-proof.json")
            if proof["request"] != row["id"]:
                raise ValueError("Independent review belongs to a different approval")
            if synthetic:
                check = proof.get("sdk_check", {})
                ticket = trial.current_ticket()["value"]
                if (
                    check.get("commit") != proof["instances"][0]["candidate"]
                    or check.get("delegation") != ticket["id"]
                    or check.get("confirmation")
                    != ticket["source_basis"]["confirmation_id"]
                ):
                    raise ValueError(
                        "Run candidate-v2 with the frozen SDK and original delegation"
                    )
            items = reviewed_risks(
                snapshot["outputs"], risk_path, proof["instances"][0]["candidate"]
            )
        elif risk_path:
            items = reviewed_risks(snapshot["outputs"], risk_path)
        else:
            items = []
        if items:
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
            **(
                {"scope": "technical_validation", "simulated_reviewer": True}
                if synthetic
                else {}
            ),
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
