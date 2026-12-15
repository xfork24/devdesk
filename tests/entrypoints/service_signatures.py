"""Exercise expiry, independent votes and revocation on a headless SDK service."""

import argparse
import json
import os
import tempfile
import time
from pathlib import Path

from domain_model_contract import run_cli
from domain_services import (
    ROOT,
    Client,
    External,
    activate,
    audit,
    grants,
    rejected,
    start,
    stop,
    uid,
    wait,
)

SERVICE = "editorial-review.approve"
HANDLER = """
export const handlers={"editorial-review.approve":({input,state,receipt})=>{
  if (!state) return {state:{phase:"draft"},
    effect:{kind:"file",name:"draft.json",content:input}};
  if (state.phase==="draft") return {
    state:{phase:"approval",draft:receipt.file_id},
    effect:{kind:"interaction",role:"approver",actions:["approve"],schema:{type:"object"},
      data:{file_id:receipt.file_id,sha256:receipt.sha256},publish_key:input.title,
      ttl_seconds:3,quorum:2}};
  if (receipt.action!=="approve") throw new Error("missing decision");
  return {state:null,effect:{kind:"complete",files:[state.draft],
    result:{approved:true},publish_key:input.title}};
}};
"""


def build(root):
    source = root / "sample"
    sdk = Path(os.getenv("DEVDESK_SDK", ROOT / "sdk/domain"))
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
    body["runtime"] = {"entry": "runtime/worker.mjs", "handlers": {SERVICE: {}}}
    body["services"] = [
        {
            "id": SERVICE,
            "version": 1,
            "title": "双人会签",
            "modes": ["interactive"],
            "handler": SERVICE,
            "input_schema": {
                "type": "object",
                "required": ["title"],
                "properties": {"title": {"type": "string"}},
            },
        }
    ]
    manifest.write_text(json.dumps(body))
    (source / "runtime").mkdir()
    (source / body["runtime"]["entry"]).write_text(HANDLER)
    package = root / "sample.zip"
    run_cli(sdk, "build", source, "--out", package, cwd=root)
    return package


def exercise(admin, package, out):
    ctx = activate(admin, package, SERVICE)
    users = grants(admin, {SERVICE: ctx})
    alice = users["alice"][SERVICE]
    first = users["manager"][SERVICE]

    def grant(subject):
        access = admin.call(
            "service.grant", **ctx, source="site", subject=subject, role="approver"
        )
        return External(admin.origin, ctx, access["token"]), access["grant_id"]

    second, grant_id = grant("co-signer")
    duplicate, _ = grant("manager")
    wrong, _ = grant("alice")
    params = {"request_key": uid(), "input": {"title": "review"}}
    rejected(lambda: alice.rpc("submit", **params))
    rejected(lambda: alice.rpc("submit", **params, interaction_mode="none"))
    assert not alice.rpc("list_requests")["items"]
    rid = alice.rpc("submit", **params, interaction_mode="interactive")["request_id"]
    original = wait(alice, rid, ["waiting_interaction"])["interaction"]

    def vote(actor, prompt):
        return actor.rpc(
            "respond",
            request_id=rid,
            command_id=uid(),
            interaction_id=prompt["interaction_id"],
            revision=prompt["revision"],
            sha256=prompt["data"]["sha256"],
            action="approve",
            answer={},
        )

    rejected(lambda: vote(wrong, original))
    assert vote(first, original)["interaction"]["remaining"] == 1
    rejected(lambda: vote(duplicate, original))
    deadline = time.monotonic() + 15
    while True:
        current = alice.rpc("get", request_id=rid)
        assert current["status"] == "waiting_interaction" and not current["result"]
        prompt = current["interaction"]
        if prompt["interaction_id"] != original["interaction_id"]:
            break
        assert time.monotonic() < deadline
        time.sleep(0.1)
    assert prompt["data"] == original["data"] and "remaining" not in prompt
    rejected(lambda: vote(second, original))
    admin.call("service.revoke", **ctx, grant_id=grant_id)
    rejected(lambda: vote(second, prompt))
    fresh, _ = grant("co-signer")
    assert vote(fresh, prompt)["interaction"]["remaining"] == 1
    vote(first, prompt)
    result = audit(alice, rid, out, "signed", "completed")
    assert len(result["decisions"]) == 3 and result["result"]["approved"]
    assert result["files"][0]["kind"] == "final"
    assert result["files"][0]["sha256"] == original["data"]["sha256"]
    print(
        "PASS interaction required, expiry, stale and revoked votes, distinct principals, approved bytes"
    )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", type=Path, default=ROOT / "target/release/devdesk-host")
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        package = build(root)
        proc, origin = start(
            args.host.resolve(), root / "data", None, args.out.resolve()
        )
        try:
            exercise(Client(origin), package, args.out)
        finally:
            stop(proc)
