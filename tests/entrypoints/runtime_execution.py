"""E1 strict signed-package admission, revocation, voting and nested recovery."""

import argparse
import hashlib
import json
import runpy
import secrets
import shlex
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from domain_runtime import ROOT, infrastructure, until
from domain_services import Client, activate, grants, start, stop, wait
from runtime_nested import rejected
from runtime_parity import STRICT, parity
from runtime_pool import Pool, post
from runtime_release import _sign
from runtime_replay import again, offline


def uid():
    return uuid.uuid4().hex


def configure(package, manifest):
    top = manifest["services"][0]
    top["resources"]["execution_v1"] = {
        "version": 1,
        "effects": [
            "workflow",
            "file",
            "interaction",
            "complete",
            "continue",
            "wait",
            "call",
            "observe",
            "adopt",
            "forward",
        ],
        "roles": ["registrar"],
        "models": ["frozen"],
        "agents": ["fixture-agent"],
        "max_quorum": 2,
    }
    target = "workflow.step.dispatch"
    manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
    top["operations"] = {
        "review": {
            "kind": "command",
            "target": target,
            "effect": "workflow",
            "fixed": {"role": "registrar", "spec": "decision"},
            "input_schema": top["input_schema"],
        }
    }
    top["resources"]["decision"] = {
        "type": "object",
        "required": ["confirmed"],
        "properties": {"confirmed": {"type": "boolean"}},
        "additionalProperties": False,
    }
    top["interactions"] = [
        {"role": "reviewer", "actions": ["confirm"]},
        {"role": "approver", "actions": ["approve", "reject"]},
    ]
    target = package / "runtime/worker.mjs"
    script = target.read_text()
    baseline = script[: script.index("// Reuse the original reviewer")]
    worker = (ROOT / "tests/fixtures/intake/verify.mjs").read_text()
    mid = worker[
        worker.index(
            'handlers["intake-register.register"] = ({ input, state, receipt })'
        ) :
    ]
    middle = "intake-register.middle"
    top["dependencies"] = [{"service": middle, "version": 1}]
    leaf = manifest["services"][1]
    leaf["resources"] = {
        "execution_v1": {"version": 1, "effects": ["interaction", "complete"]}
    }
    leaf["interactions"] = top["interactions"]
    manifest["services"].append(
        {
            **leaf,
            "id": middle,
            "handler": middle,
            "dependencies": [{"service": leaf["id"], "version": 1}],
            "resources": {
                "execution_v1": {
                    "version": 1,
                    "effects": [
                        x
                        for x in top["resources"]["execution_v1"]["effects"]
                        if x not in ("file", "workflow")
                    ],
                }
            },
        }
    )
    manifest["runtime"]["handlers"][middle] = {}
    target.write_text(
        baseline
        + "\n"
        + worker
        + "\n"
        + mid.replace("intake-register.register", middle)
        + "\n"
        + mid.replace("intake-register.verify", middle)
        + """
const tree = handlers["intake-register.register"];
handlers["intake-register.register"] = args => {
  if(args.input.title==="deep")return tree(args);
  if(args.input.title==="frozen"){
    if(!args.state)return {state:{awaiting:true},effect:{kind:"workflow",operation:"review",input:args.input}};
    return {state:{},effect:{kind:"complete",files:[],result:args.receipt.delivery}};
  }
  if(args.input.title==="quorum"){
    if(!args.state)return {state:{review:true},effect:{kind:"interaction",role:"approver",quorum:2,actions:["approve","reject"],schema:{type:"object"},data:{}}};
    return {state:{},effect:{kind:"complete",files:[],result:{confirmed:args.receipt.action==="approve"}}};
  }
  if(args.input.title==="unregistered")return {state:{},effect:{kind:"workflow",operation:"untrusted",input:{}}};
  return verifyTitle(args);
};
"""
    )


def rotate(pool, package):
    script = """
import { generateKeyPair, signZip } from "./sdk/domain/lib/sign.mjs";
import fs from "node:fs";
const keys=generateKeyPair();
const signer={privateKeyPem:keys.privateKeyPem,keyId:"rotated",publisher:"isolated"};
fs.writeFileSync(process.argv[2],signZip(fs.readFileSync(process.argv[1]),signer).archive);
console.log(keys.publicKeyBase64);
"""
    rotated = pool.root / "rotated.zip"
    key = subprocess.check_output(
        ["node", "--input-type=module", "-e", script, package, rotated],
        text=True,
        cwd=ROOT,
    ).strip()
    return rotated, {
        "key_id": "rotated",
        "publisher": "isolated",
        "added_at": 2,
        "public_key": key,
    }


def strict(pool):
    package = pool.root / "source.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        package, customize=configure, delegated_review=True
    )
    digest = hashlib.sha256(package.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(package)})
    other, _ = _sign(pool)
    digest = pool.cfg["digest"]
    signed = Path(pool.cfg["packages"][digest])
    policy = pool.root / "withdrawals.json"
    policy.touch(mode=0o600)
    policy.write_text(json.dumps({"version": 1}))
    pool.cfg.update(
        agents={
            "registrar": {"principal": "fixture-agent", "model": "frozen", "tools": {}}
        },
        strict_trust=True,
        authorized_digests=[digest],
        withdrawals_file=str(policy),
        internal_services={
            f"intake-register.{name}": {"version": 1, "relay": ["reviewer"]}
            for name in ("middle", "verify")
        },
    )
    profile = pool.root / "profile.json"

    def run(archive, setting, *flags, failure=None):
        profile.write_text(json.dumps(setting))
        proc = subprocess.run(
            [
                "node",
                ROOT / "sdk/domain/cli/devdesk-domain.mjs",
                "preflight",
                archive,
                "--target",
                profile,
                "--host",
                pool.host,
                *flags,
            ],
            cwd=ROOT,
            text=True,
            capture_output=True,
            check=False,
        )
        if failure is not None:
            assert proc.returncode != 0 and failure in proc.stderr, proc.stderr[:1000]
            return None
        assert proc.returncode == 0, proc.stderr[:1000]
        return json.loads(proc.stdout)

    public = {
        k: pool.cfg[k]
        for k in (
            "service",
            "agents",
            "version",
            "trusted_keys",
            "internal_services",
            "authorized_digests",
            "strict_trust",
            "withdrawals_file",
        )
    }
    inventory = run(signed, public, "--inventory")["inventory"]
    assert len(inventory["services"]) == 3
    needs = sorted(
        {
            need
            for service in inventory["services"].values()
            for need in service["needs"]
        }
    )
    target = {
        "version": 1,
        "source": "fixture",
        "expires_at": int(time.time() * 1000) + 300000,
        "grants": needs,
    }
    pool.cfg["capability_snapshot"] = target
    public["capability_snapshot"] = target
    run(signed, {**public, "authorized_digests": []}, failure="digest_not_authorized")
    run(
        signed,
        {**public, "capability_snapshot": {**target, "expires_at": 1}},
        failure="expired_or_missing",
    )
    run(
        signed,
        {
            **public,
            "capability_snapshot": {
                **target,
                "deny": ["handler:intake-register.verify"],
            },
        },
        failure="missing_or_revoked_grant",
    )
    run(
        signed,
        {
            **public,
            "trusted_keys": [{**public["trusted_keys"][0], "public_key": other}],
        },
        failure="untrusted_release",
    )
    run(package, public, failure="untrusted_release")
    mutated = pool.root / "tampered.zip"
    mutated.write_bytes(signed.read_bytes() + b"changed")
    run(mutated, public, failure="digest_not_authorized")
    public["development_receipts"] = {
        "registrar": [
            {
                "digest": digest,
                "principal": "fixture-agent",
                "model": "frozen",
                "operation": "review",
                "input": {"title": "frozen"},
                "delivery": {"confirmed": True},
            }
        ]
    }
    rotated, key = rotate(pool, package)
    rollover = {
        **public,
        "trusted_keys": [*public["trusted_keys"], key],
        "authorized_digests": [
            digest,
            hashlib.sha256(rotated.read_bytes()).hexdigest(),
        ],
    }
    run(rotated, public, failure="untrusted_release")
    assert run(rotated, rollover)["checked"]
    assert run(signed, rollover)["checked"]
    run(signed, {**public, "internal_services": {}}, failure="nested_denied")
    assert run(signed, public)["checked"]
    token = secrets.token_hex(24)
    pool.cfg["tokens"][pool.tokens["worker"]] = {
        "role": "agent",
        "principal": "fixture-agent",
    }
    pool.tokens["second"] = token
    pool.cfg["tokens"][token] = {"principal": "approver-b", "role": "approver"}
    pool.tokens["same_owner"] = secrets.token_hex(24)
    pool.cfg["tokens"][pool.tokens["same_owner"]] = {
        "principal": "requester",
        "role": "approver",
    }
    binary = pool.root / "host"
    binary.write_text(
        "#!/bin/sh\nexport DEVDESK_EXECUTION_PROFILE="
        + shlex.quote(str(profile))
        + "\nexec "
        + shlex.quote(str(pool.host))
        + ' "$@"\n'
    )
    binary.chmod(0o700)
    pool.host = binary
    parity(pool)

    def submit(title):
        return pool.rpc(
            "submit",
            request_key=uid(),
            input={"title": title},
            interaction_mode="interactive",
        )["request_id"]

    def args(rid, q, action):
        return {
            "request_id": rid,
            "command_id": uid(),
            "interaction_id": q["interaction_id"],
            "revision": q["revision"],
            "action": action,
            "answer": {},
        }

    host, origin = start(pool.host, pool.root / "model-local", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        service = pool.cfg["service"]
        clients = grants(admin, {service: activate(admin, signed, service)})
        caller = clients["alice"][service]
        ticket = caller.rpc(
            "submit",
            request_key=uid(),
            input={"title": "frozen"},
            interaction_mode="interactive",
        )
        answer = wait(caller, ticket["request_id"], ["completed"])["result"]
    finally:
        stop(host)
    fixed = submit("frozen")
    pool.public_wait(fixed, "waiting_agent")
    claim = pool.rpc("agent.claim", "worker", request_id=fixed, command_id=uid())
    delivery = pool.rpc(
        "agent.deliver",
        "worker",
        request_id=fixed,
        command_id=uid(),
        round_id=claim["round_id"],
        grant=claim["grant"],
        delivery={"confirmed": True},
    )
    assert delivery["accepted"] and pool.wait(fixed, "completed")[
        "result"
    ] == answer == {"confirmed": True}
    deep = submit("deep")
    question = pool.wait(deep, "waiting_interaction")["interaction"]
    pool.start("control")
    pool.rpc("respond", "reviewer", **args(deep, question, "confirm"))
    assert pool.wait(deep, "completed")["result"]["confirmed"]
    document = pool.archive(deep)
    checkpoint = document["events"][-1]["checkpoint"]
    replay = pool.root / "checkpoint.json"

    def replayed(given):
        replay.write_text(json.dumps(given))
        return offline(pool.host, replay)

    report, error = replayed(document)
    assert report["result"] == "equal" and report["decided"] > 0, (error, report)
    report, _ = replayed(checkpoint)
    assert report["result"] == "facts_only" and report["verdict"]["action"] == "close"
    checkpoint["continuation"]["interpreter"] = "future"
    for given in (document, checkpoint):
        report, error = replayed(given)
        assert report is None and "incompatible_checkpoint" in error, (error, report)
    child = checkpoint["child"]
    assert child["adopted"] and child["child"]["adopted"]
    rid = submit("quorum")
    q = pool.wait(rid, "waiting_interaction")["interaction"]

    def signing_view(snapshot):
        assert snapshot["input"] is None and snapshot["files"] == [], snapshot
        assert (
            not {"progress", "handling", "pending", "result", "error"} & snapshot.keys()
        )
        assert snapshot["interaction"]["interaction_id"] == q["interaction_id"]

    rejected(pool, "get", "same_owner", "denied", request_id=rid)
    assert pool.rpc("approvals", "same_owner", request_id=rid)["items"] == []
    rejected(pool, "respond", "same_owner", "stale", **args(rid, q, "approve"))
    signing_view(pool.rpc("get", "approver", request_id=rid))
    inbox = pool.rpc("approvals", "approver")["items"]
    signing_view(next(item["request"] for item in inbox if item["request_id"] == rid))
    for event in pool.rpc("events", "approver", request_id=rid):
        assert (
            not {"input", "files", "checkpoint", "step", "node", "epoch"} & event.keys()
        )
    rejected(pool, "download", "approver", "denied", request_id=rid, file_id="original")
    vote = args(rid, q, "approve")
    first = pool.rpc("respond", "approver", **vote)
    signing_view(first)
    assert pool.rpc("respond", "approver", **vote) == first
    assert (
        first["status"] == "waiting_interaction"
        and first["interaction"]["remaining"] == 1
    )
    rejected(
        pool, "respond", "approver", "interaction_closed", **args(rid, q, "approve")
    )
    pool.rpc("respond", "second", **args(rid, q, "approve"))
    assert pool.wait(rid, "completed")["result"]["confirmed"]
    rejected(pool, "get", "approver", "denied", request_id=rid)
    assert pool.rpc("respond", "approver", **vote) == first
    # Revoking the first voter rejects the stale session, even for an exact
    # replay. A fresh voter cannot use that invalidated partial quorum.
    withdrawn = submit("quorum")
    task = pool.wait(withdrawn, "waiting_interaction")["interaction"]
    partial = args(withdrawn, task, "approve")
    pool.rpc("respond", "approver", **partial)
    post(
        pool.url,
        pool.tokens["admin"],
        "/rpc",
        {
            "method": "service.access.revoke",
            "params": dict(
                pool.scope,
                principal="approver",
                role="approver",
                expected_epoch=1,
                command_id=uid(),
            ),
        },
    )
    pool.start("control")
    for method in ("get", "events", "approvals"):
        rejected(pool, method, "approver", "denied", request_id=withdrawn)
    rejected(pool, "respond", "approver", "denied", **partial)
    rejected(pool, "respond", "approver", "denied", **vote)
    [blocked] = pool.rpc("approvals", "second", request_id=withdrawn)["items"]
    assert blocked["blocked"] == "approval_revoked" and not blocked["decisions"]
    rejected(
        pool,
        "respond",
        "second",
        "approval_revoked",
        **args(withdrawn, task, "approve"),
    )
    assert pool.rpc("get", request_id=withdrawn)["status"] == "waiting_interaction"
    pool.rpc("cancel", request_id=withdrawn, command_id=uid())
    denied = submit("unregistered")
    assert until(lambda: pool.rpc("get", request_id=denied)["status"] == "blocked")
    existing = submit("revoke")
    q = pool.wait(existing, "waiting_interaction")["interaction"]
    policy.write_text(json.dumps({"version": 1, "key_ids": ["fixture"]}))
    run(signed, rollover, failure="untrusted_release")
    assert run(rotated, rollover)["checked"]
    rejected(
        pool,
        "submit",
        "requester",
        "untrusted_release",
        request_key=uid(),
        input={"title": "withdrawn"},
    )
    rejected(
        pool, "respond", "reviewer", "untrusted_release", **args(existing, q, "confirm")
    )
    assert pool.rpc("get", request_id=existing)["status"] == "waiting_interaction"
    pool.cfg.update(recovery_only=True, packages={})
    pool.start("control")
    rejected(
        pool,
        "submit",
        "requester",
        "recovery_only",
        request_key=uid(),
        input={"title": "forbidden"},
    )
    assert pool.rpc("get", request_id=existing)["status"] == "waiting_interaction"
    pool.rpc("cancel", request_id=existing, command_id=uid())
    assert pool.rpc("get", request_id=existing)["status"] == "cancelled"
    (pool.out / "execution.json").write_text(
        json.dumps(
            {
                "digest": digest,
                "fixed_delivery": answer,
                "replayed": deep,
                "rotated_key": True,
                "recovery_only": True,
                "deep": deep,
                "quorum": rid,
                "revoked_vote": withdrawn,
                "inventory": inventory,
                "revoked": existing,
                "denied": denied,
                "authorized": True,
            },
            indent=2,
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with infrastructure(root, {}) as (name, cfg), Pool(root, cfg, args) as pool:
            pool.database = name
            strict(pool)
    again(args, STRICT)
