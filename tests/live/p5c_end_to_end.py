#!/usr/bin/env python3
"""Start a real Feature delivery and require adoption evidence before native RSI feedback."""

import argparse
import json
from pathlib import Path
import subprocess
import sys

from p5a_improvement import capture_run, src
from p5a_repository_delivery import DOMAIN, FEATURE_FILE, FEATURE_WORKFLOW, digest, read, save, source
from p5c_feedback_closure import read_state
from p5c_platform_improvement import NS, PROPOSER, ROLE, connection, object_schema, start
from p5c_release_cycle import exercise_candidate, history, restart
from p5c_verify_candidate import capture, descriptor


RELEASE = NS + ".release-delivery"
RESULT = NS + ".adopted-release"
PRODUCT = "software-development.role-product-project-manager:1"
CODEX_PRODUCT = "software-development.agent-product-project-manager-codex-gpt-6-2-sol-high:2"
RELEASE_STEP = "verified_host_adoption"


def delivery():
    feature = read(FEATURE_FILE)
    feature.update({"identity": RELEASE, "revision": 1, "name": "P5c Feature engineering delivery and Host adoption"})
    document = feature["data"]
    # Preserve the factory PR phase and all its original approvals. The trial's
    # post-merge verification consumes both outputs in that same phase.
    phase = next(step["executor"] for step in document["steps"] if step["key"] == "phase_delivery")
    phase["reviews"].append(RELEASE_STEP)
    phase["operations"].append({
        "key": RELEASE_STEP, "name": "核对签名 Host 的验证与采用回执",
        "dependencies": ["merge"], "executor": {"type": "agent", "role_ref": ROLE},
        "inputs": {"merge": src("merge"), "candidate_regression": src("merge_regression")},
        "access": {"delivery_input_references": True},
        "task_instructions": (
            "你是发起本轮平台改进的 DevDesk Manager。读取正式合入和合并候选回归原件，核对已合入本项目专用分支的提交与 PR。"
            "先返回 needs_input，要求试点制品执行器从确切合入提交构建并独立检验签名 Host，再仅在本轮隔离项目采用候选并复跑原缺口。"
            "暂停当前步骤等待执行器回执，不能自行声明已经构建、验证或采用。"
            "收到真实执行回执后，核对 commit 和 pull_request 与已冻结的工程回执一致，verified 和 adopted 均为 true，"
            "检查两份签名制品 SHA、独立兼容与性能原件摘要 verification_sha256，和在同项目复跑通过的 original_probe。"
            "全部核对后按正常最终输出信封交付 result，其中字段 commit、pull_request、candidate_sha256、baseline_sha256、"
            "verification_sha256、original_probe、verified、adopted 一律逐值照录已提供的回执，不增加或发明字段。"
            "任何字段缺失或不一致须返回 needs_input 指明缺口，不能完成。"
        ),
        "outputs": {"result": {"delivery_ref": RESULT + ":1"}},
        "budget": {"max_turns": 8, "timeout_seconds": 300, "retry_limit": 5},
    })
    document["outputs"]["result"]["step"] = RELEASE_STEP
    document["completion"]["rules"].extend({"op": "equals", "source": src(RELEASE_STEP, pointer="/" + field)["source"],
                                             "value": True} for field in ("verified", "adopted"))
    sha = {"type": "string", "pattern": "^[a-f0-9]{64}$"}
    receipt = object_schema({"commit": {"type": "string", "pattern": "^[a-f0-9]{40}$"},
                             "pull_request": {"type": "integer", "minimum": 1},
                             "candidate_sha256": sha, "baseline_sha256": sha, "verification_sha256": sha,
                             "original_probe": {"type": "string", "minLength": 1},
                             "verified": {"const": True}, "adopted": {"const": True}})
    result = source("delivery_type", RESULT, 1, "P5c independently verified Host release", {"format": "json", "content_schema": receipt},
                    spec_refs=["software-development.spec-platform-improvement:1"])
    return feature, result


def launch():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("output", "host", "web-asset", "design"):
        parser.add_argument("--" + key, type=Path, required=True)
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--repository", required=True)
    parser.add_argument("--branch", required=True)
    args = parser.parse_args()
    configuration = delivery()
    save(args.design, {"execution_sources": configuration,
                       "engineering_base": FEATURE_WORKFLOW,
                       "role_overrides": {PRODUCT: CODEX_PRODUCT}, "argv": sys.argv[1:]})
    start(args, delivery_fixture=configuration, role_overrides={PRODUCT: CODEX_PRODUCT})


def release_state(output):
    context, client = connection(output)
    request = client.rpc("query.workflow_improvement", {"id": context["request_id"]})
    data = request["data"]
    assert data["status"] == "delivering", data["status"]
    root = data["delivery_execution_id"]
    workflow = client.rpc("query.workflow_control", {"id": root, "view": "summary", "limit": 64})
    steps = {step["step"]: step["execution"] for step in workflow["steps"]}
    adoption = steps[RELEASE_STEP]
    assert adoption["status"] == "waiting_input", adoption
    merged = steps["merge"]
    regression = steps["merge_regression"]
    assert merged["status"] == regression["status"] == "completed"
    records = client.rpc("workflow.outputs.read", {"id": root, "ids": [row["outputs"]["result"]
                         for row in (merged, regression)], "max_bytes": 65536})["outputs"]
    by_id = {record["id"]: record for record in records}
    merge = by_id[merged["outputs"]["result"]]["data"]["value"]
    proof = by_id[regression["outputs"]["result"]]["data"]["value"]
    pull = merge["pull_request"]
    ref = "refs/heads/" + context["branch"]
    remote = subprocess.check_output(["git", "ls-remote", "--exit-code", "origin", ref], text=True).split()[0]
    assert pull["repository"] == context["repository"] and pull["base_branch"] == context["branch"], pull
    assert pull["merged"] is True and merge["synchronized"] is True
    assert pull["merge_commit"] == remote == proof["candidate"], (pull, proof)
    counts = proof["counts"]
    assert proof["status"] == "succeeded" and proof["exit_code"] == 0 and proof["writer_revoked"]
    assert counts["tests"] == counts["passed"] > 0 and counts["failed"] == counts["skipped"] == 0, counts
    session = client.rpc("query.session", {"id": adoption["session_id"]})
    binding = session["current_runtime_binding"]["agent_configuration"]
    assert binding["agent_revision_id"] == PROPOSER, binding
    assert binding["harness_revision_id"] == "builtin-harness-codex-managed:2", binding
    assert binding["model_revision_id"] == "builtin-model-gpt-6-2-sol-high:1", binding
    archive = {"request": request, "workflow": workflow, "adoption_session": session, "merge_record": merge,
               "regression_record": proof, "remote_sha": remote}
    save(output / "merged-awaiting-adoption.json", archive)
    return context, client, data, root, adoption, pull


def adopt_and_feedback(output, baseline, candidate, verified):
    context, client, data, root, adoption, pull = release_state(output)
    comparison = read(verified)
    assert comparison["passed"] and comparison["commit"] == pull["merge_commit"]
    assert comparison["baseline_sha256"] == digest(baseline) and comparison["candidate_sha256"] == digest(candidate)
    prior = [context["failure_execution_id"], data["proposal_execution_id"], root]
    before = history(client, prior)
    save(output / "before-adoption-history.json", before)
    adopted, client = restart(output, context, candidate, "candidate-host.log")
    response = output / "adopted-capabilities.json"
    assert descriptor(capture(client, response, True)) == comparison["candidate_descriptor"]
    assert history(client, prior) == before
    probe = exercise_candidate(client, adopted, response.read_bytes())
    save(output / "adopted-original-probe.json", probe)
    receipt = {"commit": pull["merge_commit"], "pull_request": pull["number"],
               "candidate_sha256": comparison["candidate_sha256"], "baseline_sha256": comparison["baseline_sha256"],
               "verification_sha256": digest(verified), "original_probe": probe["record"]["id"],
               "verified": True, "adopted": True}
    save(output / "adoption-verified-input.json", receipt)
    view = client.rpc("query.workflow_control", {"id": root, "view": "summary", "limit": 64})
    control = next(step for step in view["steps"] if step["step"] == RELEASE_STEP)
    resumed = control["execution"]
    assert resumed["id"] == adoption["id"] and resumed["status"] == "waiting_input"
    payload = {"step": RELEASE_STEP, "execution_id": resumed["id"], "plan_revision_id": resumed["plan_revision_id"],
               "control_version": view["runtime"]["control_version"], "expected_step_revision": control["step_revision"],
               "input": json.dumps(receipt, ensure_ascii=False)}
    save(output / "adoption-step-input.json", payload)
    registered = client.command("workflow.step.input", root, view["record"]["revision"], payload)
    save(output / "adoption-step-receipt.json", registered)

    def request():
        return client.rpc("query.workflow_improvement", {"id": context["request_id"]})

    terminal = client.wait(request, lambda row: row["data"]["status"] == "finished", 480)
    save(output / "terminal-native-feedback.json", terminal)
    outcome = terminal["data"]
    assert outcome["delivery_execution_id"] == root and outcome["outcome"] == "delivered"
    assert outcome["delivery_receipt"]["result"] == receipt, outcome["delivery_receipt"]
    assert outcome["feedback_output"]["agent_revision_id"] == PROPOSER
    feedback_id = outcome["feedback_execution_id"]
    feedback = capture_run(client, output / "native-feedback", feedback_id)
    assert feedback["inputs"]["feedback"]["delivery_receipt"]["result"] == receipt
    session = client.rpc("query.session", {"id": outcome["feedback_output"]["session_id"]})
    save(output / "feedback-agent-session.json", session)
    feature = outcome["delivery_work"]["id"]
    database = Path(client.rpc("query.workspace")["project_database"])
    archive = client.wait(lambda: read_state(database, context["request_id"], feature), lambda row: row["feature_cut"], 180)
    assert archive["packed_revision_status"] == (terminal["revision"], "finished"), archive
    save(output / "terminal-pack-proof.json", archive)
    assert request() == terminal

    frozen_ids = [*prior, receipt["original_probe"], feedback_id]
    adopted_history = history(client, frozen_ids)
    save(output / "adopted-terminal-history.json", adopted_history)
    rolled_back, client = restart(output, adopted, baseline, "rollback-host.log")
    assert "agent_improvement" not in capture(client, output / "rollback-capabilities.json", True)
    restored = history(client, frozen_ids)
    assert restored == adopted_history
    assert request() == terminal
    save(output / "post-rollback-history.json", restored)
    save(output / "rollback-proof.json", {"host_sha256": rolled_back["host_sha256"], "same_request": terminal["id"],
                                          "terminal_state": terminal["data"]["status"], "preserved_history": frozen_ids})


def release():
    parser = argparse.ArgumentParser(description="Adopt the independently verified merged Host and complete the same request")
    for name in ("output", "baseline", "candidate", "verified"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    adopt_and_feedback(args.output.resolve(), args.baseline.resolve(), args.candidate.resolve(), args.verified.resolve())


if __name__ == "__main__":
    if sys.argv[1:2] == ["release"]:
        del sys.argv[1]
        release()
    else:
        launch()
