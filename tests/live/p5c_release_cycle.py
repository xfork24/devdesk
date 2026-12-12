#!/usr/bin/env python3
"""Adopt and roll back a tested binary on the same isolated P5c dataset."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import time
from urllib.parse import urlsplit
from uuid import uuid4

from p5a_repository_delivery import Client, ROOT, digest, github_token, read, save
from p5c_platform_improvement import ENTITY, PROPOSER, ROLE, WORKFLOW, connection
from p5c_verify_candidate import capture, descriptor


def stop(trial, pid):
    expected = "--data " + str(trial / "data") + " "
    command = subprocess.run(["ps", "-p", str(pid), "-o", "command="], text=True, capture_output=True)
    assert expected in command.stdout, "PID is not the isolated acceptance Host"
    os.kill(pid, signal.SIGINT)
    deadline = time.monotonic() + 45
    while time.monotonic() < deadline:
        command = subprocess.run(["ps", "-p", str(pid), "-o", "state="], text=True, capture_output=True)
        if command.returncode or "Z" in command.stdout:
            return
        time.sleep(.2)
    raise TimeoutError("Isolated Host did not stop")


def launch(trial, old, binary, log):
    address = urlsplit(old["url"])
    assert address.hostname == "127.0.0.1" and address.port
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith(("GH_", "GITHUB_", "DEVDESK_"))
                   and not key.endswith(("_TOKEN", "_API_KEY"))}
    environment.update(GH_TOKEN=github_token(), GH_PROMPT_DISABLED="1", DEVDESK_GITHUB_LOCAL_AUTH="environment")
    with (trial / log).open("w") as stream:
        process = subprocess.Popen([binary, "--data", str(trial / "data"), "--web-dir", str(ROOT / "web/dist/core"),
                                    "--host", "127.0.0.1", "--port", str(address.port)], cwd=trial,
                                   env=environment, stdout=stream, stderr=stream, start_new_session=True)
    try:
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline and process.poll() is None:
            ready = re.search(r"http://127\.0\.0\.1:[1-9]\d*", (trial / log).read_text())
            if ready:
                assert ready.group() == old["url"]
                state = {**old, "pid": process.pid, "host_sha256": digest(binary)}
                save(trial / "context.json", state)
                return connection(trial)
            time.sleep(.1)
        raise TimeoutError(log)
    except BaseException:
        if process.poll() is None:
            stop(trial, process.pid)
            process.wait(timeout=5)
        raise


def restart(trial, old, binary, log):
    stop(trial, old["pid"])
    return launch(trial, old, binary, log)


def history(client, ids):
    result = {}
    for instance in ids:
        row = client.rpc("query.workflow_instance", {"id": instance})["record"]["data"]
        result[instance] = {"workflow": row["workflow_ref"], "plan": row["active_plan_revision_id"],
                            "status": row["status"], "steps": row["steps"]}
    return result


def delivered_basis(improvement):
    fields = ("origin", "policy", "proposal_execution_id", "proposal_output", "delivery_work",
              "delivery_execution_id", "delivery_receipt", "outcome")
    return {field: improvement["data"][field] for field in fields}


def exercise_candidate(client, context, response):
    observation = json.loads(response)
    scope = {"project_id": context["project"], "epoch": context["domain_epoch"]}
    entity = client.rpc("domain.entity.put", {**scope, "entity_id": str(uuid4()), "type_ref": ENTITY,
        "expected_revision": 0, "command_id": uuid4().hex,
        "data": {"http_sha256": hashlib.sha256(response).hexdigest(), "observed": observation["agent_improvement"]}})
    start = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"],
        "expected_revision": entity["revision"], "workflow_ref": WORKFLOW, "mode": "rust", "command_id": uuid4().hex})
    return client.wait(lambda: client.rpc("query.workflow_instance", {"id": start["execution_id"]}),
                       lambda row: row["record"]["data"]["status"] == "completed", 180)


def feedback(trial, context, client, delivery, result, candidate_execution):
    role = ROLE.rsplit(":", 1)[0]
    entry_list = client.rpc("query.role_experience", {"role_id": role, "limit": 50})["records"]
    proposal = delivery["proposal_output"]
    matching = [row for row in entry_list if row["project_id"] == context["project"]
                and row["agent_revision_id"] == proposal["agent_revision_id"]]
    entry = next((row for row in matching if row["session_id"] == proposal["session_id"]), None)
    if entry is None:
        assert matching, "Manager has no available experience in the acceptance project"
        entry = matching[0]
    reference = {"source_project_id": entry["project_id"], "snapshot_id": entry["snapshot_id"]}
    source = client.rpc("query.role_experience", {"role_id": role, **reference})
    assert source["integrity"] == "verified"
    save(trial / "experience-feedback-reference.json", source)
    owner = client.rpc("query.workspace")["active_project"]
    session = client.command("session.open", context["project"], owner["revision"], {"agent": PROPOSER, "force_new": True})

    def detail():
        return client.rpc("query.session", {"id": session["id"]})

    original_input = {
        "client_message_id": uuid4().hex, "workflow_improvement": True,
        "experience_refs": [reference],
        "input": f"这轮交付和回退验收已完成。候选提交 {result['commit']}，制品摘要 {result['candidate_sha256']}。"
                 f"原缺口复跑执行 {candidate_execution} 已通过，轻量目录、旧领域包及性能对照通过，"
                 "试点已切回基线并核对旧历史。请根据本轮经验和回执总结技术效果。当前输入用于确认本轮结果，"
                 "没有提供新的可复现能力缺口。记录收到的回执，等有新证据再启动交付。",
    }
    save(trial / "experience-feedback-input.json", original_input)
    submission = client.command("conversation.send", session["id"], detail()["session"]["revision"], original_input)
    save(trial / "experience-feedback-admission.json", submission)
    terminal = {"completed", "failed", "cancelled", "needs_reconciliation"}
    turn = client.wait(detail, lambda row: any(t["id"] == submission["id"] and t["status"] in terminal for t in row["turns"]), 280)
    save(trial / "experience-feedback-session.json", turn)
    assert any(t["id"] == submission["id"] and t["status"] == "completed" for t in turn["turns"]), submission["id"]
    runtime = turn["current_runtime_binding"]["agent_configuration"]
    assert runtime["agent_revision_id"] == proposal["agent_revision_id"]
    assert runtime["harness_revision_id"] == proposal["harness_ref"]
    assert runtime["model_revision_id"] == proposal["model_ref"]
    request = client.rpc("query.workflow_improvement", {"id": submission["workflow_improvement_id"]})
    origin = request["data"]["origin"]
    assert origin["kind"] == "discussion" and origin["turn_id"] == submission["id"]
    assert origin["experience"][0]["reference"] == reference
    save(trial / "experience-feedback-improvement.json", request)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trial", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--candidate-result", type=Path, required=True)
    args = parser.parse_args()
    trial = args.trial.resolve()
    context, client = connection(trial)
    release = read(args.candidate_result)
    assert release["passed"] and release["candidate_sha256"] == digest(args.candidate)
    assert release["baseline_sha256"] == digest(args.baseline)
    improvement = client.rpc("query.workflow_improvement", {"id": context["request_id"]})
    delivered = improvement["data"]
    assert delivered["outcome"] == "delivered" and delivered["delivery_receipt"]
    basis = delivered_basis(improvement)
    prior = [context["failure_execution_id"], delivered["proposal_execution_id"], delivered["delivery_execution_id"]]
    if delivered["status"] == "finished":
        prior.append(delivered["feedback_execution_id"])
    before = history(client, prior)
    assert before[delivered["delivery_execution_id"]]["status"] == "completed"
    save(trial / "history-before-switch.json", before)
    save(trial / "improvement-before-switch.json", improvement)
    stop(trial, context["pid"])
    try:
        candidate_context, candidate = launch(trial, context, args.candidate.resolve(), "adoption-host.log")
    except BaseException:
        launch(trial, context, args.baseline.resolve(), "adoption-recovery-host.log")
        raise
    try:
        response = trial / "adoption-http-capabilities.json"
        observed = capture(candidate, response, True)
        assert descriptor(observed) == release["candidate_descriptor"]
        assert history(candidate, prior) == before
        assert delivered_basis(candidate.rpc("query.workflow_improvement", {"id": context["request_id"]})) == basis
        probe = exercise_candidate(candidate, candidate_context, response.read_bytes())
        tested = probe["record"]["id"]
        save(trial / "adoption.json", {"host_sha256": candidate_context["host_sha256"], "commit": release["commit"],
                                      "original_probe": tested, "delivery": delivered["delivery_receipt"]})
        save(trial / "adoption-probe.json", probe)
    finally:
        rollback, baseline = restart(trial, candidate_context, args.baseline.resolve(), "rollback-host.log")
    assert "agent_improvement" not in capture(baseline, trial / "rollback-http-capabilities.json", True)
    after = history(baseline, prior)
    assert after == before and history(baseline, [tested])[tested]["status"] == "completed"
    final = baseline.rpc("query.workflow_improvement", {"id": context["request_id"]})
    assert delivered_basis(final) == basis
    save(trial / "improvement-after-rollback.json", final)
    save(trial / "history-after-rollback.json", after)
    save(trial / "rollback.json", {"host_sha256": rollback["host_sha256"], "history_unchanged": True,
                                   "capability_gap_visible_again": True})
    feedback(trial, rollback, baseline, delivered, release, tested)


if __name__ == "__main__":
    main()
