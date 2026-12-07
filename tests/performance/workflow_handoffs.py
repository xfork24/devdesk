#!/usr/bin/env python3
"""Measure durable local workflow handoffs through the release Host scheduler."""

import argparse
import base64
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import sys
import time
import uuid

from workbench_release import ROOT, sha256, start, stop
from workflow_runtime import summarize

sys.path.insert(0, str(ROOT / "tests/live"))
from client import Client


def dispatch_samples(database, workflow):
    steps = workflow["runtime"]["steps"]
    root = workflow["record"]["id"]
    ids = {step["id"] for step in steps}
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        decisions = {}
        for identity, data in db.execute("""
            SELECT id,data FROM governance_records WHERE type='workflow_decision'
              AND json_extract(data,'$.instance_id')=?
        """, (root,)):
            decision = json.loads(data)
            assert decision["actor"]["kind"] == "driver", decision
            if decision["operation"] in ("dispatch", "accept") and decision["execution_id"] in ids:
                key = (decision["execution_id"], decision["operation"])
                assert key not in decisions
                decisions[key] = identity
        assert all((identity, operation) in decisions for identity in ids for operation in ("dispatch", "accept"))
        events = {}
        for cursor, stamp, raw in db.execute("""
            SELECT id,time,detail FROM events WHERE kind='resource.changed' AND time>=? ORDER BY id
        """, (steps[0]["started"] - 1000,)):
            for entry in json.loads(raw):
                if isinstance(entry, list):
                    kind, identity, revision = entry
                else:
                    kind, identity = entry["resource"]["kind"], entry["resource"]["id"]
                    revision = entry["revision"]
                if kind == "governance" and revision == 1:
                    events.setdefault(identity, (cursor, stamp))
    for before, after in zip(steps, steps[1:]):
        accepted = decisions[(before["id"], "accept")]
        dispatched = decisions[(after["id"], "dispatch")]
        accepted_cursor, accepted_ms = events[accepted]
        dispatched_cursor, dispatched_ms = events[dispatched]
        assert accepted_cursor < dispatched_cursor and accepted_ms <= dispatched_ms
        yield {"workflow": root, "from": before["id"], "to": after["id"],
               "accepted": accepted, "dispatched": dispatched,
               "accepted_event": accepted_cursor, "dispatched_event": dispatched_cursor,
               "accepted_at_ms": accepted_ms, "dispatched_at_ms": dispatched_ms,
               "handoff_ms": dispatched_ms - accepted_ms}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("host", "web", "output"):
        parser.add_argument(f"--{name}", type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--runs", type=int, default=6)
    parser.add_argument("--steps", type=int, default=12)
    args = parser.parse_args()
    if args.runs < 1 or args.steps < 2:
        parser.error("use at least one run and two steps")

    args.output.mkdir()
    package = ROOT / "tests/fixtures/domain-packages/software-development-current.zip"
    (args.output / "identity.json").write_text(json.dumps({
        "host_sha256": sha256(args.host), "domain_sha256": sha256(package),
        "runner_sha256": sha256(Path(__file__).resolve()),
        "runs": args.runs, "steps_per_run": args.steps, "target_ms": 500,
    }, indent=2) + "\n")
    host, origin = start(args.host, args.output / "data", args.web, args.output)
    try:
        client = Client(origin)
        installed = client.rpc("domain.install", {"archive": base64.b64encode(package.read_bytes()).decode()})
        activated = client.rpc("domain.activate", {"digest": installed["digest"],
                                                  "epoch": client.rpc("query.domain.active")["epoch"]})
        client.domain_epoch = activated["epoch"]
        defaults = client.rpc("query.configuration_defaults")
        project = client.rpc("domain.project.create", {
            "epoch": activated["epoch"], "command_id": str(uuid.uuid4()), "title": "Local handoff measurement",
        })["id"]
        steps = [{"key": f"step_{n}", "name": f"Local step {n}", "stage": "local",
                  "executor": {"type": "control"}, "dependencies": [f"step_{n - 1}"] if n else []}
                 for n in range(args.steps)]
        draft = client.command("workflow.create", payload={"name": "Local handoff chain", "document": {
            "schema_version": 6, "orchestrator_role_ref": defaults["orchestrator_role_ref"],
            "stages": [{"key": "local", "name": "Local"}], "steps": steps,
        }})
        published = client.command("workflow.publish", draft["id"], draft["revision"])
        client.project = project
        config = {"workflow_ref": published["id"], "role_agent_bindings": defaults["role_agent_bindings"],
                  "harness_permission_ref": defaults["harness_permission_ref"], "orchestration": {"mode": "rust"}}
        state = client.rpc("query.execution_workspace")["active_project"]
        client.command("project.configuration.update", project, state["revision"], config)
        db = next((args.output / "data").rglob(f"projects/{project}/engineering.sqlite3"))
        order = {step["key"]: n for n, step in enumerate(steps)}
        rows = []
        for n in range(args.runs):
            state = client.rpc("query.execution_workspace")["active_project"]
            root = client.command("workflow.start", project, state["revision"], config)["id"]
            params = {"id": root, "view": "status"}
            expires = time.monotonic() + 120
            while time.monotonic() < expires:
                workflow = client.rpc("query.workflow_instance", params)
                status = workflow["record"]["data"]["status"]
                if status == "completed":
                    break
                assert status in ("queued", "running"), status
                time.sleep(.35)
            else:
                raise TimeoutError(f"workflow {root}")
            workflow["runtime"]["steps"].sort(key=lambda row: order[row["step"]])
            assert [row["step"] for row in workflow["runtime"]["steps"]] == [step["key"] for step in steps]
            assert all(row["status"] == "completed" for row in workflow["runtime"]["steps"])
            samples = list(dispatch_samples(db, workflow))
            rows.extend(samples)
            (args.output / f"run-{n}.json").write_text(json.dumps({"state": workflow, "samples": samples}, indent=2) + "\n")
        distribution = summarize([row["handoff_ms"] for row in rows])
        (args.output / "summary.json").write_text(json.dumps(distribution, indent=2) + "\n")
        print(json.dumps(distribution), flush=True)
        if distribution["p95_ms"] > 500:
            raise SystemExit(2)
    finally:
        stop(host)


if __name__ == "__main__":
    main()
