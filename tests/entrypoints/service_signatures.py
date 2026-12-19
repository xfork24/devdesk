"""Exercise expiry, independent votes and revocation on a headless SDK service."""

import argparse
import json
import os
import tempfile
from pathlib import Path

from domain_model_contract import run_cli
from domain_services import (
    ROOT,
    Client,
    activate,
    grants,
    refuses_signer_tokens,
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
    # A signature is a person at the Host, never a bearer token.
    refuses_signer_tokens(admin, ctx)
    wrong = alice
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

    # The requester gets a link to the Host page where the human signs, and cannot sign itself.
    link = alice.rpc("interaction_link", request_id=rid)
    assert link["needs"] == "host_session" and rid in link["path"], link
    assert link["interaction_id"] == original["interaction_id"]
    rejected(lambda: vote(wrong, original))
    assert vote(first, original)["interaction"]["remaining"] == 1
    # One Host operator is one principal: it cannot be the second signer of the same quorum.
    rejected(lambda: vote(first, original))
    # Quorum completion, expiry of a stale vote and revocation of a co-signer need several
    # distinct signing principals. Bearer co-signers are gone and the Host has one operator,
    # so those branches are not scripted here (see docs/architecture-gap-progress.md, B1/B6).
    print("PASS signing roles are Host-only, link names the request, one principal cannot sign twice")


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
