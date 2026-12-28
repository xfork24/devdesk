"""D14. Run the same model on both Hosts. Stop at the independent signoff gate."""

import argparse
import hashlib
import json
import shlex
import tempfile
import time
from pathlib import Path

from domain_model_contract import build, run_cli
from domain_runtime import ROOT, infrastructure
from domain_services import Client, External, activate, start, stop, uid, wait
from runtime_candidate import payload
from runtime_execution import rotate
from runtime_pool import Pool

SERVICE = "dispatch.prepare"
MODEL = ROOT / "tests/fixtures/domain-models/dispatch-review.json"


def exercise(caller):
    submission = {
        "request_key": uid(),
        "input": {"sample": "S-12"},
        "interaction_mode": "interactive",
    }
    first = caller.rpc("submit", **submission)["request_id"]
    pending = ["waiting_interaction"]
    question = wait(caller, first, pending)["interaction"]
    assert question["role"] == "requester" and question["actions"] == ["confirm"]
    caller.rpc("cancel", request_id=first, command_id=uid())
    wait(caller, first, ["cancelled"])
    assert caller.rpc("submit", **submission)["request_id"] == first
    submission["request_key"] = uid()
    rid = caller.rpc("submit", **submission)["request_id"]
    assert first != rid
    question = wait(caller, rid, pending)["interaction"]
    caller.rpc(
        "respond",
        request_id=rid,
        command_id=uid(),
        interaction_id=question["interaction_id"],
        revision=question["revision"],
        action="confirm",
        answer={"site": "A-2"},
    )
    gate = wait(caller, rid, pending)["interaction"]
    assert gate["interaction_id"] != question["interaction_id"]
    assert gate["role"] == "approver" and sorted(gate["actions"]) == [
        "approve",
        "reject",
    ]
    data = gate["data"]
    expected = b'{"sample":"S-12","site":"A-2"}'
    assert data["file_id"] and data["proposal"] == json.loads(expected)
    assert data["sha256"] == hashlib.sha256(expected).hexdigest()
    return {"cancelled": first, "awaiting_signoff": rid, "draft": data["sha256"]}


def prepare(pool):
    root = pool.root
    # Ephemeral test package signing key. No approval identity or vote is used.
    source = Path(pool.cfg["packages"][pool.cfg["digest"]])
    signed, key = rotate(pool, source)
    assert payload(source) == payload(signed)
    digest = hashlib.sha256(signed.read_bytes()).hexdigest()
    policy = root / "withdrawals.json"
    policy.touch(mode=0o600)
    policy.write_text('{"version":1}')
    profile = {
        "service": SERVICE,
        "version": 1,
        "strict_trust": True,
        "trusted_keys": [key],
        "authorized_digests": [digest],
        "withdrawals_file": str(policy),
        "capability_snapshot": {
            "source": "fixture",
            "version": 1,
            "expires_at": int(time.time() * 1000) + 300000,
            "grants": [
                "effects:complete",
                "effects:fail",
                "effects:file",
                "quorum:1",
                "effects:interaction",
                "handler:dispatch.prepare.process",
                "interaction:approver",
                "interaction:approver:approve",
                "interaction:approver:reject",
                "interaction:requester",
                "interaction:requester:confirm",
            ],
        },
    }
    path = root / "profile.json"
    path.write_text(json.dumps(profile))
    checked = json.loads(
        run_cli(
            pool.sdk,
            "preflight",
            signed,
            "--target",
            path,
            "--host",
            pool.host,
            cwd=root,
        )
    )
    assert checked["checked"] and checked["digest"] == digest
    pool.cfg.update(
        profile, digest=digest, packages={digest: str(signed)}, lease_ms=30000
    )
    return signed, path


def development(pool, signed, path):
    launcher = pool.root / "launch-development"
    launcher.write_text(
        "#!/bin/sh\n"
        f"export DEVDESK_EXECUTION_PROFILE={shlex.quote(str(path))}\n"
        f'exec {shlex.quote(str(pool.host))} "$@"\n'
    )
    launcher.chmod(0o700)
    proc, origin = start(launcher, pool.root / "dev", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        ctx = activate(admin, signed, SERVICE)
        grant = admin.call(
            "service.grant", **ctx, source="site", subject="alice", role="requester"
        )
        return exercise(External(origin, ctx, grant["token"]))
    finally:
        stop(proc)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "review.json").unlink(missing_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        sdk = ROOT / "sdk/domain"
        source, args.report = build(sdk, MODEL, root, "dispatch")
        run_cli(sdk, "test", source, cwd=root)
        with (
            infrastructure(root) as (_, cfg),
            Pool(root, cfg, args, service=SERVICE) as pool,
        ):
            signed, profile = prepare(pool)
            report = {
                "digest": pool.cfg["digest"],
                "unsigned": hashlib.sha256(args.report.read_bytes()).hexdigest(),
            }
            pool.start("control")
            pool.start("runtime")
            report["cluster"] = exercise(
                External(pool.url, pool.scope, pool.tokens["requester"])
            )
            report["development"] = development(pool, signed, profile)
            result = json.dumps(report, indent=2)
            (pool.out / "review.json").write_text(result + "\n")
            print(result)


if __name__ == "__main__":
    main()
