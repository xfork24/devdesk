"""Run domain discovery and DSL acceptance against actual Host binaries and a standalone SDK."""

import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
from uuid import uuid4

from domain_client import Client, wait_view

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/performance"))
from workbench_release import start, stop, sha256


def run_cli(sdk, *args, cwd, reject=False):
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable, "DEVDESK_SDK": str(sdk)}
    result = subprocess.run(
        ["node", str(sdk / "cli/devdesk-domain.mjs"), *map(str, args)],
        cwd=cwd, env=env, capture_output=True, text=True, timeout=90,
    )
    assert (result.returncode != 0) == reject, (args, result.stdout, result.stderr)
    return result.stderr if reject else result.stdout


def build(sdk, model, output, name):
    source = output / name
    archive = output / f"{name}.zip"
    run_cli(sdk, "compile-model", model, "--out", source, cwd=output)
    run_cli(sdk, "check", source, cwd=output)
    run_cli(sdk, "build", source, "--out", archive, cwd=output)
    return source, archive


def install(client, archive):
    body = base64.b64encode(archive.read_bytes()).decode()
    review = client.call("domain.review", archive=body)
    package = client.call("domain.install", archive=body, approved_review_digest=review["review_digest"])
    return package


def activate(client, package):
    current = client.call("query.domain.active")
    return client.call("domain.activate", digest=package["digest"], epoch=current["epoch"])["epoch"]


def editorial(client, epoch, revision, *, title):
    project = client.call("domain.project.create", epoch=epoch, title="Independent DSL acceptance",
                          command_id=uuid4().hex)["id"]
    previous = client.call("domain.entity.put", epoch=epoch, project_id=project, entity_id=str(uuid4()),
                           type_ref=f"editorial-review.manuscript:{revision}", expected_revision=0,
                           data={"title": "Previous draft"}, command_id=uuid4().hex)
    entity = client.call("domain.entity.put", epoch=epoch, project_id=project, entity_id=str(uuid4()),
                         type_ref=f"editorial-review.manuscript:{revision}", expected_revision=0,
                         data={"title": title}, relations={"previous": [previous["id"]]},
                         command_id=uuid4().hex)
    assert entity["relations"] == {"previous": [previous["id"]]}
    expected_workflow = f"editorial-review.approve:{revision}"
    receipt = client.call("domain.workflow.start", epoch=epoch, project_id=project, mode="rust",
                          entity_id=entity["id"], expected_revision=entity["revision"],
                          workflow_ref=expected_workflow, command_id=uuid4().hex)
    view = wait_view(client, epoch, receipt,
                     lambda view: view["runtime"]["steps"][0]["status"] == "waiting_confirmation")
    step = view["runtime"]["steps"][0]
    assert step["step"] == "review" and step["outputs"]["result"], view
    rejection = {**step["outputs"], "result": "obsolete-receipt"}
    details = {"domain_epoch": epoch, "project_id": project, "target": receipt["execution_id"],
               "expected_revision": view["record"]["revision"]}
    decision = {"step": "review", "execution_id": step["id"], "input_digest": step["input_digest"],
                "accept_result": True, "reason": "Protocol acceptance approved the exact output."}
    try:
        client.call("workflow.step.confirm", **details, command_id=uuid4().hex,
                    payload={**decision, "outputs": rejection})
    except RuntimeError as failure:
        assert "outputs" in str(failure) or "输出" in str(failure) or "产物" in str(failure), failure
    else:
        raise AssertionError("Approval accepted an unbound output")
    signoff = client.call("workflow.step.confirm", **details, command_id=uuid4().hex,
                          payload={**decision, "outputs": step["outputs"]})
    done = wait_view(client, epoch, receipt, lambda item: item["record"]["data"]["status"] == "completed")
    final = done["record"]["data"]
    assert final["workflow_ref"] == expected_workflow, final
    sealed = client.call("workflow.outputs.read", domain_epoch=epoch, project_id=project,
                         id=receipt["execution_id"], ids=[step["outputs"]["result"]])
    assert sealed["outputs"][0]["data"]["value"]["inputs"]["title"] == title, sealed
    return {"receipt": receipt, "workflow": expected_workflow, "output": step["outputs"]["result"],
            "owner": entity["id"], "signoff": signoff}


def goal_entry(client, package, sdk, out):
    """Only an admitted goal package may plan without an entity or workflow."""
    installed = install(client, package)
    epoch = activate(client, installed)
    project = client.call("domain.project.create", epoch=epoch, title="Goal", command_id=uuid4().hex)["id"]
    def select(directory, *options):
        args = ["select-model", directory, "--url", client.origin, "--project", project, *options]
        preview = json.loads(run_cli(sdk, *args, cwd=out))
        run_cli(sdk, *args, "--approve", "obsolete", cwd=out, reject=True)
        return json.loads(run_cli(sdk, *args, "--approve", preview["preview_digest"], cwd=out))

    original = select(out / "team")
    base = out / "team/.model.json"
    model = json.loads(base.read_text())
    model["domain"].update(version="1.0.1", revision=2)
    model["roles"]["editor"] += "。核对完整证据。"
    candidate = out / "candidate.json"
    candidate.write_text(json.dumps(model))
    run_cli(sdk, "compile-model", candidate, "--base-model", base, "--url", client.origin,
            "--project", project, "--out", out / "candidate", cwd=out)
    run_cli(sdk, "build", out / "candidate", "--out", out / "candidate.zip", cwd=out)
    installed = install(client, out / "candidate.zip")
    epoch = activate(client, installed)
    applied = select(out / "candidate")
    receipt_file = out / "adopted.json"
    receipt_file.write_text(json.dumps(applied))
    restored = select(out / "candidate", "--rollback", receipt_file)
    assert original["applied"]["id"] != restored["applied"]["id"]
    assert original["applied"]["hash"] == restored["applied"]["hash"] != applied["applied"]["hash"]
    assert restored["preview"]["role_agent_bindings"] == original["preview"]["role_agent_bindings"]
    state = client.call("query.workspace", project_id=project, domain_epoch=epoch)
    params = dict(project_id=project, epoch=epoch, user_request="核对校样", command_id=uuid4().hex,
                  expected_revision=state["active_project"]["revision"])
    for change in ({"epoch": epoch + 1}, {"domain_id": "wrong"}, {"user_request": " "}, {"mode": "manual"}):
        try:
            client.call("domain.workflow.start", **{**params, **change})
        except RuntimeError:
            continue
        raise AssertionError(f"Invalid goal accepted: {change}")
    receipt = client.call("domain.workflow.start", **params)
    assert receipt["planning"] and receipt["digest"] == installed["digest"] and receipt["project_id"] == project
    assert client.call("domain.workflow.start", **params) == receipt
    return {"receipt": receipt, "selections": [p["applied"] for p in (original, applied, restored)]}


def authored_workflow(client, package, source):
    """Exercise the operator API for the future Team Manager, using a fixed proposal."""
    assert not (source / "catalog/workflow").exists()
    epoch = activate(client, install(client, package))

    def command(method, payload, *, target=None, revision=None):
        return client.call(method, project_id=project_id, domain_epoch=epoch, command_id=uuid4().hex,
                           target=target, expected_revision=revision, payload=payload)

    previous = None
    runs = []
    for step_keys in (["review"], ["review", "verify"]):
        # Each adoption starts new work. Reusing the original owner would address
        # its frozen work configuration even after the project default changes.
        project = client.call("domain.project.create", epoch=epoch, title="Project without preset workflow",
                              command_id=uuid4().hex)
        project_id = project["id"]
        project_revision = client.call("query.execution_workspace", project_id=project_id,
                                       domain_epoch=epoch)["active_project"]["revision"]
        document = {
            "schema_version": 6,
            "stages": [{"key": "review", "name": "Review"}],
            "steps": [{"key": key, "name": key, "stage": "review", "executor": {"type": "control"},
                       "dependencies": step_keys[index - 1:index] if index else []}
                      for index, key in enumerate(step_keys)],
        }
        proposal = {"name": "Project review", "document": document}
        if previous:
            draft = command("workflow.draft.create", proposal, target=previous["id"],
                            revision=previous["revision"])
        else:
            draft = command("workflow.create", proposal)
        published = command("workflow.publish", {}, target=draft["id"], revision=draft["revision"])
        if previous:
            assert published["definition_id"] == previous["definition_id"]
            assert published["version"] == previous["version"] + 1
        command("project.configuration.update",
                {"workflow_ref": published["id"], "role_agent_bindings": {}, "orchestration": {"mode": "rust"}},
                target=project_id, revision=project_revision)
        project_revision += 1
        started = command("workflow.start", {}, target=project_id, revision=project_revision)
        receipt = {"project_id": project_id, "execution_id": started["id"]}
        completed = wait_view(client, epoch, receipt,
                              lambda view: view["record"]["data"]["status"] == "completed")
        canonical = f"{published['definition_id']}:{published['version']}"
        assert completed["record"]["data"]["workflow_ref"] == canonical, (published, completed["record"])
        assert {step["step"] for step in completed["runtime"]["steps"]} == set(step_keys)
        runs.append({"receipt": receipt, "workflow": canonical, "steps": step_keys})
        previous = published
    old = client.call("query.domain.workflow", epoch=epoch, project_id=runs[0]["receipt"]["project_id"],
                      execution_id=runs[0]["receipt"]["execution_id"])
    assert old["record"]["data"]["workflow_ref"] == runs[0]["workflow"]
    return runs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for item in ("host", "core-host", "sdk", "output"):
        parser.add_argument(f"--{item}", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--baseline-host", type=lambda value: Path(value).resolve())
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    models = ROOT / "tests/fixtures/domain-models"
    editor_model = models / "editorial.json"
    sdk = args.sdk
    out = args.output
    _, package = build(sdk, editor_model, out, "editorial")
    _, repeat = build(sdk, editor_model, out, "editorial-repeat")
    assert package.read_bytes() == repeat.read_bytes()
    software, _ = build(sdk, models / "software-approval.json", out, "software")
    catalog = ROOT / "plugins/software-development/catalog"
    feature_ref = json.loads((catalog / "defaults.json").read_text())["workflow_ref"]
    current = next(catalog / path for path in json.loads((catalog / "manifest.json").read_text())["types"]["workflow"]
                   if (source := json.loads((catalog / path).read_text()))
                   and f"{source['identity']}:{source['revision']}" == feature_ref)
    original = next(step for stage in json.loads(current.read_text())["data"]["steps"]
                    for step in stage["executor"].get("operations", [stage]) if step["key"] == "approval")
    workflow = json.loads((software / "catalog/workflow/approval-v1.json").read_text())["data"]
    projected = workflow["steps"][0]
    assert projected["confirmation"] == original["confirmation"] == "human"
    original_executor = original["executor"]
    projected_executor = projected["executor"]
    assert projected_executor["type"] == original_executor["type"] == "tool"
    assert projected_executor["tool_ref"] == original_executor["tool_ref"]
    # The segment takes each upstream result as a named workflow input.
    assert projected_executor["arguments"] == {
        name: {"type": "source", "source": {"step": "$input", "port": name,
                                            "pointer": binding["source"]["pointer"]}}
        for name, binding in original_executor["arguments"].items()
    }
    assert workflow["inputs"].keys() == projected_executor["arguments"].keys()

    invalid = json.loads(editor_model.read_text())
    invalid["bindings"]["capture"] = "missing-operation:1"
    missing_model = out / "missing-operation.json"
    missing_model.write_text(json.dumps(invalid))
    invalid_output = out / "invalid-output"
    failure = run_cli(sdk, "compile-model", missing_model, "--out", invalid_output, cwd=out, reject=True)
    assert "missing-operation:1" in failure and not invalid_output.exists()

    revised = json.loads(editor_model.read_text())
    revised["domain"].update(version="1.0.1", revision=2)
    revised["workflows"]["approve"]["steps"][0]["name"] = "核对标题与提交记录后签核"
    next_model = out / "editorial-revision-2.json"
    next_model.write_text(json.dumps(revised))
    _, upgrade = build(sdk, next_model, out, "editorial-upgrade")
    authoring_model = out / "authoring-model.json"
    authoring_model.write_text(json.dumps({
        "schema_version": 1,
        "domain": {"id": "authoring-pilot", "version": "1.0.0", "revision": 1, "name": "Authoring pilot"},
        "roles": {"manager": "Schedule review, then verify the reviewed material."},
        "deliveries": {}, "bindings": {},
    }))
    authoring_source, authoring_zip = build(sdk, authoring_model, out, "authoring")
    _, goal_zip = build(sdk, ROOT / "tests/fixtures/domain-models/production.json", out, "team")
    report = {"editorial_zip_sha256": sha256(package), "software_human_gate": projected,
              "unknown_binding": failure.strip(), "hosts": {}}
    hosts = {"default": args.host, "core-only": args.core_host}
    if args.baseline_host:
        hosts["baseline"] = args.baseline_host
    for kind, binary in hosts.items():
        data = out / kind
        data.mkdir()
        process, url = start(binary, data / "data", ROOT / "web/dist/core", data)
        try:
            flag = "--print" if kind == "baseline" else "--describe"
            cli = json.loads(subprocess.check_output([binary, "capabilities", flag]))
            live = json.loads(run_cli(sdk, "discover", "--url", url, cwd=out))
            assert live["discovery"] == cli.get("discovery") and live["extensions"] == cli["extensions"]
            tool = live["tools"]["engineering-tool-project-tests:3"]
            assert tool["available"] == (kind != "core-only")
            client = Client(url)
            epoch = activate(client, install(client, package))
            first = editorial(client, epoch, 1, title="Initial submitted manuscript")
            # Preserve the original project and completed frozen history while activating v2.
            epoch = activate(client, install(client, upgrade))
            newer = editorial(client, epoch, 2, title="Later manuscript")
            old_view = client.call("query.domain.workflow", epoch=epoch,
                                   project_id=first["receipt"]["project_id"],
                                   execution_id=first["receipt"]["execution_id"])
            assert old_view["record"]["data"]["workflow_ref"] == first["workflow"]
            assert old_view["runtime"]["steps"][0]["outputs"]["result"] == first["output"]
            install_result = None
            software_archive = ROOT / "tests/fixtures/domain-packages/software-development-current.zip"
            try:
                install_result = activate(client, install(client, software_archive))
            except RuntimeError as failure:
                assert kind == "core-only" and any(code in str(failure) for code in
                                                   ("handler_unsupported", "extension_unavailable")), failure
                install_result = failure.args[0]
            else:
                assert kind != "core-only", "Core-only Host enabled missing engineering capabilities"
            report["hosts"][kind] = {
                "binary_sha256": sha256(binary), "handlers": len(live["platform_handlers"]),
                "rpc": len(live["rpc"]), "extensions": live["extensions"], "first": first,
                "next": newer, "engineering_package": install_result,
            }
            if kind == "default":
                report["operator_authoring"] = authored_workflow(client, authoring_zip, authoring_source)
                report["team_goal"] = goal_entry(client, goal_zip, sdk, out)
        finally:
            stop(process)
    (out / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(f"PASS: {out / 'report.json'}")


if __name__ == "__main__":
    main()
