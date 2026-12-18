"""Bind a real workflow output to an external file and a separate receipt.

Run without credentials to validate the transport on a disposable SDK capture
workflow. This is not a signed engineering design or an onboarding H1.
"""

import argparse
import hashlib
import json
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path
from uuid import uuid4

from domain_model_contract import (
    ROOT,
    Client,
    activate,
    install,
    run_cli,
    start,
    stop,
    wait_view,
)
from workbench_services import bearer, rejected, wait_for

HANDLER = """
export const handlers={"editorial-review.receive":({request_id,input,state,receipt})=>{
  const command = (operation,params={})=>({kind:"business",operation,...params});
  const next = (state,effect)=>({state,effect});
  if (!state) return next({phase:"launch"},command("receive",{data:input}));
  if (state.phase==="launch") return next({phase:"started"},command("launch"));
  if (state.phase==="started" || state.phase==="poll"){
    const execution_id=state.execution_id??receipt.execution_id;
    return next({phase:"review",execution_id},command("evidence",{execution_id}));
  }
  if (state.phase==="review"){
    if (!receipt.delivery) return next({...state,phase:"poll"},{kind:"wait",seconds:1});
    return next({phase:"result",approval_digest:receipt.approval_digest},
      {kind:"file",name:"review.json",content:receipt.delivery});
  }
  return next(null,{kind:"complete",files:[receipt.file_id],result:{
    approval_digest:state.approval_digest,file_id:receipt.file_id,sha256:receipt.sha256}});
}};
"""


def build(root):
    source = root / "sample"
    sdk = ROOT / "sdk/domain"
    run_cli(
        sdk,
        "compile-model",
        ROOT / "tests/fixtures/domain-models/editorial.json",
        "--out",
        source,
        cwd=root,
    )
    manifest = source / "domain.json"
    body = json.loads(manifest.read_text())
    body["requires"]["rpc"].append("query.workflow_instance")
    package = "editorial-review"
    handler = package + ".receive"
    body["runtime"] = {"entry": "runtime/worker.mjs", "handlers": {handler: {}}}
    body["services"] = [
        {
            "id": handler,
            "version": 1,
            "title": "稿件回执",
            "modes": ["none"],
            "handler": handler,
            "input_schema": {"type": "object", "required": ["title"]},
            "operations": {
                "receive": {
                    "kind": "command",
                    "target": "domain.entity.put",
                    "effect": "intake",
                    "fixed": {"type_ref": package + ".manuscript:1"},
                },
                "launch": {
                    "kind": "command",
                    "target": "domain.workflow.start",
                    "effect": "start",
                },
                "evidence": {
                    "kind": "query",
                    "target": "query.workflow_instance",
                    "effect": "status",
                    "fixed": {"step": "review", "approval": "review", "port": "result"},
                },
            },
        }
    ]
    manifest.write_text(json.dumps(body))
    (source / "runtime").mkdir()
    (source / body["runtime"]["entry"]).write_text(HANDLER)
    package = root / "sample.zip"
    run_cli(sdk, "build", source, "--out", package, cwd=root)
    return package


def verify(client, external, scope, rid, workflow, step, gate):
    snapshot = wait_for(external, rid, lambda r: r["status"] == "completed")
    assert not snapshot["acknowledged"]
    result = snapshot["result"]
    item = next(
        f
        for f in snapshot["files"]
        if f["kind"] == "final" and f["file_id"] == result["file_id"]
    )
    envelope = {
        "request_id": rid,
        "file_id": item["file_id"],
        "revision": item["revision"],
    }
    path = "/service/file?" + urllib.parse.urlencode({**scope, **envelope})
    with external.download(path) as res:
        raw = res.read()
        assert res.headers["ETag"] == '"' + item["sha256"] + '"'
    assert hashlib.sha256(raw).hexdigest() == item["sha256"] == result["sha256"]
    view = client.call(
        "query.workflow_instance",
        project_id=scope["project_id"],
        domain_epoch=client.call("query.domain.active")["epoch"],
        id=workflow,
    )

    def current(key):
        return next(s for s in reversed(view["runtime"]["steps"]) if s["step"] == key)

    output, decision = current(step), current(gate)
    assert output["status"] == decision["status"] == "completed"
    confirmation = view["completion_status"][decision["id"]]["confirmation"]
    assert (
        confirmation["outputs"] == decision["outputs"]
        and confirmation["input_digest"] == decision["input_digest"]
    )
    selected = view["outputs"][output["outputs"]["result"]]
    assert selected["execution_id"] == output["id"]
    assert (
        raw.decode() if item["name"].endswith(".md") else json.loads(raw)
    ) == selected["value"]
    assert not external("service.get", request_id=rid)["acknowledged"]
    for wrong in [{"sha256": "0" * 64}, {"revision": item["revision"] + 1}]:
        assert rejected(
            external,
            "service.acknowledge",
            command_id=uuid4().hex,
            **{**envelope, "sha256": item["sha256"], **wrong},
        )
    args = {**envelope, "sha256": item["sha256"], "command_id": uuid4().hex}
    receipt = external("service.acknowledge", **args)
    assert receipt == external("service.acknowledge", **args)
    assert receipt["acknowledged"][item["file_id"]]["sha256"] == item["sha256"]
    return {
        "service": scope["service"],
        "request": rid,
        "workflow": workflow,
        "output": output["outputs"]["result"],
        "gate": decision["id"],
        "sha256": item["sha256"],
        "acknowledged": True,
    }


def exercise(client, archive):
    epoch = activate(client, install(client, archive))
    project = client.call(
        "domain.project.create",
        epoch=epoch,
        title="Independent review",
        command_id=uuid4().hex,
    )["id"]
    base = {"domain_epoch": epoch, "project_id": project}
    active = client.call("query.execution_workspace", **base)["active_project"]
    client.call(
        "project.configuration.update",
        **base,
        target=project,
        expected_revision=active["revision"],
        command_id=uuid4().hex,
        payload={
            "workflow_ref": "editorial-review.approve:1",
            "role_agent_bindings": {},
            "orchestration": {"mode": "rust"},
        },
    )
    scope = {"project_id": project, "service": "editorial-review.receive", "version": 1}
    client.call("service.publish", **scope)
    external = bearer(client, scope, "requester")
    rid = external(
        "service.submit",
        request_key=uuid4().hex,
        input={"title": "Evidence " + uuid4().hex},
    )["request_id"]

    def waiting(_):
        return (
            client.call("query.workflow_instance", **base, owner_id=rid)["record"]
            is not None
        )

    wait_for(external, rid, waiting)
    wid = client.call("query.workflow_instance", **base, owner_id=rid)["record"]["id"]
    view = wait_view(
        client,
        epoch,
        {"project_id": project, "execution_id": wid},
        lambda v: v["runtime"]["steps"][0]["status"] == "waiting_confirmation",
    )
    step = view["runtime"]["steps"][0]
    details = {**base, "target": wid, "expected_revision": view["record"]["revision"]}
    sign = {
        "step": step["step"],
        "execution_id": step["id"],
        "input_digest": step["input_digest"],
        "accept_result": True,
        "reason": "Sign the isolated capture receipt only.",
    }
    assert rejected(
        client.call,
        "workflow.step.confirm",
        **details,
        command_id=uuid4().hex,
        payload={**sign, "outputs": {"result": "stale"}},
    )
    assert not external("service.get", request_id=rid)["files"]
    client.call(
        "workflow.step.confirm",
        **details,
        command_id=uuid4().hex,
        payload={**sign, "outputs": step["outputs"]},
    )
    return verify(client, external, scope, rid, wid, "review", "review")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="service-receipt-") as tmp:
        root = Path(tmp)
        archive = build(root)
        process, origin = start(args.host.resolve(), root / "dataset", None, root)
        try:
            print(json.dumps(exercise(Client(origin, timeout=75), archive)))
        finally:
            stop(process)
