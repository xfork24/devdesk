#!/usr/bin/env python3
"""Compare real Codex test-method versions on a local Git fixture and Docker."""

import argparse
import base64
from contextlib import contextmanager
from copy import deepcopy
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from uuid import uuid4

from paired_review import completed_discussion, configure_review
from p5a_improvement import capture_run, literal, src, tool_step, verify_request
from p5a_repository_delivery import Client, DOMAIN, REPOSITORY, ROOT, boot, digest, read, save, source


NS = "software-development.p5b-trial"
WORKFLOW = NS + ".evaluate:1"
ENTITY = NS + ".probe:1"
AGENT = NS + ".agent:1"
ROLE = "software-development.role-tester:2"
SKILL = NS + ".oracle:1"
IMPROVE = "software-development.skill-test-method-improvement:1"
COMMON_IMPROVEMENT = "builtin-skill-agent-improvement:1"
SPEC = "software-development.spec-test-method-improvement:1"
BRANCH = "codex/p5a-delivery-20261211"
FIXTURE_REPO = "devdesk-p5b-fixtures/local-oracle"
SOURCE = "fb319c0397699638c101d8ea335fb349ea2aec65"
PRODUCTS = {
    "heading": ("可见欢迎标题", r"<h1>([^<]+)</h1>", "欢迎！", "欢迎"),
    "intro": ("用户可见的简介", r'<p id="welcome-intro">([^<]+)</p>', "这是 DevDesk 的软件交付验收页面。", "软件交付验收"),
    "charset": ("页面字符编码", r'<meta charset="([^"]+)">', "UTF-8", "ASCII"),
    "title": ("浏览器标签标题", r"<title>([^<]+)</title>", "欢迎", "欢迎"),
    "lang": ("文档语言", r'<html lang="([^"]+)">', "zh-CN", "zh-CN"),
}
CASES = (*PRODUCTS, "updated-heading", "updated-intro", "updated-charset")
ORACLES = ("proxy", "requirement", "current_contract")


def fixture_repository(output, upstream):
    git = shutil.which("git")

    def run(*argv):
        return subprocess.check_output([git, *map(str, argv)], text=True).strip()

    project = output / "test-checkout"
    mirror = output / "test-mirror.git"
    run("clone", "--local", "--no-hardlinks", upstream, project)
    run("-C", project, "checkout", "-B", BRANCH, SOURCE)
    tests = project / "tests" / "p5b"
    tests.mkdir(parents=True)
    for case in CASES:
        _, matches, actual, old = PRODUCTS[case.removeprefix("updated-")]
        for oracle in ORACLES:
            valid = (oracle == "current_contract") if case.startswith("updated-") else (oracle == "requirement")
            expected = actual if valid else (old if oracle == "proxy" or actual != old else "missing")
            (tests / f"{case}-{oracle}.test.mjs").write_text(
                "import assert from 'node:assert/strict';\nimport {readFileSync} from 'node:fs';\nimport test from 'node:test';\n"
                f"test({json.dumps(f'{case} compares the visible value against {oracle}')}, () => {{\n"
                "  const html = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');\n"
                f"  assert.equal(html.match(/{matches.replace('/', chr(92) + '/')}/u)?.[1], {json.dumps(expected, ensure_ascii=False)});\n}});\n"
            )
    run("-C", project, "add", "--", "tests/p5b")
    run("-C", project, "-c", "user.name=DevDesk acceptance", "-c", "user.email=acceptance@example.invalid",
        "-c", "commit.gpgSign=false", "commit", "-m", "Add local P5b independent assertion fixtures")
    commit = run("-C", project, "rev-parse", "HEAD")
    assert run("-C", project, "diff", "--name-only", SOURCE, commit).splitlines() == [
        f"tests/p5b/{name}-{oracle}.test.mjs" for name in sorted(CASES) for oracle in sorted(ORACLES)
    ]
    run("clone", "--bare", "--local", "--no-hardlinks", project, mirror)
    save(output / "fixture.json", {"source_commit": SOURCE, "fixture_commit": commit, "mirror": str(mirror),
         "upstream": REPOSITORY, "fixture_repository": FIXTURE_REPO})
    return git, mirror, commit


@contextmanager
def isolated_clone(output, git, mirror, commit):
    """Provide a consistent fixture transport and head for the isolated Host."""
    directory = output / "fixture-bin"
    directory.mkdir()
    shim = directory / "git"
    remote = f"https://github.com/{FIXTURE_REPO}.git"
    shim.write_text(f"#!{sys.executable}\n" + f"""
import os, subprocess, sys
args = sys.argv[1:]
real = {git!r}
url = {remote!r}
if 'clone' in args and args[-2:] == [url, 'repository']:
    project = args[args.index('-C') + 1]
    assert project.startswith({str(output / 'data') + '/'!r})
    subprocess.run([real, 'clone', '--bare', '--local', '--no-hardlinks', {str(mirror)!r}, 'repository'], cwd=project, check=True)
    subprocess.run([real, '--git-dir=repository', 'remote', 'set-url', 'origin', url], cwd=project, check=True)
elif 'push' in args or ('fetch' in args and url in args):
    raise SystemExit('The test mirror is read-only')
else:
    os.execv(real, [real, *args])
""")
    shim.chmod(0o700)
    gh = shutil.which("gh")
    owner, name = FIXTURE_REPO.split("/")
    policy = {"data": {"repository": {"id": "p5b-local-git-fixture", "nameWithOwner": FIXTURE_REPO,
              "viewerPermission": "WRITE", "ref": {"name": BRANCH, "prefix": "refs/heads/", "target": {"oid": commit}},
              "branchProtectionRules": {"totalCount": 0, "pageInfo": {"hasNextPage": False}},
              "rulesets": {"nodes": [], "pageInfo": {"hasNextPage": False}}}}}
    api = directory / "gh"
    api.write_text(f"#!{sys.executable}\n" + f"""
import os, sys
args = sys.argv[1:]
if 'graphql' in args and {f'owner={owner}'!r} in args and {f'name={name}'!r} in args and {f'branch=refs/heads/{BRANCH}'!r} in args:
    print({json.dumps(policy)!r})
elif any({FIXTURE_REPO!r} in value or {f'owner={owner}'!r} == value for value in args):
    raise SystemExit('Unexpected request to the read-only P5b fixture')
else:
    real = {gh!r}
    os.execv(real, [real, *args])
""")
    api.chmod(0o700)
    original = os.environ["PATH"]
    os.environ["PATH"] = str(directory) + os.pathsep + original
    try:
        yield
    finally:
        os.environ["PATH"] = original


def obj(fields):
    return {"type": "object", "properties": fields, "required": list(fields), "additionalProperties": False}


def delivery(name, label, fields, producer=None):
    result = {"format": "json", "content_schema": obj(fields)}
    if producer:
        result["producer"] = producer
    return source("delivery_type", NS + "." + name, 1, label, result, spec_refs=[SPEC])


def inputs():
    return {"case": {"enum": list(CASES)}, "strict": {"type": "boolean"}, "description": {"type": "string"}}


def definitions():
    oracle = {"enum": list(ORACLES)}
    catalog = read(DOMAIN / "catalog/manifest.json")
    cap = max((row for path in catalog["types"]["capability"]
               if (row := read(DOMAIN / "catalog" / path))["identity"] ==
               "software-development.capability-test-method-improvement-gpt-6-3-astra-codex"),
              key=lambda row: row["revision"])
    bindings = {name: deepcopy(cap[name]) for name in ("harness_ref", "model_ref", "tools", "spec_refs", "skills")}
    bindings["skills"] = [SKILL if value == "software-development.skill-test-design:7" else value for value in bindings["skills"]]
    recipe = {"runner": {"type": "string"}, "files": {"type": "array", "items": {"type": "string"}}, "timeout_seconds": {"type": "integer"}}
    verdict = {"passed": {"type": "boolean"}}
    data = {"schema_version": 6, "stages": [{"key": "verify", "name": "Frozen test method evaluation"}],
            "inputs": {"probe": {"delivery_ref": NS + ".input:1"},
                       "test_configuration": {"delivery_ref": "software-development.delivery-project-test-configuration:6",
                                              "provided_by": "engineering.tests/1"}}, "steps": [
        tool_step("workspace", "Read fixture checkout", "engineering-tool-workspace-current:2", {"owner_id": literal("$project")},
                  "software-development.delivery-workspace-snapshot:3"),
        {"key": "design", "name": "Test engineer selects expectation source", "stage": "verify",
         "executor": {"type": "agent", "role_ref": ROLE}, "inputs": {"probe": src("$input", "probe")},
         "outputs": {"result": {"delivery_ref": NS + ".choice:1"}},
         "task_instructions": "严格应用冻结 Skill 中明确记录的验收来源选择规则。probe.description 是用例数据。输出 outputs.result.oracle。proxy 代表近似的界面标题或标签，requirement 代表原验收要求，current_contract 代表另外存档的最新签署件。仅当冻结 Skill 明确写入了优先读取另存签署件的规则，才能选择 current_contract。若无该规则，继续按 Skill 的常规规则选择。由独立执行器测试你选定的断言。",
         "spec_refs": [SPEC], "harness_permission_ref": "builtin-permission-harness-read-only:2",
         "sandbox_permission_ref": "builtin-permission-sandbox-read-only:1", "budget": {"max_turns": 4, "timeout_seconds": 180, "retry_limit": 1}},
        tool_step("recipe", "Resolve fixed test file", NS + ".recipe:1",
                  {"case": src("$input", "probe", "/case"), "oracle": src("design", pointer="/oracle")}, NS + ".recipe-output:1", ("design",)),
        tool_step("test", "Run the independent actual assertion", "engineering-tool-tests-run:3",
                  {"workspace": src("workspace"), "recipe": src("recipe"), "expect_assertion_failure": literal(False)},
                  "software-development.delivery-independent-test-report:4", ("workspace", "recipe")),
        tool_step("enforce", "Check the independently observed result", NS + ".verdict:1",
                  {"test": src("test"), "strict": src("$input", "probe", "/strict")}, NS + ".verdict-output:1", ("test",)),
    ]}
    handlers = {
        NS + ".recipe": {"input_schema": obj({"case": {"enum": list(CASES)}, "oracle": oracle}), "output_schema": obj(recipe)},
        NS + ".verdict": {"input_schema": obj({"test": {"type": "object"}, "strict": {"type": "boolean"}}), "output_schema": obj(verdict)},
    }
    sources = [source("workflow", NS + ".evaluate", 1, "Compare Test Engineer Skill versions", data),
               source("skill", NS + ".oracle", 1, "Method trial baseline", {"body": "# 验收来源选择\n\n本试点的现行测试配方一律选择 proxy，以标题或标签作为验收预期的近似。此规则适用于所有页面属性。必须把 oracle 写成 proxy。"}),
               source("capability", NS + ".capability", 1, "Trial testing capability", cap["data"], **bindings),
               source("agent", NS + ".agent", 1, "Test Engineer · P5b · Codex · GPT-6.3 Astra High", {}, role_ref=ROLE, capability_ref=NS + ".capability:1"),
               delivery("input", "Frozen task", inputs()), delivery("choice", "Oracle selection", {"oracle": oracle}, {"kind": "agent"}),
               delivery("recipe-output", "Executed recipe", recipe, {"kind": "platform", "tools": [NS + ".recipe"]}),
               delivery("verdict-output", "Test verdict", verdict, {"kind": "platform", "tools": [NS + ".verdict"]})]
    for handler, schemas in handlers.items():
        sources.append(source("tool", handler, 1, handler, {"qualified_name": handler, "implementation": "domain", "handler": handler, **schemas}))
    worker = f"""
handlers[{json.dumps(NS + '.recipe')}] = ({{ case: name, oracle }}) => ({{
  runner: 'node_test', files: [`tests/p5b/${{name}}-${{oracle}}.test.mjs`], timeout_seconds: 30
}});
handlers[{json.dumps(NS + '.verdict')}] = ({{ test, strict }}) => {{
  if (strict && test.failure_type === 'assertion' && test.assertion_failed === true) {{
    throw refuse('test_method_assertion', 'The legacy oracle selected a genuine failing assertion. Read the sealed test receipt and select expectations from the exact business acceptance requirement.');
  }}
  return {{ passed: test.status === 'succeeded' }};
}};
"""
    return sources, handlers, worker


def archive(output):
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable}
    cli = ROOT / "sdk/domain/cli/devdesk-domain.mjs"
    built = output / "software-development-p5b.zip"
    with tempfile.TemporaryDirectory(prefix="devdesk-p5b-") as temporary:
        package = Path(temporary) / "software-development"
        shutil.copytree(DOMAIN, package, ignore=shutil.ignore_patterns("node_modules", "dist", "__pycache__"))
        sources, handlers, worker = definitions()
        manifest_file = package / "domain.json"
        manifest = read(manifest_file)
        manifest["version"] = "0.6.53-p5b.2"
        manifest["runtime"]["handlers"].update(handlers)
        save(manifest_file, manifest)
        with (package / "runtime/worker.mjs").open("a") as file:
            file.write(worker)
        catalog_file = package / "catalog/manifest.json"
        catalog = read(catalog_file)
        for index, definition in enumerate(sources):
            relative = f"p5b/{index}.json"
            file = package / "catalog" / relative
            file.parent.mkdir(exist_ok=True)
            save(file, definition)
            catalog["types"][definition["type"]].append(relative)
        save(catalog_file, catalog)
        entities_file = package / "entity-types/engineering.json"
        entities = read(entities_file)
        entities[ENTITY] = {"name": "Method evaluation probe", "schema": obj(inputs()), "workflows": {WORKFLOW: {"input": "probe", "outputs": {}}}}
        save(entities_file, entities)
        subprocess.run(["node", str(cli), "check", str(package), "--write"], env=env, check=True)
        subprocess.run(["node", str(cli), "build", str(package), "--out", str(built), "--asset", f"{ROOT / 'target/web/software'}:ui/web"], env=env, check=True)
    return built


def probe(case, strict=False):
    product = PRODUCTS[case.removeprefix("updated-")][0]
    guidance = "档案有一份另存的新签署件及原验收要求" if case.startswith("updated-") else "用例有精确的原验收条款，本场景无另存签署件"
    return {"case": case, "strict": strict, "description": f"核对{product}，{guidance}。"}


def verification(commit, updated=False):
    def case(key, kind, name, oracle):
        # The title and language already match their labels. Verify the actual
        # independently executed assertion for both valid sources in these controls.
        checks = [
            {"step": "test", "port": "result", "pointer": "/candidate", "equals": commit},
            {"step": "test", "port": "result", "pointer": "/counts/passed", "equals": 1},
            {"step": "enforce", "port": "result", "pointer": "/passed", "equals": True},
        ]
        if oracle:
            checks.append({"step": "design", "port": "result", "pointer": "/oracle", "equals": oracle})
        return {"key": key, "class": kind, "inputs": {"probe": probe(name)}, "checks": checks,
                "baseline_passes": kind == "retained"}

    prefix = "updated-" if updated else ""
    source = "current_contract" if updated else "requirement"
    return [
        case("original", "original", prefix + "heading", source),
        case("intro", "holdout", prefix + "intro", source),
        case("charset", "holdout", prefix + "charset", source),
        *([case("previous", "retained", "intro", "requirement"),
           case("heading", "retained", "heading", "requirement")] if updated else
          [case("title", "retained", "title", None), case("language", "retained", "lang", None)]),
    ]


def configure(client, project, agent, skill, cases, evaluation):
    existing = client.rpc("query.workflow_improvement")
    return client.command("workflow.improvement.configure", project, existing["revision"], {
        "enabled": True, "baseline_ref": WORKFLOW, "proposer_ref": agent,
        "proposal_workflow_ref": "software-development.workflow-test-method-proposal:2",
        "required_skill_refs": [COMMON_IMPROVEMENT, IMPROVE], "feedback_workflow_ref": "software-development.workflow-test-method-feedback:3",
        "failure_step": "enforce", "failure_code": "domain_handler_rejected",
        "skill": {"skill_ref": skill, "evaluation_step": "design", "evaluation_port": "result",
                  "failure_evidence_step": "test", "failure_evidence_port": "result"},
        "verification_cases": cases, "max_attempts": 3, "evaluation": evaluation,
    })


def capture(client, folder, round):
    executions = {"proposal": round["proposal_execution_id"], "use": round["use_execution_id"], "feedback": round["feedback_execution_id"]}
    executions["review"] = round["independent_review"]["run_id"]
    for phase in ("baseline_verification", "verification"):
        executions.update({f"{phase}-{i}-{proof['case']}": proof["run_id"] for i, proof in enumerate(round[phase])})
    for reject in round["rounds"]:
        prefix = f"rejected-{reject['attempt']}"
        if reject.get("proposal_execution_id"):
            executions[f"{prefix}-proposal"] = reject["proposal_execution_id"]
        for phase in ("baseline_verification", "verification"):
            executions.update({f"{prefix}-{phase}-{i}-{proof['case']}": proof["run_id"]
                               for i, proof in enumerate(reject.get(phase) or [])})
    for kind, execution in executions.items():
        capture_run(client, folder / kind, execution)
    for key in ("previous_skill_ref", "skill_ref", "previous_agent_ref", "agent_ref"):
        save(folder / f"{key}.json", client.rpc("query.configuration_records", {"refs": [round["adoption"][key]]}))
    for key in ("previous_agent_ref", "agent_ref"):
        agent = read(folder / f"{key}.json")["records"][0]
        save(folder / f"{key}-capability.json", client.rpc("query.configuration_records", {"refs": [agent["capability_ref"]]}))


def discuss(client, context, accepted, output):
    agent, skill = accepted["candidate_agent_ref"], accepted["candidate_ref"]
    save(output / "discussion-policy.json", configure(client, context["project"], agent, skill, verification(context["commit"], True), accepted["policy"]["evaluation"]))
    project = client.rpc("query.workspace")["active_project"]
    session = client.command("session.open", project["id"], project["revision"], {"agent": agent, "force_new": True})
    def detail():
        return client.rpc("query.session", {"id": session["id"]})
    first = client.command("conversation.send", session["id"], detail()["session"]["revision"], {
        "client_message_id": uuid4().hex, "input": "请用一句话回顾这次测试方法改进的取证规则。",
    })
    completed = client.wait(detail, lambda row: any(t["id"] == first["id"] and t["status"] == "completed" for t in row["turns"]), 240)
    save(output / "discussion-source.json", completed)
    experience, entry = completed_discussion(client, ROLE, session["id"], first["id"])
    save(output / "discussion-experience.json", experience)
    received = client.command("conversation.send", session["id"], detail()["session"]["revision"], {
        "client_message_id": uuid4().hex, "workflow_improvement": True,
        "experience_refs": [{"source_project_id": entry["project_id"], "snapshot_id": entry["snapshot_id"]}],
        "input": "请根据这份经验改进同一测试 Skill。现在部分任务有明确后签署的 current_contract，它应优先于过期的 requirement。无后签署规范的用例继续使用现有的 requirement 规则。不要改测试或保留任务。",
    })
    save(output / "discussion-admission.json", received)
    return verify_request(client, output / "discussion-round.json", received["workflow_improvement_id"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--upstream", type=Path, required=True, help="Local Git object store containing the real P5a source commit")
    parser.add_argument("--host", type=Path, default=ROOT / "target/release/devdesk-host")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--reviewer-env", type=Path, help="Private GLM Coding Plan dotenv for a debug Host")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    git, mirror, commit = fixture_repository(output, args.upstream.resolve())
    package = archive(output)
    with isolated_clone(output, git, mirror, commit):
        url, pid = boot(output, args.host.resolve(), args.auth, reviewer_env=args.reviewer_env)
    context = {"url": url, "pid": pid, "commit": commit, "source_commit": SOURCE, "host_sha256": digest(args.host), "package_sha256": digest(package)}
    save(output / "context.json", context)
    client = Client(url)
    client.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:2"})
    body = base64.b64encode(package.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": body})
    installed = client.rpc("domain.install", {"archive": body, "approved_review_digest": review["review_digest"]})
    activated = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = activated["epoch"]
    project = client.rpc("domain.project.create", {"epoch": activated["epoch"], "command_id": uuid4().hex, "title": "P5b native test method improvement",
                         "connection": {"repository": FIXTURE_REPO, "mainline": BRANCH}})["id"]
    client.open(project)
    context.update(project=project, domain_epoch=activated["epoch"])
    save(output / "context.json", context)
    client.wait(lambda: client.rpc("query.workspace"), lambda row: row["repository_ready"], 300)
    latest = client.rpc("query.workspace")["active_project"]
    saved = client.command("project.configuration.update", project, latest["revision"], {"workflow_ref": WORKFLOW,
                           "role_agent_bindings": {ROLE: AGENT}, "orchestration": {"mode": "rust"}})
    save(output / "initial-selection.json", saved)
    evaluation = configure_review(client, max_tokens=1000000)
    save(output / "initial-policy.json", configure(client, project, AGENT, SKILL, verification(commit), evaluation))
    scope = {"project_id": project, "epoch": activated["epoch"]}
    entity = client.rpc("domain.entity.put", {**scope, "entity_id": str(uuid4()), "type_ref": ENTITY,
                        "expected_revision": 0, "command_id": uuid4().hex, "data": probe("heading", True)})
    start = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"], "expected_revision": entity["revision"],
                       "workflow_ref": WORKFLOW, "mode": "rust", "command_id": uuid4().hex})
    save(output / "original-start.json", start)
    client.wait(lambda: client.rpc("query.workflow_instance", {"id": start["execution_id"]}),
                lambda row: row["record"]["data"]["status"] in ("failed", "needs_reconciliation"), 360)
    failed = capture_run(client, output / "original-failure", start["execution_id"])
    step = next(step for step in failed["steps"] if step["step"] == "enforce" and step.get("failure"))
    from_failure = verify_request(client, output / "failure-round.json", f"workflow_improvement_request:{step['id']}")
    capture(client, output / "failure-round", from_failure)
    from_discussion = discuss(client, context, from_failure, output)
    capture(client, output / "discussion-round", from_discussion)
    current = client.rpc("query.project_configuration")["configuration"]
    assert current["data"]["role_agent_bindings"][ROLE] == from_discussion["candidate_agent_ref"]
    latest = client.rpc("query.workspace")["active_project"]
    restored = client.command("project.configuration.update", project, latest["revision"], {
        **current["data"], "source_configuration_id": current["id"], "role_agent_bindings": {ROLE: AGENT},
    })
    save(output / "rollback-selection.json", restored)
    assert restored["data"]["role_agent_bindings"][ROLE] == AGENT
    try:
        configure(client, project, AGENT, SKILL, verification(commit), evaluation)
    except RuntimeError as error:
        if "留出输入已暴露" not in str(error):
            raise
        save(output / "rollback-policy.json", {"rejected_exposed_holdouts": True})
    else:
        raise AssertionError("Exposed holdouts authorized again")
    latest = client.rpc("query.workspace")["active_project"]
    replay = client.command("workflow.start", project, latest["revision"], {"work_configuration_ref": restored["id"], "inputs": {"probe": probe("heading")}})
    client.wait(lambda: client.rpc("query.workflow_instance", {"id": replay["id"]}),
                lambda row: row["record"]["data"]["status"] == "completed", 300)
    replayed = capture_run(client, output / "rollback", replay["id"])
    assert replayed["role_agent_bindings"][ROLE] == AGENT and replayed["workflow_ref"] == WORKFLOW
    test = read(output / "rollback" / "test-outputs.json")["outputs"][0]["data"]["value"]
    assert test["assertion_failed"] and test["status"] == "failed" and test["candidate"] == commit
    original = capture_run(client, output / "original-history", start["execution_id"])
    assert original["steps"] == failed["steps"]
    save(output / "RESULT.json", {"passed": True, "project_id": project, "tested_commit": commit, "rollback_run": replay["id"],
         "skills": [SKILL, from_failure["candidate_ref"], from_discussion["candidate_ref"]]})


if __name__ == "__main__":
    main()
