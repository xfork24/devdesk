#!/usr/bin/env python3
"""Exercise native P5c feedback and archiving with a single local delivery step."""

import argparse
import base64
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import time
from uuid import uuid4
from zipfile import ZipFile

from p5a_improvement import capture_run, literal, src, tool_step
from p5a_repository_delivery import Client, ROOT, digest, read, save, source
from p5c_platform_improvement import ENTITY, NS, PROPOSER, ROLE, WORKFLOW, object_schema, package


PROPOSAL = "software-development.workflow-platform-improvement-proposal:1"
FEEDBACK = "software-development.workflow-platform-improvement-feedback:1"
DELIVERY = NS + ".feedback-closure:1"
LOCAL_RECEIPT = {"mode": "local_feedback_fixture", "published": False}


def fixture(receipt):
    result = NS + ".feedback-closure-result"
    seal = tool_step("seal", "Seal a local delivery receipt", "builtin-tool-materials-capture:2",
                     {"fixture": literal(receipt), "feature": src("$input", "feature")}, result + ":1")
    seal["executor"]["output_mapping"] = {"result": "/inputs"}
    workflow = source("workflow", DELIVERY.removesuffix(":1"), 1, "Local feedback closure delivery", {
        "schema_version": 6, "stages": [{"key": "verify", "name": "Seal local closure receipt"}],
        "inputs": {"feature": {"delivery_ref": "software-development.delivery-feature-request:1"}},
        "steps": [seal],
        "outputs": {"result": {"step": "seal", "port": "result", "pointer": ""}},
    })
    delivery = source("delivery_type", result, 1, "Local closure receipt", {
        "format": "json", "content_schema": object_schema({
            "fixture": {"const": receipt}, "feature": {"type": "object"},
        }),
    }, spec_refs=["software-development.spec-platform-improvement:1"])
    return workflow, delivery


def launch(output, binary, auth, *, dataset=None):
    resumed = dataset is not None
    dataset = dataset if resumed else output / "data"
    log = output / "host.log"
    env = {k: v for k, v in os.environ.items() if not k.startswith(("DEVDESK_", "GITHUB_", "GH_"))
           and not k.endswith(("_TOKEN", "_API_KEY"))}
    with log.open("w") as stream:
        child = subprocess.Popen(
            [binary, "--data", str(dataset), "--host", "127.0.0.1", "--port", "0"],
            cwd=output, env=env, stdout=stream, stderr=stream, start_new_session=True,
        )
    try:
        deadline = time.monotonic() + 45
        while child.poll() is None and time.monotonic() < deadline:
            address = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
            if address:
                if not resumed:
                    private = dataset / "core/credentials/codex/auth.json"
                    private.touch(mode=0o600, exist_ok=False)
                    shutil.copyfile(auth, private)
                return child, address.group()
            time.sleep(.1)
        raise RuntimeError(f"Host did not start: {log}")
    except BaseException:
        shutdown(child)
        raise


def shutdown(child):
    if child.poll() is None:
        child.terminate()
        child.wait(timeout=40)


def read_state(database, request, feature):
    with sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True) as conn:
        live = conn.execute("SELECT revision,json_extract(data,'$.status') FROM governance_records WHERE id=?",
                            [request]).fetchone()
        cut = conn.execute("SELECT feature_id,digest FROM feature_cuts WHERE feature_id=?", [feature]).fetchone()
    packed = None
    pack_path = database.parent / "workflows" / f"{feature}.pack"
    if cut:
        assert digest(pack_path) == cut[1]
        with ZipFile(pack_path) as archive, sqlite3.connect(":memory:") as pack_db:
            pack_db.deserialize(archive.read("feature.sqlite3"))
            packed = pack_db.execute(
                "SELECT revision,json_extract(data,'$.status') FROM governance_records WHERE id=?", [request],
            ).fetchone()
    return {"live_revision_status": live, "packed_revision_status": packed, "feature_cut": cut}


def setup(client, output, archive):
    client.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:2"})
    zipped = base64.b64encode(archive.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": zipped})
    installed = client.rpc("domain.install", {"archive": zipped, "approved_review_digest": review["review_digest"]})
    active = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = active["epoch"]
    project_command = {"epoch": active["epoch"], "command_id": uuid4().hex, "title": "P5c local feedback closure"}
    save(output / "project-input.json", project_command)
    project = client.rpc("domain.project.create", project_command)
    save(output / "project.json", project)
    client.open(project["id"])
    workspace = client.rpc("query.workspace")
    owner = workspace["active_project"]
    selection = client.command("project.configuration.update", owner["id"], owner["revision"], {
        "workflow_ref": WORKFLOW, "role_agent_bindings": {ROLE: PROPOSER}, "orchestration": {"mode": "rust"},
    })
    save(output / "selection.json", selection)
    policy = {"enabled": True, "baseline_ref": WORKFLOW, "proposer_ref": PROPOSER,
              "required_skill_refs": ["builtin-skill-agent-improvement:1", "builtin-devdesk-skill-platform-improvement:1"],
              "proposal_workflow_ref": PROPOSAL, "feedback_workflow_ref": FEEDBACK,
              "failure_step": "verify", "failure_code": "domain_handler_rejected",
              "platform": {"entity_type_ref": "software-development.feature:1", "delivery_workflow_ref": DELIVERY},
              "verification_cases": [], "max_attempts": 1}
    save(output / "policy-input.json", policy)
    save(output / "policy.json", client.command("workflow.improvement.configure", owner["id"], 0, policy))
    return owner["id"], Path(workspace["project_database"])


def run(client, output, archive, expected_receipt):
    response = client.http.open(client.url + "/capabilities?detail=1").read()
    capabilities = json.loads(response)
    assert capabilities["discovery"]["schema_version"] == 1 and "agent_improvement" not in capabilities
    capture = output / "capabilities.json"
    capture.write_bytes(response)
    owner, database = setup(client, output, archive)
    scope = {"project_id": owner, "epoch": client.domain_epoch}
    probe = {**scope, "entity_id": str(uuid4()), "type_ref": ENTITY, "expected_revision": 0,
             "command_id": uuid4().hex, "data": {"http_sha256": digest(capture), "observed": None}}
    save(output / "probe-input.json", probe)
    entity = client.rpc("domain.entity.put", probe)
    start = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"], "expected_revision": entity["revision"],
                       "workflow_ref": WORKFLOW, "mode": "rust", "command_id": uuid4().hex})
    save(output / "start.json", start)
    client.wait(lambda: client.rpc("query.workflow_instance", {"id": start["execution_id"]}),
                lambda row: row["record"]["data"]["status"] == "failed", 100)
    failure = capture_run(client, output / "failure", start["execution_id"])["steps"][0]
    assert failure["failure"]["code"] == "domain_handler_rejected"
    request = f"workflow_improvement_request:{failure['id']}"
    previous = None
    observed_notifying = False

    def observation():
        nonlocal previous, observed_notifying
        row = client.rpc("query.workflow_improvement", {"id": request})
        data = row.get("data", {})
        status = data.get("status")
        if (status, data.get("feedback_execution_id")) != previous:
            previous = status, data.get("feedback_execution_id")
            print(f"{row.get('revision')} {previous}", flush=True)
            with (output / "transitions.jsonl").open("a") as out:
                out.write(json.dumps(row, ensure_ascii=False) + "\n")
        if status == "notifying" and data.get("feedback_execution_id") and not observed_notifying:
            feature = data["delivery_work"]["id"]
            active = read_state(database, request, feature)
            if active["live_revision_status"] and active["live_revision_status"][1] == "notifying":
                assert active["packed_revision_status"] is None and active["feature_cut"] is None
                save(output / "notifying-live-storage.json", active)
                save(output / "notifying-request.json", row)
                observed_notifying = True
        return row

    final = client.wait(observation, lambda row: row.get("data", {}).get("status") in
                        {"finished", "blocked", "awaiting_delivery_recovery"}, 690)
    data = final["data"]
    save(output / "terminal-request.json", final)
    if data["status"] == "awaiting_delivery_recovery":
        capture_run(client, output / "delivery", data["delivery_execution_id"])
    assert observed_notifying and data["status"] == "finished" and data["outcome"] == "delivered"
    assert data["delivery_receipt"]["result"]["fixture"] == expected_receipt
    for name in ("proposal", "delivery", "feedback"):
        capture_run(client, output / name, data[f"{name}_execution_id"])
    receipt = data["feedback_output"]
    exported = read(output / "feedback/acknowledge-outputs.json")
    acknowledgement = next(row["data"]["value"] for row in exported["outputs"] if row["id"] == receipt["output_id"])
    assert acknowledgement["request_id"] == request
    if expected_receipt["mode"] == "verified_existing_release_receipt":
        frozen = read(output / "feedback/run.json")["record"]["data"]["inputs"]["feedback"]
        assert frozen["delivery_receipt"]["result"]["fixture"] == expected_receipt
        # The binary digest is fixed in the input. The Agent identifies the release
        # and the actual adopted execution in the signed response.
        for field in ("commit", "adoption_probe"):
            assert expected_receipt[field] in acknowledgement["summary"], field
    assert receipt["agent_revision_id"] == PROPOSER
    assert receipt["model_ref"] == "builtin-model-gpt-6-2-sol-high:1"
    assert receipt["harness_ref"] == "builtin-harness-codex-managed:2"
    save(output / "feedback-session.json", client.rpc("query.session", {"id": receipt["session_id"]}))
    feature = data["delivery_work"]["id"]
    after = client.wait(lambda: read_state(database, request, feature), lambda state: state["feature_cut"], 180)
    assert after["live_revision_status"] is None and after["packed_revision_status"] == (final["revision"], "finished")
    save(output / "finished-archive-storage.json", after)
    reread = client.rpc("query.workflow_improvement", {"id": request})
    assert reread == final
    save(output / "finished-after-archive.json", reread)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--asset", type=Path, default=ROOT / "target/web/software")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--release-evidence", type=Path,
                        help="Verified evidence from an existing P5c release to deliver without publishing again")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    expected_receipt = LOCAL_RECEIPT
    if args.release_evidence:
        expected_receipt = json.loads(args.release_evidence.read_text())
        assert expected_receipt["mode"] == "verified_existing_release_receipt"
    fixture_sources = fixture(expected_receipt)
    save(output / "delivery-fixture.json", fixture_sources)
    archive = package(output, args.asset.resolve(), delivery_fixture=fixture_sources)
    save(output / "build-context.json", {
        "source_commit": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "host_sha256": digest(args.host), "package_sha256": digest(archive),
    })
    child, url = launch(output, args.host.resolve(), args.auth)
    try:
        run(Client(url), output, archive, expected_receipt)
    finally:
        shutdown(child)


if __name__ == "__main__":
    main()
