#!/usr/bin/env python3
"""Open an isolated DevDesk domain-analysis interview using the published SDK."""

import argparse
import base64
import os
from pathlib import Path
import subprocess
import sys
from uuid import uuid4

from p5a_repository_delivery import Client, digest, read, save, source
from p5c_feedback_closure import launch, shutdown


NS = "p4-domain-intake"
ROLE = f"{NS}.role-analyst:1"
CAPABILITY = f"{NS}.capability-analyst:1"
AGENT = f"{NS}.agent-analyst:1"
HARNESS = "builtin-harness-codex-managed:2"
MODEL = "builtin-model-gpt-6-2-sol-high:1"
INSTRUCTIONS = (
    "你是领域分析师。用业务人员能核对的语言澄清对象与关系、角色权限、正常流程和例外、交付和人工门禁。"
    "分开列出已确认的事实和未决问题。引用业务输入中的依据，禁止自行假定业务规则或把示例当作已批准规则。"
    "首次访谈先提出必要的具体问题，业务方确认规则后才能生成供工程组校验的领域模型。"
    "用例应明确正常成功和错误输入被拒绝的条件。业务人员不需要编写 DSL。"
)


def package(output, sdk):
    model = output / "analyst-scaffold-model.json"
    save(model, {
        "schema_version": 1,
        "domain": {"id": NS, "version": "0.1.0", "revision": 1, "name": "P4 Domain Analyst Intake"},
        "roles": {}, "deliveries": {}, "bindings": {},
    })
    folder = output / "authoring-package"
    archive = output / "authoring-package.zip"
    cli = sdk / "cli/devdesk-domain.mjs"
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable, "DEVDESK_SDK": str(sdk)}
    subprocess.run(["node", str(cli), "compile-model", str(model), "--out", str(folder)], env=env, check=True)
    manifest_path = folder / "catalog/manifest.json"
    manifest = read(manifest_path)
    definitions = [
        source("role", ROLE.removesuffix(":1"), 1, "领域分析师", {"instructions": INSTRUCTIONS}),
        source("capability", CAPABILITY.removesuffix(":1"), 1, "业务访谈与建模",
               {}, harness_ref=HARNESS, model_ref=MODEL, skills=[], tools=["builtin-tool-codex-native:2"],
               spec_refs=[], role_refs=[ROLE]),
        source("agent", AGENT.removesuffix(":1"), 1, "领域分析师 · P4", {},
               role_ref=ROLE, capability_ref=CAPABILITY),
    ]
    for definition in definitions:
        kind = definition["type"]
        relative = f"analyst/{kind}.json"
        target = folder / "catalog" / relative
        target.parent.mkdir(exist_ok=True)
        save(target, definition)
        manifest["types"].setdefault(kind, []).append(relative)
    save(manifest_path, manifest)
    subprocess.run(["node", str(cli), "check", str(folder), "--write"], env=env, check=True)
    subprocess.run(["node", str(cli), "build", str(folder), "--out", str(archive)], env=env, check=True)
    return archive


def open_interview(client, archive):
    client.rpc("runtime.prepare_harness", {"id": HARNESS})
    body = base64.b64encode(archive.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": body})
    installed = client.rpc("domain.install", {"archive": body, "approved_review_digest": review["review_digest"]})
    activated = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = activated["epoch"]
    project = client.rpc("domain.project.create", {"epoch": client.domain_epoch, "command_id": uuid4().hex,
                                                   "title": "P4 isolated domain interview"})["id"]
    client.open(project)
    owner = client.rpc("query.workspace")["active_project"]
    return client.command("session.open", project, owner["revision"], {"agent": AGENT, "force_new": True})["id"]


def interview(client, out, session, brief):
    snapshot = lambda: client.rpc("query.session", {"id": session})
    envelope = {"client_message_id": uuid4().hex, "input": brief.read_text()}
    save(out / "interview-input.json", envelope)
    admission = client.command("conversation.send", session, snapshot()["session"]["revision"], envelope)
    save(out / "interview-admission.json", admission)
    terminal = {"completed", "failed", "cancelled", "needs_reconciliation"}
    result = client.wait(snapshot, lambda row: any(turn["id"] == admission["id"] and turn["status"] in terminal
                                                    for turn in row["turns"]), 240)
    save(out / "interview-session.json", result)
    assert any(row["id"] == admission["id"] and row["status"] == "completed" for row in result["turns"])
    settings = result["current_runtime_binding"]["agent_configuration"]
    assert (settings["agent_revision_id"], settings["harness_revision_id"], settings["model_revision_id"]) == (
        AGENT, HARNESS, MODEL,
    )
    replies = [event["content"] for event in result["events"]
               if event["turn_id"] == admission["id"] and event["kind"] == "assistant"]
    assert replies
    save(out / "interview-replies.json", replies)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("host", "output", "brief"):
        parser.add_argument(f"--{name}", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--sdk", type=Path, help="Start an isolated interview using this packaged SDK")
    mode.add_argument("--resume", type=Path, help="Resume the Agent session from its initial output directory")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    args = parser.parse_args()
    out = args.output.resolve()
    host = args.host.resolve()
    out.mkdir(parents=True, exist_ok=False)
    if args.resume:
        initial = args.resume.resolve()
        previous = read(initial / "interview-session.json")["session"]
        context = read(initial / "build-context.json")
        assert context["host_sha256"] == digest(host)
        save(out / "resume-context.json", {"session": previous["id"], "project": previous["project_id"],
                                          "initial_session_sha256": digest(initial / "interview-session.json")})
        child, url = launch(out, host, args.auth, dataset=initial / "data")
    else:
        archive = package(out, args.sdk.resolve())
        save(out / "build-context.json", {"host_sha256": digest(host), "package_sha256": digest(archive)})
        child, url = launch(out, host, args.auth)
    try:
        client = Client(url)
        if args.resume:
            client.domain_epoch = client.rpc("query.domain.active")["epoch"]
            client.open(previous["project_id"])
            session = previous["id"]
        else:
            session = open_interview(client, archive)
        interview(client, out, session, args.brief)
    finally:
        shutdown(child)


if __name__ == "__main__":
    main()
