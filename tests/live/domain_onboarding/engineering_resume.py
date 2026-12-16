"""Inspect a stopped joint GLM trial or resume one reviewed controller, never a workflow."""

import argparse
import json
import os
import re
import sqlite3
import subprocess
from contextlib import closing
from datetime import datetime
from pathlib import Path
from uuid import UUID
from zoneinfo import ZoneInfo

import rsi_credentials
from joint_service import DSH, ENTRY, GLM, PI
from local_engineering_git import REPO, _test_environment
from rsi_e2_source import SERVICE, digest, loopback, private, read, write
from rsi_host import installed_harnesses

ZONE = ZoneInfo("Asia/Singapore")
ENGINEERING = "software-development"
ONBOARDING = "domain-onboarding"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def database(path, root):
    require(
        path.resolve() == path and path.is_relative_to(root), "Unexpected database path"
    )
    return closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True))


def one(rows, message):
    rows = list(rows)
    require(len(rows) == 1, message)
    return rows[0]


def ticket_for(db, workflow, ticket_id):
    def entry(key):
        row = db.execute(
            "SELECT value FROM extension_state WHERE extension_id=? AND key=?",
            ("devdesk.workflow.delegation.v1", key),
        ).fetchone()
        require(row, "Missing delegation evidence")
        return json.loads(row[0])

    ticket = entry("out:" + ticket_id)
    latest = entry("root:" + workflow)["latest_by_key"]
    require(
        ticket["root"] == workflow
        and ticket["id"] == ticket_id
        and latest[ticket["request"]["request_key"]]["id"] == ticket_id,
        "Wrong or superseded ticket",
    )
    return ticket


def signed_grant(ticket, proof, scope, request, child):
    definition = proof["confirmations"]["definition"]
    target = scope["engineering"]["project_id"]
    origin = scope["onboarding"]["project_id"]
    owner = proof["request_id"]
    workflow = proof["workflow_id"]
    grant = {
        "kind": "workflow.delegation.authorization",
        "root": workflow,
        "destination": target,
        "confirmation": definition,
        "environment": "managed",
        "scope": "synthetic_only",
    }
    req, basis = ticket["request"], ticket["source_basis"]
    require(
        origin != target
        and ticket["source"] == origin
        and req["destination"] == target
        and ticket["owner"] == request["id"] == owner
        and ticket["root"] == workflow
        and ticket["target_domain"] == ENGINEERING
        and req["entry"] == ENTRY
        and ticket["status"] == "running"
        and ticket["report"]["status"] in ("running", "waiting_confirmation")
        and not ticket.get("question")
        and not ticket.get("diagnostic")
        and definition == basis["confirmation_id"]
        and digest(grant) == basis["authorization_digest"]
        and ticket["service_baseline"] == basis["contract"]["baseline_commit"],
        "Original synthetic H1 and development authorization required",
    )
    require(
        request["service"] == SERVICE
        and request["project_id"] == origin
        and request["workflows"] == [workflow]
        and child["workflows"] == []
        and child["ticket"]
        == {"delegation_id": ticket["id"], "source": origin, "workflow_id": workflow}
        and child["target_root"] == ticket["target_root"] == ticket["report"]["root"]
        and child["project_id"] == target
        and child["parent_request_id"] == owner
        and child["service"] == req["data"]["service"]
        and child["service"].startswith(ENGINEERING + ".")
        and child["input"]["request_revision"]
        == req["revision"]
        == req["data"]["request_revision"]
        and child["input"]["request_key"] == req["request_key"]
        and ticket["service_binding"]
        == digest([ticket["id"], ENTRY, target, child["service"], child["input"]])
        and all(
            r["status"] == "running"
            and r["root_request_id"] == owner
            and not r.get("intent")
            and not r.get("interaction")
            for r in (request, child)
        ),
        "Missing service binding or unsettled request",
    )
    return grant


def quota_reset(db, folder, session):
    """Read only the failed provider operation's bounded diagnostic frames."""
    path = db.execute(
        "SELECT relative_path FROM executions JOIN artifacts ON protocol_artifact=artifacts.id "
        "WHERE session_id=? ORDER BY executions.started DESC LIMIT 1",
        (session,),
    ).fetchone()
    require(path, "Missing failed session protocol")
    artifact = folder / path[0]
    require(
        artifact.is_relative_to(folder) and artifact.resolve() == artifact,
        "Unexpected artifact path",
    )
    with artifact.open("rb") as stream:
        for raw in stream:
            if len(raw) > 2048 or not all(
                key in raw for key in (b"errorMessage", b"429", b"1308")
            ):
                continue
            event = json.loads(raw)
            frame = event.get("frame", {})
            message = frame.get("message")
            if not (
                event.get("direction") == "in"
                and frame.get("type") == "message_start"
                and isinstance(message, dict)
                and message.get("role") == "assistant"
                and message.get("provider") == "zai-coding-cn"
                and message.get("stopReason") == "error"
            ):
                continue
            status, _, body = message.get("errorMessage", "").partition(": ")
            if status != "429":
                continue
            error = json.loads(body)
            stamp = re.search(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d", error["message"])
            if error.get("code") == "1308" and stamp:
                return datetime.fromisoformat(stamp[0]).replace(tzinfo=ZONE)
    raise ValueError("No verified 1308 quota reset in this manager's failure")


def quiescent(runtime, project, root, *, child=False):
    require(
        runtime["project_id"] == project
        and runtime["root_instance_id"] == root
        and not runtime["paused"]
        and not runtime["cancel_requested"]
        and runtime["status"]
        in (("completed",) if child else ("running", "waiting_confirmation"))
        and all(
            s["status"]
            in (
                ("completed",)
                if child
                else ("completed", "queued", "waiting_confirmation")
            )
            and (s.get("failure") or {}).get("effect") != "unknown"
            for s in runtime["steps"]
        ),
        "Active execution, unresolved effect or invalid workflow scope",
    )


def controller(db, folder, project, root, owner):
    rows = db.execute(
        "SELECT id,data FROM governance_records WHERE type='workflow_controller'"
    )
    identity, record = one(
        (
            (i, r)
            for i, b in rows
            if (r := json.loads(b)).get("root_instance_id") == root
        ),
        "Missing or ambiguous manager",
    )
    require(
        record["owner_id"] == owner
        and record["project_id"] == project
        and record["session_id"],
        "Manager does not own this workflow",
    )
    require(
        not db.execute(
            "SELECT 1 FROM executions WHERE status!='released' OR writer_revoked IS NOT 1 LIMIT 1"
        ).fetchone()
        and not db.execute(
            "SELECT 1 FROM turns WHERE status NOT IN ('failed','cancelled','completed') LIMIT 1"
        ).fetchone(),
        "An Agent is still running or its writer is not reconciled",
    )
    require(
        not db.execute(
            "SELECT 1 FROM governance_records WHERE type='workflow_controller' AND id!=? "
            "AND json_extract(data,'$.status')='active' LIMIT 1",
            (identity,),
        ).fetchone(),
        "Another controller is active",
    )
    info = {
        k: record[k]
        for k in (
            "status",
            "session_id",
            "agent_revision_id",
            "policy_digest",
            "role_ref",
            "epoch",
            "harness_permission_ref",
        )
    }
    info.update(id=identity, workflow=root)
    if record["status"] == "failed" and record["reason"] == "provider_error":
        info["reset"] = quota_reset(db, folder, record["session_id"]).isoformat()
    else:
        require(
            record["status"] == "active" and record["run_state"] == "waiting",
            "Manager is not idle",
        )
    return info


def inspect_project(folder, scope, workflow, owner, ticket=None):
    project = scope["project_id"]
    with database(folder / "project.sqlite3", folder) as db:
        controller_info = controller(db, folder, project, workflow, owner)
        rows = db.execute(
            "SELECT id,data FROM governance_records WHERE type='workflow_instance'"
        )
        runs = {
            i: w
            for i, b in rows
            if (w := json.loads(b))["root_instance_id"] == workflow
        }
        require(runs[workflow]["owner_id"] == owner, "Mismatched root owner")
        for ident, w in runs.items():
            quiescent(w, project, workflow, child=ident != workflow)
        if ticket:
            ticket = ticket_for(db, workflow, ticket)
            require(
                not db.execute(
                    "SELECT 1 FROM extension_state WHERE extension_id='devdesk.release.v1' AND key=?",
                    ("withdraw:" + ticket["source_basis"]["confirmation_id"],),
                ).fetchone(),
                "Withdrawn H1",
            )
        return controller_info, runs, ticket


def branches(directory, ticket, runs):
    repository = directory / "loopback/trial.git"
    require(
        repository.resolve() == repository and repository.is_dir(),
        "Missing private repository",
    )

    def revision(branch):
        return subprocess.check_output(
            ["git", "-C", repository, "rev-parse", "--verify", "refs/heads/" + branch],
            env=_test_environment(),
            text=True,
        ).strip()

    baseline = revision("main")
    require(baseline == ticket["service_baseline"], "Base branch has advanced")
    branch = "devdesk/features/" + ticket["target_owner"]
    head = revision(branch)
    pulls = read(directory / "pulls.json")["pulls"]
    for ident, run in runs.items():
        if ident == ticket["target_root"]:
            continue
        task = "devdesk/tasks/" + run["owner_id"]
        pr = one(
            (
                pr
                for pr in pulls
                if pr["head"]["ref"] == task and pr["base"]["ref"] == branch
            ),
            "Missing Task merge receipt",
        )
        require(
            pr["merged"]
            and pr["head"]["repo"]["full_name"] == REPO
            and revision(task) == pr["head"]["sha"],
            "Wrong Task merge",
        )
        subprocess.run(
            [
                "git",
                "-C",
                repository,
                "merge-base",
                "--is-ancestor",
                pr["merge_commit_sha"],
                head,
            ],
            env=_test_environment(),
            check=True,
        )
    require(
        any(
            row["merged"]
            and row["base"]["ref"] == branch
            and row["merge_commit_sha"] == head
            for row in pulls
        ),
        "Feature does not point at the reviewed Task merge",
    )
    return {"main": baseline, "feature": head}


def inspect_trial(args):
    directory = private(args.output, "service-live-")
    host = directory / "host"
    require(
        directory.is_dir()
        and directory.stat().st_uid == os.geteuid()
        and not read(directory / "trial.json")["mixed"],
        "A private GLM service trial is required",
    )
    require(re.fullmatch(r"[A-Za-z0-9_-]+", args.case), "Invalid case directory")
    folder = directory / "lifecycle" / args.case
    proof = read(folder / "proof.json")
    require(
        proof["workflow_id"] == args.workflow_id
        and proof["request_id"] == read(folder / "request.json")["request_id"],
        "Wrong application or workflow",
    )
    scope = {
        "onboarding": read(directory / "sender.json"),
        "engineering": read(directory / "target.json"),
    }
    require(
        scope["onboarding"] == read(directory / "lifecycle/source.json"),
        "Different source project",
    )

    def project(role, domain):
        key = scope[role]["project_id"]
        require(str(UUID(key)) == key, "Invalid project ID")
        return host / "data" / domain / "projects" / key

    source, source_runs, t = inspect_project(
        project("onboarding", ONBOARDING),
        scope["onboarding"],
        args.workflow_id,
        proof["request_id"],
        args.delegation_id,
    )
    target, runs, _ = inspect_project(
        project("engineering", ENGINEERING),
        scope["engineering"],
        t["target_root"],
        t["target_owner"],
    )
    original = source_runs[args.workflow_id]
    source_steps = {s["step"]: s for s in original["steps"]}
    require(
        original["active_plan_revision_id"] == t["plan_revision"]
        and runs[t["target_root"]]["active_plan_revision_id"]
        == t["report"]["plan_revision"]
        and source_steps["implement"]["id"] == t["execution"]
        and source_steps["definition"]["outputs"]["result"]
        == t["source_basis"]["output_id"],
        "The ticket no longer matches the originating execution or plan",
    )
    with database(host / "data/core/domain-services.sqlite3", host) as db:
        requests = [
            json.loads(r[0])
            for r in db.execute("SELECT body FROM requests WHERE status='running'")
        ]
    require(len(requests) == 2, "Unexpected running requests")
    root = one(
        (r for r in requests if r["id"] == proof["request_id"]),
        "Original request not running",
    )
    child = one(
        (r for r in requests if r.get("ticket")), "No unique engineering request"
    )
    grant = signed_grant(t, proof, scope, root, child)
    require(
        root["digest"] == read(folder / "request.json")["digest"]
        and child["digest"] == read(host / "release.json")["archive_sha256"],
        "The frozen packages have changed",
    )
    require(
        min(t["deadline"], root["deadline"], child["deadline"])
        > datetime.now(ZONE).timestamp() * 1000,
        "Original request expired",
    )
    report = {
        "expires": datetime.fromtimestamp(
            min(t["deadline"], root["deadline"], child["deadline"]) / 1000, ZONE
        ).isoformat(),
        "workflow": args.workflow_id,
        "ticket": t["id"],
        "binding": t["service_binding"],
        "request": root["id"],
        "child": child["id"],
        "scopes": scope,
        "grant": grant,
        "engineering": target,
        "onboarding": source,
        "branches": branches(directory, t, runs),
        "online": (host / "ready.json").is_file(),
    }
    return directory, report, t, root, child


def check_live(directory, report, ticket, request, child):
    host = directory / "host"
    require(
        read(host / "ready.json")["host_sha256"]
        == read(host / "release.json")["host_sha256"],
        "Different Host binary",
    )
    client = loopback(host)
    current = client.rpc("query.domain.active")
    installed = {d["id"]: d["digest"] for d in current["domains"]}
    require(
        installed.get(ENGINEERING) == child["digest"]
        and installed.get(ONBOARDING) == request["digest"],
        "A different package is active",
    )
    require(
        installed_harnesses(client, {DSH, PI}) == {DSH, PI},
        "Missing original runtime installation",
    )
    versions, references = {}, {}
    for harness, provider in (("dsh", "zai-coding-cn"), ("pi", "pi-zai-coding-cn")):
        item = client.rpc(
            "credentials.status", {"provider": harness, "model_provider": provider}
        )
        require(
            item["configured"]
            and item["available"]
            and item["storage"] == "macos_keychain",
            "Temporary GLM binding unavailable",
        )
        _, account = rsi_credentials.validate(item["reference"], host)
        require(account.startswith(harness + "-"), "Provider binding mismatch")
        versions[harness] = item["credential_version"]["revision"]
        references[harness] = item["reference"]
    report["provider_revisions"] = versions
    for name, scope in report["scopes"].items():
        manager = report[name]
        require(scope["domain_epoch"] == current["epoch"], "Stale package scope")
        view = client.rpc(
            "query.orchestration", {**scope, "root_instance_id": manager["workflow"]}
        )
        record = view["record"]
        require(
            record["id"] == manager["id"]
            and all(
                record["data"][k] == manager[k]
                for k in ("status", "session_id", "epoch", "agent_revision_id")
            ),
            "Controller changed",
        )
        manager["revision"] = record["revision"]
        session = client.rpc(
            "query.session", {**scope, "id": manager["session_id"], "limit": 1}
        )
        binding = session["current_runtime_binding"]
        cfg = binding["agent_configuration"]
        require(
            not session["active_turn"]
            and cfg["agent_revision_id"] == manager["agent_revision_id"]
            and cfg["model_revision_id"] == GLM
            and cfg["harness_revision_id"] == PI
            and (
                manager["status"] == "failed"
                or binding["credential_ref"] == references["pi"]
            ),
            "Manager is working or has different model settings",
        )
        run = client.rpc(
            "query.workflow_instance", {**scope, "id": manager["workflow"]}
        )
        require(
            not run["step_reconciliations"]
            and not run["children_more"]
            and run["runtime"]["active_plan_revision_id"]
            == (
                ticket["plan_revision"]
                if name == "onboarding"
                else ticket["report"]["plan_revision"]
            )
            and len(run["runtime"]["steps"]) == run["step_total"]
            and all(c["data"]["status"] == "completed" for c in run["children"]),
            "Missing workflow evidence or unsettled child",
        )
        quiescent(run["runtime"], scope["project_id"], manager["workflow"])
        manager["workflow_revision"] = run["record"]["revision"]
    source = report["scopes"]["onboarding"]
    release = client.rpc(
        "query.workflow_release",
        {"root": report["workflow"], "project_id": source["project_id"]},
    )
    decision = one(
        (
            d
            for d in release["decisions"]
            if d["kind"] == "definition"
            and d["signed"]
            and not d["withdrawn"]
            and not d["invalidated"]
        ),
        "H1 no longer active",
    )
    require(
        decision["confirmation_id"] == report["grant"]["confirmation"]
        and decision.get("authorization") == report["grant"],
        "Development authorization changed",
    )
    rows = client.rpc(
        "query.workflow_delegation", {**source, "root": report["workflow"]}
    )["items"]
    item = one(
        (r["value"] for r in rows if r["value"]["id"] == report["ticket"]),
        "Original ticket not found",
    )
    require(
        all(
            item[k] == ticket[k]
            for k in (
                "status",
                "source_basis",
                "target_root",
                "service_binding",
                "request",
            )
        ),
        "Ticket changed after inspection",
    )
    return client


def check_execution(report, role, reviewed, now):
    require(report["online"], "Start the original isolated Host before recovery")
    require(
        reviewed == digest(report),
        "Inspect the current preflight digest before resuming",
    )
    require(report[role]["status"] == "failed", "This manager is not failed")
    require(now < datetime.fromisoformat(report["expires"]), "Original request expired")
    require(
        role == "engineering" or report["engineering"]["status"] == "active",
        "Recover and settle the engineering controller first",
    )
    require(
        all(
            now >= datetime.fromisoformat(m["reset"])
            for m in (report["engineering"], report["onboarding"])
            if m["status"] == "failed"
        ),
        "Provider quota has not reset",
    )


def recover(client, directory, report, role, reviewed):
    check_execution(report, role, reviewed, datetime.now(ZONE))
    manager = report[role]
    params = {
        "target": manager["id"],
        "expected_revision": manager["revision"],
        "command_id": "trial-resume-" + digest([reviewed, role]),
        "payload": {"epoch": manager["epoch"]},
    }
    require(
        not (directory / (params["command_id"] + ".json")).exists(),
        "Already received a recovery receipt",
    )
    receipt = client.rpc("orchestration.resume", {**report["scopes"][role], **params})
    controller = receipt["controller"]
    result = {
        k: controller[k]
        for k in (
            "status",
            "epoch",
            "predecessor_session_id",
            "agent_revision_id",
            "role_ref",
            "policy_digest",
            "harness_permission_ref",
        )
    }
    write(
        directory / (params["command_id"] + ".json"),
        {
            "inspection": report,
            "role": role,
            "command": params,
            "id": receipt["id"],
            "receipt": result,
        },
    )
    require(
        receipt["id"] == manager["id"]
        and result["status"] == "active"
        and result["epoch"] == manager["epoch"] + 1
        and result["predecessor_session_id"] == manager["session_id"]
        and all(
            result[k] == manager[k]
            for k in (
                "agent_revision_id",
                "role_ref",
                "policy_digest",
                "harness_permission_ref",
            )
        ),
        "Unexpected controller successor, inspect its receipt before continuing",
    )
    print("Recovered", role, receipt["id"], result["epoch"])


def run(args):
    require(__debug__, "Run without Python optimization")
    directory, report, ticket, request, child = inspect_trial(args)
    client = (
        check_live(directory, report, ticket, request, child)
        if report["online"]
        else None
    )
    print(json.dumps(report, ensure_ascii=False, indent=2))
    if client:
        print("Live preflight", digest(report))
    else:
        print("Offline only. Live permissions and provider bindings remain unchecked.")
    if args.execute:
        recover(client, directory, report, args.execute, args.reviewed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--workflow-id", required=True)
    parser.add_argument("--delegation-id", required=True)
    parser.add_argument("--case", default="A")
    parser.add_argument("--execute", choices=("engineering", "onboarding"))
    parser.add_argument("--reviewed", help="Digest of an inspected live preflight")
    os.umask(0o077)
    run(parser.parse_args())


if __name__ == "__main__":
    main()
