"""Prepare and observe P5a on the designated GitHub repository using real DevDesk contracts."""

import argparse
import base64
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from copy import deepcopy
from pathlib import Path
from urllib.parse import quote
from urllib.request import Request, urlopen
from uuid import uuid4

from client import Client
from engineering_evidence import verify_git_file
from export_evidence import evidence_roots
from verify_project_regression import check_merge, check_test, read_output
from workflow_observer import (
    check_human_request,
    observe_human_request,
    read_workflow_tree,
)

ROOT = Path(__file__).resolve().parents[2]
DOMAIN = ROOT / "plugins/software-development"
REPOSITORY = "xfork24/devdesk-project-2"
WORKFLOW = "software-development.p5a-repository-delivery"
STANDARD = "software-development.p5a-repository-standard"
FACTORY = json.loads((DOMAIN / "catalog/defaults.json").read_text())
TASK_WORKFLOW = FACTORY["task_workflow_ref"]
FEATURE_WORKFLOW = FACTORY["workflow_ref"]
FEATURE_FILE = next(DOMAIN / "catalog" / path
                    for path in json.loads((DOMAIN / "catalog/manifest.json").read_text())["types"]["workflow"]
                    if (source := json.loads((DOMAIN / "catalog" / path).read_text()))
                    and f"{source['identity']}:{source['revision']}" == FEATURE_WORKFLOW)


def read(path):
    return json.loads(path.read_text())


def save(path, data):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n")
    temporary.replace(path)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source(kind, identity, version, name, data, **fields):
    return {"type": kind, "identity": identity, "revision": version,
            "name": name, "scope": "global", "data": data, **fields}


def build(output):
    # Both revisions exercise the production Feature graph and all its gates.
    feature = read(FEATURE_FILE)["data"]
    records = []
    for version in (1, 2):
        document = deepcopy(feature)
        operations = {op["key"]: op for step in document["steps"]
                      for op in step["executor"].get("operations", [step])}
        test = operations["merge_regression"]
        if version == 1:
            # The prior source checkout is not the candidate. The existing merge gate stays in force.
            source_test = operations["regression"]
            test["executor"]["arguments"] = deepcopy(source_test["executor"]["arguments"])
            test["name"] = "Re-use the source revision for the final regression test"
        else:
            test["completion"]["rules"].append({
                "op": "same",
                "left": {"step": "merge_regression", "port": "result", "pointer": "/candidate"},
                "right": {"step": "publication", "port": "result", "pointer": "/revision"},
            })
        record = source("workflow", WORKFLOW, version, "P5a repository delivery", document)
        records.append(record)
        entry = f"{WORKFLOW}:{version}"
        records.append(source("standard", STANDARD, version, "P5a repository delivery standard",
                              {"schema_version": 4}, root_workflow_refs=[entry, TASK_WORKFLOW],
                              default_workflow_ref=entry))
        save(output / f"repository-workflow-v{version}.json", record)

    archive = output / "software-development-p5a-repository.zip"
    cli = ROOT / "sdk/domain/cli/devdesk-domain.mjs"
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable}
    with tempfile.TemporaryDirectory(prefix="devdesk-p5a-package-") as temporary:
        package = Path(temporary) / "software-development"
        shutil.copytree(DOMAIN, package, ignore=shutil.ignore_patterns("node_modules", "dist", "__pycache__"))
        domain_path = package / "domain.json"
        domain = read(domain_path)
        domain["version"] = "0.6.51-p5a-repository.1"
        save(domain_path, domain)
        catalog_path = package / "catalog/manifest.json"
        catalog = read(catalog_path)
        for record in records:
            relative = f"extra/{record['identity']}-v{record['revision']}.json"
            output_file = package / "catalog" / relative
            output_file.parent.mkdir(exist_ok=True)
            save(output_file, record)
            catalog["types"][record["type"]].append(relative)
        save(catalog_path, catalog)
        entities_path = package / "entity-types/engineering.json"
        entities = read(entities_path)
        launches = entities["software-development.feature:1"]["workflows"]
        binding = launches[FEATURE_WORKFLOW]
        launches.update({f"{WORKFLOW}:{version}": binding for version in (1, 2)})
        save(entities_path, entities)
        subprocess.run(["node", str(cli), "check", str(package), "--write"], env=env, check=True)
        subprocess.run(["node", str(cli), "build", str(package), "--out", str(archive),
                        "--asset", f"{ROOT / 'target/web/software'}:ui/web"], env=env, check=True)
    return archive


def github_token():
    explicit = os.environ.get("DEVDESK_LIVE_GITHUB_TOKEN")
    if explicit:
        return explicit
    credential = subprocess.run(
        ["git", "credential", "fill"], input="protocol=https\nhost=github.com\n\n",
        text=True, capture_output=True, check=True,
        env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
    )
    return dict(line.split("=", 1) for line in credential.stdout.splitlines())["password"]


def boot(output, binary, auth, *, reviewer_env=None):
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("GH_", "GITHUB_", "DEVDESK_"))
           and not key.endswith(("_TOKEN", "_API_KEY"))}
    env.update(GH_TOKEN=github_token(), GH_PROMPT_DISABLED="1", DEVDESK_GITHUB_LOCAL_AUTH="environment")
    if reviewer_env:
        env["DEVDESK_ENV_FILE"] = str(reviewer_env.resolve(strict=True))
    dataset = output / "data"
    log = output / "host.log"
    with log.open("w") as stream:
        child = subprocess.Popen(
            [str(binary), "--data", str(dataset), "--web-dir", str(ROOT / "web/dist/core"),
             "--host", "127.0.0.1", "--port", "0"], cwd=output, env=env,
            stdout=stream, stderr=stream, start_new_session=True,
        )
    deadline = time.monotonic() + 30
    while child.poll() is None and time.monotonic() < deadline:
        address = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
        if address:
            private = dataset / "core/credentials/codex/auth.json"
            private.touch(mode=0o600, exist_ok=False)
            shutil.copyfile(auth, private)
            return address.group(), child.pid
        time.sleep(.1)
    if child.poll() is None:
        child.terminate()
    raise RuntimeError(f"Host did not start; see {log}")


def initialize(args):
    archive = build(args.output)
    context_path = args.output / "repository.json"
    if context_path.exists():
        context = read(context_path)
        assert context["branch"] == args.branch and context["host_sha256"] == digest(args.host)
        client = Client(context["url"])
    else:
        url, pid = boot(args.output, args.host, args.codex_auth_source)
        context = {"url": url, "pid": pid, "repository": REPOSITORY, "branch": args.branch,
                   "host_sha256": digest(args.host)}
        save(context_path, context)
        client = Client(url)
        client.rpc("runtime.prepare_harness", {"id": "builtin-harness-codex-managed:2"})
    context["domain_digest"] = digest(archive)
    installed = client.rpc("domain.install", {"archive": base64.b64encode(archive.read_bytes()).decode()})
    assert installed["digest"] == context["domain_digest"]
    package = client.rpc("domain.activate", {"digest": installed["digest"], "epoch":
                         client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = package["epoch"]
    project = client.rpc("domain.project.create", {
        "epoch": package["epoch"], "command_id": uuid4().hex, "title": "P5a GitHub delivery",
        "connection": {"repository": REPOSITORY, "mainline": args.branch},
        "reuse_connection": "project" in context,
    })
    assert context.get("project", project["id"]) == project["id"]
    client.open(project["id"])
    client.wait(lambda: client.rpc("query.workspace"), lambda view: view["repository_ready"], 300)
    context.update(project=project["id"], domain_epoch=package["epoch"])
    save(args.output / "repository.json", context)
    save(args.output / "test-discovery.json", client.rpc("query.project_test_configuration"))


def open_project(output):
    context = read(output / "repository.json")
    return context, Client(context["url"], project=context["project"], domain_epoch=context["domain_epoch"])


def start(args):
    context, client = open_project(args.output)
    current = client.rpc("query.workspace")["active_project"]
    defaults = read(DOMAIN / "catalog/defaults.json")
    bindings = {**defaults["role_agent_bindings"],
                "software-development.role-architect:2": "software-development.agent-gpt-6-2-sol-architect:17",
                "software-development.role-product-project-manager:1":
                    "software-development.agent-product-project-manager-codex-gpt-6-2-sol-high:9"}
    saved = client.command("project.configuration.update", context["project"], current["revision"], {
        "standard_ref": f"{STANDARD}:{args.version}", "role_agent_bindings": bindings,
        "orchestration": {"mode": "agent-workflow"}, "harness_permission_ref": defaults["harness_permission_ref"],
        "sandbox_ref": defaults["sandbox_ref"], "sandbox_permission_ref": defaults["sandbox_permission_ref"],
    })
    assert saved["data"]["workflow_ref"] == f"{WORKFLOW}:{args.version}", saved["data"]["workflow_ref"]
    assert saved["data"]["test_configuration"]["regression"], "The real project must have a test recipe"
    phase = args.output / args.phase
    phase.mkdir(exist_ok=False)
    scope = {"project_id": context["project"], "epoch": context["domain_epoch"]}
    feature = client.rpc("domain.entity.put", {
        **scope, "entity_id": str(uuid4()), "type_ref": "software-development.feature:1",
        "command_id": uuid4().hex, "expected_revision": 0, "relations": {},
        "data": {"title": args.phase, "initial_requirement": args.requirement.read_text(),
                 "target_branch": context["branch"]},
    })
    selection = client.rpc("query.work_configuration", {"owner_id": feature["id"], "view": "start"})
    assert selection["configuration"]["id"] == saved["id"], selection
    receipt = client.rpc("domain.workflow.start", {
        **scope, "entity_id": feature["id"], "expected_revision": feature["revision"],
        "work_configuration_ref": saved["id"], "command_id": uuid4().hex,
    })
    run = {**context, "feature": feature["id"], "root": receipt["execution_id"], "mode": "agent-workflow",
           "github_repo": context["repository"], "mainline": context["branch"],
           "test_configuration": saved["data"]["test_configuration"],
           "workflow_ref": saved["data"]["workflow_ref"], "standard_ref": f"{STANDARD}:{args.version}"}
    save(phase / "context.json", run)
    save(phase / "start-receipt.json", receipt)
    save(phase / "adoption-receipt.json", saved)
    snapshot(args.output, args.phase)


def snapshot(output, phase_name):
    _, client = open_project(output)
    phase = output / phase_name
    run = read(phase / "context.json")
    tree = read_workflow_tree(client, run["root"])
    runtime = tree[run["root"]]["runtime"]
    assert runtime["workflow_ref"] == run["workflow_ref"]
    manager = client.rpc("query.orchestration", {"root_instance_id": run["root"]})
    save(phase / "latest-tree.json", tree)
    save(phase / "latest-manager.json", manager)
    sid = (manager.get("record") or {}).get("data", {}).get("session_id")
    if sid:
        save(phase / "latest-session.json", client.rpc("query.session", {"id": sid}))
    decisions = [item for item in manager["decisions"] if item["data"]["status"] == "pending"]
    manager_url = (f"{run['url']}/?tab=execution&detail=manager&project_id={run['project']}"
                   f"&feature_id={run['feature']}")
    for request in decisions:
        if not (phase / f"human-request-{request['id']}.json").exists():
            observe_human_request(phase, request, manager_url,
                                  lambda pending: check_human_request(client, tree, pending))
    print(json.dumps({"root": run["root"], "workflow": run["workflow_ref"], "status": runtime["status"],
                      "steps": [{"instance": identity, "step": step["step"], "status": step["status"],
                                 "reason": step.get("reason"), "outputs": step["outputs"]}
                                for identity, view in tree.items() for step in view["runtime"]["steps"]
                                if step["status"] != "queued"],
                      "decisions": decisions}, ensure_ascii=False))


def review_materials(args):
    phase = args.output / args.phase
    _, client = open_project(args.output)
    run = read(phase / "context.json")
    tree = read_workflow_tree(client, run["root"])
    view = client.rpc("query.orchestration", {"root_instance_id": run["root"]})
    request = next(row for row in view["decisions"] if row["id"] == args.request)
    check_human_request(client, tree, request)
    packet = request["data"]["request"]["interaction"]
    reviewed = phase / f"review-{request['id']}"
    reviewed.mkdir(exist_ok=True)
    for reference in packet["materials"] + packet["evidence"]:
        output_id = reference.get("output_id")
        if not output_id:
            continue
        output = client.rpc("workflow.outputs.read", {"id": reference["instance_id"],
                            "ids": [output_id], "max_bytes": 65536})["outputs"][0]
        assert output["id"] == output_id and "value" in output["data"], output_id
        save(reviewed / f"{output_id}.json", output)
    save(reviewed / "request.json", request)
    if args.action == "review":
        print(reviewed)
        return
    # Invoked only after the operator has reviewed these exact materials under delegated authority.
    receipt = client.command("workflow.decision.resolve", request["id"], request["revision"],
                             {"approved": not args.reject, "reason": args.reason})
    save(reviewed / "decision-receipt.json", receipt)
    print(json.dumps(receipt, ensure_ascii=False))


def history(args):
    _, client = open_project(args.output)
    records = {}
    for name in args.phases:
        phase = args.output / name
        context = read(phase / "context.json")
        tree = read_workflow_tree(client, context["root"])
        observed = {}
        for identity, view in tree.items():
            run = view["runtime"]
            assert run["status"] == "completed", (identity, run["status"])
            steps = []
            for step in run["steps"]:
                outputs = {}
                for port, output_id in step["outputs"].items():
                    output = client.rpc("workflow.outputs.read", {"id": identity, "ids": [output_id]})["outputs"][0]
                    outputs[port] = {"id": output_id, "material": output["input_ref"]}
                steps.append({"id": step["id"], "step": step["step"], "status": step["status"],
                              "input_digest": step["input_digest"], "outputs": outputs})
            observed[identity] = {"workflow_ref": run["workflow_ref"],
                                  "frozen_plan": run["active_plan_revision_id"], "steps": steps}
        records[name] = observed
    save(args.output / f"history-{args.label}.json", records)
    if args.label == "after":
        assert records == read(args.output / "history-before.json"), "Frozen history changed"


def browser_evidence(args):
    context, client = open_project(args.output)
    phase = args.output / args.phase
    run = read(phase / "context.json")
    _, project = evidence_roots(args.output / "data", context["project"])
    repository = project / "repository"
    report = phase / f"browser-{args.label}.json"
    script = ROOT / "tests/live/p5a_page_acceptance.mjs"
    command = [str(repository), args.revision, args.title, str(report)]
    subprocess.run(["node", str(script), *command], check=True)
    blob = subprocess.check_output(["git", "-C", str(repository), "rev-parse",
                                    f"{args.revision}:index.html"], text=True).strip()
    origin = {"arguments": command, "index_blob": blob, "exit_code": 0,
              "script_sha256": digest(script), "receipt_sha256": digest(report)}
    root = client.rpc("query.workflow_instance", {"id": run["root"], "view": "status"})
    proof = client.command("workflow.materials.import", run["root"], root["record"]["revision"], {
        "delivery_ref": "software-development.p5a-browser-observation:1",
        "source": "Host Chromium check on a sealed git object", "value": {
            "command": origin, "receipt": read(report), "source": script.read_text(),
        },
        "plan_revision_id": root["runtime"]["active_plan_revision_id"],
        "control_version": root["runtime"]["control_version"],
    })
    observed = client.rpc("workflow.outputs.read", {"id": run["root"], "ids": [proof["id"]]})
    save(phase / f"browser-{args.label}-material.json", {"import": proof, "readback": observed})
    print(proof["id"])


def audit(args):
    context, client = open_project(args.output)
    phase = args.output / args.phase
    run = read(phase / "context.json")
    _, project = evidence_roots(args.output / "data", context["project"])
    tree = read_workflow_tree(client, run["root"])
    assert len(tree) == 2, "The acceptance graph must contain one Feature and one Task"
    headers = {"Authorization": f"Bearer {github_token()}", "Accept": "application/vnd.github+json"}

    def github(path):
        request = Request(f"https://api.github.com/repos/{REPOSITORY}/{path}", headers=headers)
        with urlopen(request, timeout=15) as response:
            return json.load(response)

    def test_files(receipt):
        for item in receipt["execution"]["files"]:
            actual = subprocess.check_output(["git", "-C", str(project / "repository"), "show",
                                              f"{receipt['candidate']}:{item['path']}"])
            verify_git_file(receipt, item, actual, context["project"])

    deliveries = []
    for identity, view in tree.items():
        runtime = view["runtime"]
        assert runtime["status"] == "completed"
        steps = {step["step"]: step for step in runtime["steps"]}
        assert all(step["status"] == "completed" for step in steps.values())
        outputs = {}
        for name in ("source_publish", "regression", "publication", "merge_regression", "merge", "red", "green"):
            if name not in steps:
                continue
            step = steps[name]
            value = read_output(client, identity, step["outputs"]["result"])
            assert value["execution_id"] == step["id"] and value["input_digest"] == step["input_digest"]
            assert value["provenance"]["kind"] == "platform"
            outputs[name] = value["value"]
        save(phase / f"{identity}-acceptance-outputs.json", outputs)
        publication = outputs["publication"]
        merged = outputs["merge"]
        candidate = publication["revision"]
        source_sha = publication["source_revision"]
        assert outputs["source_publish"]["revision"] == source_sha
        for name, revision in (("regression", source_sha), ("merge_regression", candidate)):
            result = outputs[name]
            check_test(result, revision)
            assert result["origin"] == "external"
            test_files(result)
        independent = None
        if "red" in outputs:
            red, green = outputs["red"], outputs["green"]
            check_test(red, red["candidate"], red=True)
            check_test(green, source_sha)
            assert red["execution"]["files"] == green["execution"]["files"]
            assert red["recipe"] == green["recipe"] and red["container_id"] != green["container_id"]
            test_files(red)
            test_files(green)
            independent = {name: outputs[name]["counts"] for name in ("red", "green")}
        check_merge(merged, publication)
        pull = publication["pull_request"]
        remote = github(f"pulls/{pull['number']}")
        assert remote["merged"] and remote["merge_commit_sha"] == candidate
        assert remote["head"]["sha"] == pull["head"] and remote["base"]["ref"] == pull["base_branch"]
        commit = github(f"git/commits/{candidate}")
        assert commit["tree"]["sha"] == publication["tree"]
        assert commit["parents"][0]["sha"] == publication["target_revision"]
        branch = github("branches/" + quote(pull["base_branch"], safe=""))
        assert branch["commit"]["sha"] == candidate
        deliveries.append({"instance": identity, "workflow_ref": runtime["workflow_ref"],
                           "plan_revision": runtime["active_plan_revision_id"],
                           "source": source_sha, "candidate": candidate, "pull_request": remote["html_url"],
                           "target": pull["base_branch"], "independent": independent,
                           "source_regression": outputs["regression"]["counts"],
                           "candidate_regression": outputs["merge_regression"]["counts"]})
    assert tree[run["root"]]["runtime"]["workflow_ref"] == run["workflow_ref"]
    assert deliveries[0]["target"] == context["branch"]
    manager = client.rpc("query.orchestration", {"root_instance_id": run["root"]})["record"]["data"]
    assert manager["status"] == "closed"
    session = client.rpc("query.session", {"id": manager["session_id"]})["session"]
    assert session["external_session"]
    decisions = [read(file) for file in sorted(phase.glob("review-*/decision-receipt.json"))]
    assert len([decision for decision in decisions if decision["status"] == "approved"]) == 4
    report = {"passed": True, "manager": manager["agent_revision_id"],
              "native_session": session["external_session"], "deliveries": deliveries,
              "decisions": decisions}
    save(phase / "repository-delivery-audit.json", report)
    print(json.dumps(report, ensure_ascii=False))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=lambda value: Path(value).resolve())
    sub = parser.add_subparsers(dest="action", required=True)
    init = sub.add_parser("initialize")
    init.add_argument("--host", required=True, type=lambda value: Path(value).resolve())
    init.add_argument("--codex-auth-source", required=True, type=Path)
    init.add_argument("--branch", required=True)
    launch = sub.add_parser("start")
    launch.add_argument("--version", required=True, type=int, choices=(1, 2))
    launch.add_argument("--requirement", required=True, type=Path)
    launch.add_argument("phase")
    view = sub.add_parser("snapshot")
    view.add_argument("phase")
    frozen = sub.add_parser("history")
    frozen.add_argument("label", choices=("before", "after"))
    frozen.add_argument("phases", nargs="+")
    browser = sub.add_parser("browser")
    browser.add_argument("phase")
    browser.add_argument("label", choices=("implementation", "source", "candidate"))
    browser.add_argument("revision")
    browser.add_argument("title")
    validate = sub.add_parser("audit")
    validate.add_argument("phase")
    for command in ("review", "decision"):
        gate = sub.add_parser(command)
        gate.add_argument("phase")
        gate.add_argument("request")
        if command == "decision":
            gate.add_argument("--reason", required=True)
            gate.add_argument("--reject", action="store_true")
    args = parser.parse_args()
    if args.action == "initialize":
        initialize(args)
    elif args.action == "start":
        start(args)
    elif args.action == "snapshot":
        snapshot(args.output, args.phase)
    elif args.action == "history":
        history(args)
    elif args.action == "browser":
        browser_evidence(args)
    elif args.action == "audit":
        audit(args)
    else:
        review_materials(args)


if __name__ == "__main__":
    main()
