#!/usr/bin/env python3
"""Start the product-owned P5c improvement on an isolated repository branch."""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from uuid import uuid4

from p5a_improvement import capture_run, literal, src, tool_step
from p5a_repository_delivery import Client, DOMAIN, FEATURE_WORKFLOW, ROOT, boot, digest, read, save, source
from workflow_observer import read_workflow_tree

NS = "software-development.p5c-trial"
WORKFLOW = NS + ".inspect:1"
ENTITY = NS + ".probe:1"
PROPOSER = "builtin-devdesk-agent-administrator:4"
ROLE = "builtin-devdesk-role-administrator:2"
DELIVERY = FEATURE_WORKFLOW


def shipped(identity):
    """The one revision of a workflow the software development package ships."""
    folder = ROOT / "plugins/software-development/catalog/workflows"
    records = (json.loads(path.read_text()) for path in folder.glob("*.json"))
    revision = max(record["revision"] for record in records if record["identity"] == identity)
    return f"{identity}:{revision}"


PROPOSAL = shipped("software-development.workflow-platform-improvement-proposal")
FEEDBACK = shipped("software-development.workflow-platform-improvement-feedback")


def object_schema(properties):
    return {"type": "object", "properties": properties, "required": list(properties), "additionalProperties": False}


def package(output, asset, *, delivery_fixture=None):
    string = {"type": "string", "minLength": 1}
    probe = object_schema({"http_sha256": string, "observed": {"type": ["object", "null"]}})
    verdict = object_schema({"supported": {"type": "boolean"}})
    method = NS + ".verify"
    documents = [
        source("delivery_type", NS + ".observation", 1, "Host Capability Observation",
               {"format": "json", "content_schema": probe}, spec_refs=["software-development.spec-platform-improvement:1"]),
        source("delivery_type", NS + ".diagnostic", 1, "Host Capability Diagnostic",
               {"format": "json", "content_schema": verdict, "producer": {"kind": "platform", "tools": [method]}}, spec_refs=["software-development.spec-platform-improvement:1"]),
        source("tool", method, 1, "Verify actual Host capabilities",
               {"qualified_name": method, "implementation": "domain", "handler": method,
                "input_schema": probe, "output_schema": verdict}),
        source("workflow", WORKFLOW.split(":")[0], 1, "External capability discovery check",
               {"schema_version": 6, "stages": [{"key": "verify", "name": "Verify"}],
                "inputs": {"probe": {"delivery_ref": NS + ".observation:1"}},
                "steps": [tool_step("verify", "Verify published improvement manifest", method + ":1",
                                    {key: src("$input", "probe", "/" + key) for key in probe["required"]},
                                    NS + ".diagnostic:1")]}),
    ]
    if delivery_fixture:
        workflow, *extra = delivery_fixture
        documents.extend((workflow, *extra))
    built = output / "software-development-p5c.zip"
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable}
    cli = ROOT / "sdk/domain/cli/devdesk-domain.mjs"
    with tempfile.TemporaryDirectory(prefix="devdesk-p5c-") as temporary:
        folder = Path(temporary) / "software-development"
        shutil.copytree(DOMAIN, folder, ignore=shutil.ignore_patterns("node_modules", "dist"))
        config = read(folder / "domain.json")
        config["version"] = "0.6.54-p5c.1"
        config["runtime"]["handlers"][method] = {"input_schema": probe, "output_schema": verdict}
        save(folder / "domain.json", config)
        with (folder / "runtime/worker.mjs").open("a") as stream:
            message = (
                "Authenticated GET /capabilities?detail=1 has no agent_improvement descriptor. "
                "External SDKs can discover improvement RPCs but cannot determine the Host's supported targets. "
                "The detailed catalog should advertise agent_improvement with schema_version 1 and targets including workflow, skill, and platform. "
                "Detailed CLI and HTTP surfaces should agree. Preserve the lightweight catalog and existing discovery fields."
            )
            stream.write(
                f"\nhandlers[{json.dumps(method)}] = ({{http_sha256, observed}}) => {{\n"
                f"  if (observed === null) throw refuse('platform_capability_missing', "
                f"{json.dumps(message)} + ' Evidence SHA-256: ' + http_sha256);\n"
                f"  return {{supported: true}};\n"
                f"}};\n"
            )
        path = folder / "catalog/manifest.json"
        catalog = read(path)
        for index, document in enumerate(documents):
            relative = f"p5c/{index}.json"
            file = folder / "catalog" / relative
            file.parent.mkdir(exist_ok=True, parents=True)
            save(file, document)
            catalog["types"][document["type"]].append(relative)
        save(path, catalog)
        entity_path = folder / "entity-types/engineering.json"
        entities = read(entity_path)
        entities[ENTITY] = {"name": "Platform Capability Probe", "schema": probe,
                            "workflows": {WORKFLOW: {"input": "probe", "outputs": {}}}}
        if delivery_fixture:
            entities["software-development.feature:1"]["workflows"][
                f"{workflow['identity']}:{workflow['revision']}"
            ] = {"input": "feature", "outputs": {}}
        save(entity_path, entities)
        subprocess.run(["node", str(cli), "check", str(folder), "--write"], env=env, check=True)
        subprocess.run(["node", str(cli), "build", str(folder), "--out", str(built), "--asset", f"{asset}:ui/web"], env=env, check=True)
    return built


def connection(output):
    context = read(output / "context.json")
    client = Client(context["url"], domain_epoch=context["domain_epoch"])
    client.open(context["project"])
    return context, client


def start(args, *, delivery_fixture=None, role_overrides=None):
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    archive = package(output, args.web_asset.resolve(), delivery_fixture=delivery_fixture)
    delivery = DELIVERY
    if delivery_fixture:
        workflow = delivery_fixture[0]
        delivery = f"{workflow['identity']}:{workflow['revision']}"
    url, pid = boot(output, args.host.resolve(), args.auth)
    client = Client(url)
    snapshot_bytes = client.http.open(url + "/capabilities?detail=1").read()
    snapshot = json.loads(snapshot_bytes)
    assert snapshot["discovery"]["schema_version"] == 1 and "agent_improvement" not in snapshot
    (output / "baseline-http-capabilities.json").write_bytes(snapshot_bytes)
    cli = json.loads(subprocess.check_output([args.host, "capabilities", "--describe"]))
    assert "agent_improvement" not in cli
    save(output / "baseline-cli-capabilities.json", cli)
    client.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:2"})
    encoded = base64.b64encode(archive.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": encoded})
    installed = client.rpc("domain.install", {"archive": encoded, "approved_review_digest": review["review_digest"]})
    active = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = active["epoch"]
    created = client.rpc("domain.project.create", {"epoch": active["epoch"], "command_id": uuid4().hex,
        "title": "P5c DevDesk platform improvement",
        "connection": {"repository": args.repository, "mainline": args.branch}})
    project = created["id"]
    context = {"project": project, "domain_epoch": active["epoch"], "url": url, "pid": pid,
               "repository": args.repository, "branch": args.branch,
               "host_sha256": digest(args.host), "package_sha256": digest(archive)}
    save(output / "context.json", context)
    client.open(project)
    client.wait(lambda: client.rpc("query.workspace"), lambda state: state["repository_ready"], 420)
    defaults = read(DOMAIN / "catalog/defaults.json")["role_agent_bindings"]
    bindings = {**defaults, ROLE: PROPOSER, "software-development.role-architect:2": "software-development.agent-gpt-6-2-sol-architect:17",
                **(role_overrides or {})}
    owner = client.rpc("query.workspace")["active_project"]
    saved = client.command("project.configuration.update", project, owner["revision"], {
        "workflow_ref": WORKFLOW, "role_agent_bindings": bindings, "orchestration": {"mode": "rust"},
        "test_configuration": {"language": "JavaScript", "independent_runner": "node_test",
           "regression": {"runner": "node_test", "files": ["tests/fixtures/p5c/capability-discovery-compatibility.test.mjs"], "timeout_seconds": 60}},
    })
    save(output / "selection.json", saved)
    policy = client.command("workflow.improvement.configure", project, 0, {
        "enabled": True, "baseline_ref": WORKFLOW, "proposer_ref": PROPOSER,
        "required_skill_refs": ["builtin-skill-agent-improvement:1", "builtin-devdesk-skill-platform-improvement:1"],
        "proposal_workflow_ref": PROPOSAL,
        "feedback_workflow_ref": FEEDBACK,
        "failure_step": "verify", "failure_code": "domain_handler_rejected",
        "platform": {"entity_type_ref": "software-development.feature:1", "delivery_workflow_ref": delivery},
        "verification_cases": [], "max_attempts": 1,
    })
    save(output / "policy.json", policy)
    trigger(output, context, client)


def trigger(output, context, client):
    if "request_id" in context:
        raise RuntimeError("This trial already has a platform improvement request")
    snapshot_bytes = (output / "baseline-http-capabilities.json").read_bytes()
    snapshot = json.loads(snapshot_bytes)
    scope = {"project_id": context["project"], "epoch": context["domain_epoch"]}
    probe = {**scope, "entity_id": str(uuid4()), "type_ref": ENTITY,
        "expected_revision": 0, "command_id": uuid4().hex,
        "data": {"http_sha256": hashlib.sha256(snapshot_bytes).hexdigest(), "observed": snapshot.get("agent_improvement")}}
    save(output / "baseline-probe-input.json", probe)
    entity = client.rpc("domain.entity.put", probe)
    start = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"],
        "expected_revision": entity["revision"], "workflow_ref": WORKFLOW, "mode": "rust", "command_id": uuid4().hex})
    execution = start["execution_id"]
    captured = client.wait(lambda: client.rpc("query.workflow_instance", {"id": execution}),
                           lambda run: run["record"]["data"]["status"] == "failed", 180)
    failure = next(row for row in captured["record"]["data"]["steps"] if row["step"] == "verify")
    context["failure_execution_id"] = execution
    context["request_id"] = "workflow_improvement_request:" + failure["id"]
    capture_run(client, output / "baseline-failure", execution)
    save(output / "context.json", context)
    print(json.dumps(context, ensure_ascii=False))


def status(output):
    context, client = connection(output)
    request = client.rpc("query.workflow_improvement", {"id": context["request_id"]})
    save(output / "improvement.json", request)
    result = {key: request["data"].get(key) for key in ("status", "outcome", "reason", "proposal_execution_id",
                                                       "delivery_work", "delivery_execution_id", "feedback_execution_id")}
    for key in ("proposal_execution_id", "delivery_execution_id", "feedback_execution_id"):
        root = result[key]
        if not root:
            continue
        tree = read_workflow_tree(client, root, representation="detail")
        save(output / (key + ".json"), tree)
        result[key + "_state"] = [
            {"id": instance, "step": step["step"], "status": step["status"], "reason": step.get("reason")}
            for instance, view in tree.items() for step in view["runtime"]["steps"]
            if step["status"] not in ("queued", "completed")
        ]
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("start", "resume", "status"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--web-asset", type=Path)
    parser.add_argument("--repository")
    parser.add_argument("--branch")
    args = parser.parse_args()
    if args.action == "start":
        start(args)
    elif args.action == "resume":
        output = args.output.resolve()
        context, client = connection(output)
        trigger(output, context, client)
    else:
        status(args.output.resolve())
