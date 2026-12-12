#!/usr/bin/env python3
"""Compile an analyst-authored order model and verify its SDK integration on a real Host."""

import argparse
import base64
import os
from pathlib import Path
import subprocess
import sys
from uuid import uuid4

from p4_analyst_intake import HARNESS, MODEL
from p5a_improvement import src, tool_step
from p5a_repository_delivery import Client, digest, read, save, source
from p5c_feedback_closure import launch, shutdown
from p5c_platform_improvement import object_schema


def integrate(sdk, model, wiring, output):
    folder = output / "package"
    archive = output / "order.zip"
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable, "DEVDESK_SDK": str(sdk)}
    cli = ["node", str(sdk / "cli/devdesk-domain.mjs")]
    subprocess.run([*cli, "compile-model", str(model), "--out", str(folder)], env=env, check=True)
    definition = read(model)
    namespace = definition["domain"]["id"]
    revision = definition["domain"]["revision"]

    def ref(key):
        return f"{namespace}.{key}:{revision}"

    def record(kind, key, name, data, **fields):
        return source(kind, f"{namespace}.{key}", revision, name, data, **fields)

    role = ref(wiring["role"])
    keys = wiring["deliveries"]
    shape = {step: object_schema({name: {"type": field} for name, field in definition["deliveries"][key]["fields"].items()})
             for step, key in keys.items()}
    order = src("$input", "order")
    check = src("validate")
    review = src("review")
    tools = {
        "validate-order": ({"order": order}, object_schema({"order": shape["input"]}), shape["check"]),
        "reject-order": ({"check": check}, object_schema({"check": shape["check"]}), shape["check"]),
        "create-sale": ({"order": order, "check": check, "review": review},
                        object_schema({"order": shape["input"], "check": shape["check"], "review": shape["review"]}),
                        shape["sale"]),
    }
    access = ["builtin-tool-codex-native:2"]
    rejected = {"op": "equals", "source": check["source"] | {"pointer": "/passed"}, "value": False}
    approved = {**rejected, "value": True}
    documents = [record("tool", key, key, {"qualified_name": f"{namespace}.{key}", "implementation": "domain",
                 "handler": f"{namespace}.{key}", "input_schema": inputs, "output_schema": outputs})
                 for key, (_, inputs, outputs) in tools.items()]
    documents.extend([
        record("capability", "review-capability", "订单审核能力", {}, harness_ref=HARNESS, model_ref=MODEL,
               skills=[], tools=access, spec_refs=[ref(f"spec.{keys['review']}")], role_refs=[role]),
        record("agent", "review-agent", "订单审核员", {}, role_ref=role, capability_ref=ref("review-capability")),
        record("workflow", "accept-order", "订单审核与销售订单生成", {
            "schema_version": 6,
            "stages": [{"key": "verify", "name": "订单处理"}],
            "inputs": {"order": {"delivery_ref": ref(keys["input"])}},
            "steps": [
                tool_step("validate", "核验订单完整性", ref("validate-order"), tools["validate-order"][0], ref(keys["check"])),
                {**tool_step("reject", "拒绝缺项的订单", ref("reject-order"), tools["reject-order"][0],
                             ref(keys["check"]), ("validate",)), "condition": rejected},
                {"key": "review", "name": "审核订单", "stage": "verify", "dependencies": ["validate"],
                 "executor": {"type": "agent", "role_ref": role}, "confirmation": "human",
                 "inputs": {"order": order, "check": check}, "outputs": {"result": {"delivery_ref": ref(keys["review"])}},
                 "task_instructions": wiring["review_instructions"], "condition": approved},
                {**tool_step("create", "生成销售订单", ref("create-sale"), tools["create-sale"][0], ref(keys["sale"]),
                             ("review",)), "condition": approved},
            ],
            "outputs": {"sale": {"step": "create", "port": "result", "pointer": ""}},
        }),
    ])
    catalog = folder / "catalog"
    manifest_path = catalog / "manifest.json"
    manifest = read(manifest_path)
    for document in documents:
        relative = f"integration/{document['identity']}.json"
        (catalog / relative).parent.mkdir(exist_ok=True)
        save(catalog / relative, document)
        manifest["types"].setdefault(document["type"], []).append(relative)
    save(manifest_path, manifest)
    save(catalog / "defaults.json", {"role_agent_bindings": {role: ref("review-agent")}, "orchestration": {"mode": "rust"}})
    domain_path = folder / "domain.json"
    domain = read(domain_path)
    domain["requires"]["rpc"] += ["domain.workflow.start", "query.domain.workflow", "query.domain.entities", "workflow.step.confirm"]
    domain["runtime"] = {"entry": "runtime/worker.mjs", "handlers": {
        f"{namespace}.{key}": {"input_schema": inputs, "output_schema": outputs}
        for key, (_, inputs, outputs) in tools.items()
    }}
    save(domain_path, domain)
    worker = folder / domain["runtime"]["entry"]
    worker.parent.mkdir()
    worker.write_bytes(wiring["worker"].read_bytes())
    entities = read(folder / domain["entity_types"])
    binding = {"input": "order", "outputs": {"sale": ref(wiring["sale"])},
               "owner_relations": {"sale": [wiring["relation"]]}}
    entities[ref(wiring["order"])]["workflows"][ref("accept-order")] = binding
    save(folder / domain["entity_types"], entities)
    subprocess.run([*cli, "check", str(folder), "--write"], env=env, check=True)
    subprocess.run([*cli, "build", str(folder), "--out", str(archive)], env=env, check=True)
    return archive, {"order": ref(wiring["order"]), "sale": ref(wiring["sale"]), "workflow": ref("accept-order"),
                     "agent": ref("review-agent"), "relation": wiring["relation"]}


def workflow(client, execution):
    return client.rpc("query.domain.workflow", {"epoch": client.domain_epoch, "execution_id": execution})


def sales(client, trial):
    return client.rpc("query.domain.entities", {"epoch": client.domain_epoch, "types": [trial["refs"]["sale"]]})["records"]


def begin(client, archive, refs, wiring, output):
    client.rpc("runtime.prepare_harness", {"id": HARNESS})
    body = base64.b64encode(archive.read_bytes()).decode()
    review = client.rpc("domain.review", {"archive": body})
    admission = client.rpc("domain.install", {"archive": body, "approved_review_digest": review["review_digest"]})
    active = client.rpc("domain.activate", {"digest": admission["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = active["epoch"]
    save(output / "domain-admission.json", {"review": review, "install": admission, "activate": active})
    project = client.rpc("domain.project.create", {"epoch": client.domain_epoch, "command_id": uuid4().hex,
                                                   "title": "P4 订单验收"})["id"]
    client.open(project)
    trial = {"project": project, "refs": refs}
    for case, data in wiring["cases"].items():
        scope = {"epoch": client.domain_epoch}
        entity = client.rpc("domain.entity.put", {**scope, "type_ref": refs["order"], "expected_revision": 0,
                            "entity_id": str(uuid4()), "command_id": uuid4().hex, "data": data})
        run = client.rpc("domain.workflow.start", {**scope, "entity_id": entity["id"], "expected_revision": entity["revision"],
                         "workflow_ref": refs["workflow"], "mode": "rust", "command_id": uuid4().hex})
        trial[case] = {"entity": entity["id"], "execution": run["execution_id"], "input": data}
    save(output / "trial.json", trial)

    def did_reject(view):
        step = next((step for step in view["runtime"]["steps"] if step["step"] == "reject"), {})
        return wiring["reject_reason"] in (step.get("reason") or "")

    reject = client.wait(lambda: workflow(client, trial["missing_address"]["execution"]), did_reject, 120)
    save(output / "missing-address-result.json", reject)
    assert all(step["step"] == "validate" or not step.get("outputs") for step in reject["runtime"]["steps"])
    assert not reject.get("domain_submission")
    rejected_entity = client.rpc("query.domain.entity", {"epoch": client.domain_epoch,
                                 "entity_id": trial["missing_address"]["entity"]})
    assert rejected_entity["data"] == trial["missing_address"]["input"]
    save(output / "missing-address-order.json", rejected_entity)

    execution = trial["complete"]["execution"]
    pending = client.wait(lambda: workflow(client, execution), lambda row: any(
        step["step"] == "review" and step["status"] == "waiting_confirmation" for step in row["runtime"]["steps"]), 240)
    gate = next(step for step in pending["runtime"]["steps"] if step["step"] == "review")
    save(output / "complete-before-confirmation.json", pending)
    sealed = client.rpc("workflow.outputs.read", {"id": execution, "ids": [gate["outputs"]["result"]]})
    save(output / "complete-review-output.json", sealed)
    assert sealed["outputs"][0]["data"]["value"]["approved"] is True
    detail = client.rpc("query.session", {"id": gate["session_id"]})
    save(output / "review-session.json", detail)
    binding = detail["current_runtime_binding"]["agent_configuration"]
    assert (binding["agent_revision_id"], binding["model_revision_id"], binding["harness_revision_id"]) == (refs["agent"], MODEL, HARNESS)
    submissions = sales(client, trial)
    assert submissions == []
    save(output / "sales-before-confirmation.json", submissions)
    return trial


def finish(client, output, initial, decision):
    trial = read(initial / "trial.json")
    client.domain_epoch = client.rpc("query.domain.active")["epoch"]
    client.open(trial["project"])
    execution = trial["complete"]["execution"]
    pending = workflow(client, execution)
    gate = next(step for step in pending["runtime"]["steps"] if step["step"] == "review")
    frozen = next(step for step in read(initial / "complete-before-confirmation.json")["runtime"]["steps"] if step["step"] == "review")
    assert gate["status"] == "waiting_confirmation"
    assert all(gate[key] == frozen[key] for key in ("id", "input_digest", "outputs"))
    assert decision["execution"] == execution and decision["review_output"] == gate["outputs"]["result"]
    payload = {"step": "review", "execution_id": gate["id"], "input_digest": gate["input_digest"],
               "outputs": gate["outputs"], "accept_result": True, "reason": decision["reason"]}
    save(output / "confirmed-input.json", {"original_decision": decision, "operation_payload": payload})
    stale = {**payload, "outputs": {"result": "other-review-output"}}
    try:
        client.command("workflow.step.confirm", execution, pending["record"]["revision"], stale)
    except RuntimeError as error:
        assert "产物" in str(error) or "output" in str(error), error
        (output / "wrong-output-rejection.txt").write_text(f"{error}\n")
    else:
        raise AssertionError("Approval accepted a stale output")
    assert sales(client, trial) == []
    command = uuid4().hex
    signoff = client.command("workflow.step.confirm", execution, pending["record"]["revision"], payload, command_id=command)
    save(output / "confirmation-receipt.json", signoff)
    completed = client.wait(lambda: workflow(client, execution), lambda row: row["record"]["data"]["status"] == "completed", 120)
    save(output / "complete-after-confirmation.json", completed)
    rows = sales(client, trial)
    assert len(rows) == 1, rows
    assert rows[0]["relations"] == {trial["refs"]["relation"]: [trial["complete"]["entity"]]}, rows
    assert completed["domain_submission"]["entities"]["sale"] == rows[0]["id"], rows
    assert rows[0]["origin"]["root_id"] == execution, rows
    assert rows[0]["data"]["order-number"] == trial["complete"]["input"]["order-number"], rows
    save(output / "sales-after-confirmation.json", rows)
    replay = client.command("workflow.step.confirm", execution, pending["record"]["revision"], payload, command_id=command)
    assert replay == signoff and sales(client, trial) == rows
    save(output / "confirmation-replay.json", replay)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("host", "output"):
        parser.add_argument(f"--{arg}", required=True, type=Path)
    for arg in ("sdk", "model", "wiring", "initial", "decision"):
        parser.add_argument(f"--{arg}", type=Path)
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    args = parser.parse_args()
    output, host = args.output.resolve(), args.host.resolve()
    output.mkdir(parents=True, exist_ok=False)
    if args.initial:
        initial = args.initial.resolve()
        assert read(initial / "build-context.json")["host_sha256"] == digest(host)
        child, url = launch(output, host, args.auth, dataset=initial / "data")
    else:
        wiring = read(args.wiring)
        wiring["worker"] = args.wiring.resolve().parent / wiring["worker"]
        archive, refs = integrate(args.sdk.resolve(), args.model.resolve(), wiring, output)
        save(output / "build-context.json", {"host_sha256": digest(host), "zip_sha256": digest(archive),
                                             "model_sha256": digest(args.model)})
        child, url = launch(output, host, args.auth)
    try:
        if args.initial:
            finish(Client(url), output, initial, read(args.decision))
        else:
            begin(Client(url), archive, refs, wiring, output)
    finally:
        shutdown(child)


if __name__ == "__main__":
    main()
