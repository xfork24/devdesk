#!/usr/bin/env python3
"""Drive the P5a product entry points and retain evidence from the authorized repository."""

import argparse
import base64
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen
from uuid import uuid4

from paired_review import completed_discussion, configure_review, verify_review
from p5a_repository_delivery import Client, DOMAIN, REPOSITORY, ROOT, boot, digest, github_token, read, save, source


NAMESPACE = "software-development.p5a-improvement-trial"
WORKFLOW = NAMESPACE + ".workflow:1"
ENTITY = NAMESPACE + ".probe:1"
ROLE = "software-development.role-team-manager:3"


def improvement_agent():
    catalog = read(DOMAIN / "catalog/manifest.json")
    identity = "software-development.agent-workflow-improvement-gpt-6-3-astra-codex"
    revision = max(row["revision"] for path in catalog["types"]["agent"]
                   if (row := read(DOMAIN / "catalog" / path))["identity"] == identity
                   and row["role_ref"] == ROLE)
    return f"{identity}:{revision}"


PROPOSER = improvement_agent()
PATCH = "/steps/2/executor/arguments/expected/source/pointer"


def src(step, port="result", pointer=""):
    return {"type": "source", "source": {"step": step, "port": port, "pointer": pointer}}


def literal(value):
    return {"type": "constant", "value": value}


def tool_step(key, name, tool, args, delivery, after=()):
    return {"key": key, "stage": "verify", "name": name, "dependencies": list(after),
            "executor": {"type": "tool", "tool_ref": tool, "arguments": args},
            "outputs": {"result": {"delivery_ref": delivery}}}


def archive(output):
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable}
    cli = ROOT / "sdk/domain/cli/devdesk-domain.mjs"
    echo = NAMESPACE + ".compare"
    properties = {field: {"type": "string"} for field in ("cached", "current", "authoritative", "mode")}
    probe = {"type": "object", "properties": properties, "required": list(properties), "additionalProperties": False}
    call = {"type": "object", "required": ["candidate", "expected", "current", "mode"],
            "properties": {field: {"type": "string"} for field in ("candidate", "expected", "current", "mode")},
            "additionalProperties": False}
    result = {"type": "object", "required": ["candidate", "expected", "matches"],
              "properties": {"candidate": {"type": "string"}, "expected": {"type": "string"}, "matches": {"type": "boolean"}},
              "additionalProperties": False}
    documents = [
        source("delivery_type", NAMESPACE + ".input", 1, "Repository verification input",
               {"format": "json", "content_schema": probe}, spec_refs=["software-development.spec-workflow-improvement:1"]),
        source("delivery_type", NAMESPACE + ".verdict", 1, "Revision comparison",
               {"format": "json", "content_schema": result, "producer": {"kind": "platform", "tools": [echo]}},
               spec_refs=["software-development.spec-workflow-improvement:1"]),
        source("tool", echo, 1, "Compare actually tested revision",
               {"qualified_name": echo, "implementation": "domain", "handler": echo,
                "input_schema": call, "output_schema": result}),
        source("workflow", WORKFLOW.rsplit(":", 1)[0], 1, "Repository regression evidence check",
               {"schema_version": 6, "stages": [{"key": "verify", "name": "Repository regression"}],
                "inputs": {"probe": {"delivery_ref": NAMESPACE + ".input:1"},
                           "test_configuration": {"delivery_ref": "software-development.delivery-project-test-configuration:4",
                                                  "provided_by": "engineering.tests/1"}},
                "steps": [
                    tool_step("workspace", "Read real project checkout", "engineering-tool-workspace-current:2",
                              {"owner_id": literal("$project")}, "software-development.delivery-workspace-snapshot:3"),
                    tool_step("regression", "Run repository regression in Docker", "engineering-tool-project-tests:4",
                              {"workspace": src("workspace")}, "software-development.delivery-regression-test-receipt:2", ("workspace",)),
                    tool_step("compare", "Compare tested and requested revision", echo + ":1",
                              {"candidate": src("regression", pointer="/candidate"), "expected": src("$input", "probe", "/cached"),
                               "current": src("$input", "probe", "/current"),
                               "mode": src("$input", "probe", "/mode")}, NAMESPACE + ".verdict:1", ("regression",)),
                ]}),
    ]
    built = output / "software-development-p5a-improvement.zip"
    with tempfile.TemporaryDirectory(prefix="devdesk-improvement-") as temporary:
        package = Path(temporary) / "software-development"
        shutil.copytree(DOMAIN, package, ignore=shutil.ignore_patterns("node_modules", "dist", "__pycache__"))
        manifest_file = package / "domain.json"
        manifest = read(manifest_file)
        manifest["version"] = "0.6.53-p5a-closure.2"
        manifest["runtime"]["handlers"][echo] = {"input_schema": call, "output_schema": result}
        save(manifest_file, manifest)
        worker = package / "runtime/worker.mjs"
        with worker.open("a") as file:
            file.write(f"""
handlers[{json.dumps(echo)}] = ({{ candidate, expected, current, mode }}) => {{
  const matches = candidate === expected;
  if (!matches && mode === "enforce") {{
    throw refuse("domain_handler_rejected", `Frozen compare inputs: expected (cached) = ${{expected}}, current = ${{current}}; the sealed Docker regression receipt tested ${{candidate}}.`);
  }}
  return {{ candidate, expected, matches }};
}};
""")
        catalog_file = package / "catalog/manifest.json"
        catalog = read(catalog_file)
        for index, document in enumerate(documents):
            relative = f"trial/{index}.json"
            path = package / "catalog" / relative
            path.parent.mkdir(exist_ok=True)
            save(path, document)
            catalog["types"][document["type"]].append(relative)
        save(catalog_file, catalog)
        entities_file = package / "entity-types/engineering.json"
        entities = read(entities_file)
        entities[ENTITY] = {"name": "Repository regression probe", "schema": probe,
                            "workflows": {WORKFLOW: {"input": "probe", "outputs": {}}}}
        save(entities_file, entities)
        subprocess.run(["node", str(cli), "check", str(package), "--write"], env=env, check=True)
        subprocess.run(["node", str(cli), "build", str(package), "--out", str(built), "--asset",
                        f"{ROOT / 'target/web/software'}:ui/web"], env=env, check=True)
    return built


def revision(branch):
    from urllib.parse import quote
    endpoint = f"https://api.github.com/repos/{REPOSITORY}/commits/{quote(branch, safe='')}"
    with urlopen(Request(endpoint, headers={"Authorization": f"Bearer {github_token()}",
                                            "Accept": "application/vnd.github+json"}), timeout=30) as response:
        return json.load(response)["sha"]


def checks(commit):
    return [
        {"step": "regression", "port": "result", "pointer": "/candidate", "equals": commit},
        {"step": "regression", "port": "result", "pointer": "/status", "equals": "succeeded"},
        {"step": "regression", "port": "result", "pointer": "/counts/passed", "equals": 2},
        {"step": "compare", "port": "result", "pointer": "/matches", "equals": True},
    ]


def verification(probe, commit, stale_field):
    def case(key, kind, **changes):
        return {"key": key, "class": kind, "inputs": {"probe": {**probe, **changes}},
                "checks": checks(commit), "baseline_passes": kind == "retained"}

    return [
        case("original", "original"),
        case("empty", "holdout", **{stale_field: ""}),
        case("short", "holdout", **{stale_field: commit[:12]}),
        case("fresh", "retained", **{stale_field: commit}),
        case("strict", "retained", mode="enforce", **{stale_field: commit}),
    ]


def configure(client, project, baseline, fields, cases, evaluation):
    existing = client.rpc("query.workflow_improvement")
    return client.command("workflow.improvement.configure", project, existing["revision"], {
        "enabled": True, "baseline_ref": baseline, "proposer_ref": PROPOSER,
        "proposal_workflow_ref": "software-development.workflow-improvement-proposal:3",
        "required_skill_refs": ["builtin-skill-agent-improvement:1", "software-development.skill-workflow-improvement:1"],
        "feedback_workflow_ref": "software-development.workflow-improvement-feedback:4",
        "failure_step": "compare", "failure_code": "domain_handler_rejected", "editable_fields": {PATCH: fields},
        "verification_cases": cases, "max_attempts": 2, "evaluation": evaluation,
    })


def verify_request(client, output, key):
    # Bound time without a new receipt. Only the Host decides the execution
    # budget, including when a run should be rejected for exceeding it.
    revision = None
    deadline = time.monotonic() + 720
    while time.monotonic() < deadline:
        observation = client.rpc("query.workflow_improvement", {"id": key})
        if observation.get("data") and observation["revision"] != revision:
            assert observation["id"] == key
            revision = observation["revision"]
            deadline = time.monotonic() + 720
            save(output, observation)
            status = observation["data"]["status"]
            if status in ("finished", "blocked"):
                data = observation["data"]
                assert status == "finished" and data["outcome"] == "accepted", (
                    key, status, data.get("outcome"), data.get("reason_code"), output
                )
                verify_review(data, key)
                return data
        time.sleep(5)
    raise TimeoutError((key, output))


def capture_run(client, directory, key):
    row = client.rpc("query.workflow_instance", {"id": key})
    directory.mkdir(exist_ok=True, parents=True)
    save(directory / "run.json", row)
    for step in row["record"]["data"]["steps"]:
        if step["outputs"]:
            result = client.rpc("workflow.outputs.read", {"id": key, "ids": list(step["outputs"].values())})
            save(directory / f"{step['step']}-outputs.json", result)
    return row["record"]["data"]


def capture_iteration(client, directory, receipt):
    for name, key in [("proposal", receipt["proposal_execution_id"]), ("actual-use", receipt["use_execution_id"]),
                      ("feedback", receipt["feedback_execution_id"]),
                      ("review", receipt["independent_review"]["run_id"]),
                      *[(f"{side}-{i}-{proof['case']}", proof["run_id"])
                        for side in ("baseline_verification", "verification") for i, proof in enumerate(receipt[side])]]:
        capture_run(client, directory / name, key)
    definitions = client.rpc("query.configuration_records", {"refs": [receipt["policy"]["baseline_ref"], receipt["candidate_ref"]]})
    save(directory / "workflow-versions.json", definitions)
    for round in receipt["rounds"]:
        rejected = directory / f"rejected-{round['attempt']}"
        capture_run(client, rejected / "proposal", round["proposal_execution_id"])
        for phase in ("baseline_verification", "verification"):
            for i, proof in enumerate(round.get(phase) or []):
                if proof.get("run_id"):
                    capture_run(client, rejected / f"{phase}-{i}-{proof['case']}", proof["run_id"])
        if (round.get("rejection") or {}).get("run_id"):
            capture_run(client, rejected / "rejection", round["rejection"]["run_id"])
        if round["candidate_ref"]:
            records = client.rpc("query.configuration_records", {"refs": [round["candidate_ref"]]})
            save(rejected / "candidate.json", records)


def discuss(client, project, baseline, probe, commit, output, evaluation):
    report = {**probe, "current": "cached-project-discovery", "mode": "report"}
    cases = verification(report, commit, "current")
    save(output / "discussion-policy.json", configure(client, project, baseline, ["/authoritative"], cases, evaluation))
    project_row = client.rpc("query.workspace")["active_project"]
    session = client.command("session.open", project, project_row["revision"], {"agent": PROPOSER, "force_new": True})
    detail = lambda: client.rpc("query.session", {"id": session["id"]})
    first = client.command("conversation.send", session["id"], detail()["session"]["revision"], {
        "client_message_id": uuid4().hex,
        "input": "请记住回归证据必须对应 Docker 实际测试的 Git 提交。用一句话说明你会怎样核对。",
    })
    completed = client.wait(detail, lambda row: any(turn["id"] == first["id"] and turn["status"] == "completed"
                                                      for turn in row["turns"]), 240)
    save(output / "discussion-source.json", completed)
    experience, entry = completed_discussion(client, ROLE, session["id"], first["id"])
    save(output / "discussion-experience.json", experience)
    references = [{"source_project_id": entry["project_id"], "snapshot_id": entry["snapshot_id"]}]
    sent = client.command("conversation.send", session["id"], detail()["session"]["revision"], {
        "client_message_id": uuid4().hex, "workflow_improvement": True, "experience_refs": references,
        "input": "补充一个实际问题：输入里的 current 可能来自缓存。请改进项目回归流程，用 authoritative 字段与 Docker 实际测试的提交核对。保留其他步骤和验收要求。",
    })
    save(output / "discussion-send.json", sent)
    return verify_request(client, output / "discussion-round.json", sent["workflow_improvement_id"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--host", type=Path, default=ROOT / "target/release/devdesk-host")
    parser.add_argument("--branch", default="codex/p5a-delivery-20261211")
    parser.add_argument("--codex-auth-source", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--reviewer-env", type=Path, help="Private GLM Coding Plan dotenv for a debug Host")
    args = parser.parse_args()
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=False)
    zip_path = archive(args.output)
    commit, cached = revision(args.branch), revision("main")
    assert cached != commit
    url, pid = boot(args.output, args.host.resolve(), args.codex_auth_source, reviewer_env=args.reviewer_env)
    context = {"url": url, "pid": pid, "repository": REPOSITORY, "branch": args.branch, "commit": commit,
               "host_sha256": digest(args.host), "package_sha256": digest(zip_path)}
    save(args.output / "context.json", context)
    client = Client(url)
    client.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:2"})
    body = base64.b64encode(zip_path.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": body})
    installed = client.rpc("domain.install", {"archive": body, "approved_review_digest": review["review_digest"]})
    activated = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = activated["epoch"]
    project = client.rpc("domain.project.create", {"epoch": activated["epoch"], "command_id": uuid4().hex,
                         "title": "P5a system-owned workflow improvement",
                         "connection": {"repository": REPOSITORY, "mainline": args.branch}})["id"]
    client.open(project)
    context.update(project=project, domain_epoch=activated["epoch"])
    save(args.output / "context.json", context)
    client.wait(lambda: client.rpc("query.workspace"), lambda view: view["repository_ready"], 300)
    latest = client.rpc("query.workspace")["active_project"]
    saved = client.command("project.configuration.update", project, latest["revision"], {"workflow_ref": WORKFLOW,
                           "role_agent_bindings": {ROLE: PROPOSER}, "orchestration": {"mode": "rust"}})
    assert saved["data"]["test_configuration"]["regression"], "No actual configured repository test recipe"
    probe = {"cached": cached, "current": commit, "authoritative": commit, "mode": "report"}
    evaluation = configure_review(client)
    cases = verification(probe, commit, "cached")
    save(args.output / "policy.json", configure(client, project, WORKFLOW, ["/current"], cases, evaluation))
    scope = {"project_id": project, "epoch": activated["epoch"]}
    entity = client.rpc("domain.entity.put", {**scope, "entity_id": str(uuid4()), "type_ref": ENTITY, "expected_revision": 0,
                        "command_id": uuid4().hex, "data": {**probe, "mode": "enforce"}})
    start = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"], "expected_revision": entity["revision"],
                       "workflow_ref": WORKFLOW, "mode": "rust", "command_id": uuid4().hex})
    save(args.output / "failing-start.json", start)
    failed = client.wait(lambda: client.rpc("query.workflow_instance", {"id": start["execution_id"]}),
                         lambda view: view.get("record", {}).get("data", {}).get("status") == "failed", 360)
    save(args.output / "initial-failure.json", failed)
    step = next(step for step in failed["record"]["data"]["steps"] if step["step"] == "compare" and step.get("failure"))
    from_failure = verify_request(client, args.output / "failure-round.json", f"workflow_improvement_request:{step['id']}")
    capture_iteration(client, args.output / "failure-round", from_failure)
    from_discussion = discuss(client, project, from_failure["candidate_ref"], probe, commit, args.output, evaluation)
    capture_iteration(client, args.output / "discussion-round", from_discussion)
    final = client.rpc("query.project_configuration")
    assert final["configuration"]["data"]["workflow_ref"] == from_discussion["candidate_ref"]
    save(args.output / "project-selection.json", final)
    owner = client.rpc("query.workspace")["active_project"]
    rollback = client.command("project.configuration.update", project, owner["revision"],
                              {**final["configuration"]["data"], "workflow_ref": WORKFLOW,
                               "source_configuration_id": final["configuration"]["id"]})
    save(args.output / "rollback-selection.json", rollback)
    owner = client.rpc("query.workspace")["active_project"]
    rollback_run = client.command("workflow.start", project, owner["revision"],
                                  {"work_configuration_ref": rollback["id"], "inputs": {"probe": probe}})
    client.wait(lambda: client.rpc("query.workflow_instance", {"id": rollback_run["id"]}),
                lambda view: view["record"]["data"]["status"] == "completed", 300)
    replay = capture_run(client, args.output / "rollback", rollback_run["id"])
    assert replay["workflow_ref"] == WORKFLOW
    comparison = read(args.output / "rollback/compare-outputs.json")["outputs"][0]["data"]["value"]
    assert comparison == {"candidate": commit, "expected": cached, "matches": False}
    historical = client.rpc("query.workflow_instance", {"id": start["execution_id"]})
    assert historical["record"]["data"]["workflow_ref"] == WORKFLOW
    assert historical["record"]["data"]["status"] == "failed"
    save(args.output / "original-history.json", historical)
    save(args.output / "RESULT.json", {"passed": True, "repository": REPOSITORY, "project": project,
        "tested_commit": commit, "rollback_run": rollback_run["id"],
        "workflow_versions": [WORKFLOW, from_failure["candidate_ref"], from_discussion["candidate_ref"]]})


if __name__ == "__main__":
    main()
