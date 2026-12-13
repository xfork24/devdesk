"""Resolve one reviewed request under an explicit, recorded user delegation."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import time

from client import Client
from delivery_target import install_probe_auth, stop_probe_host


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("request", type=Path)
    parser.add_argument("--opinion", required=True)
    parser.add_argument("--auth", type=Path, required=True)
    parser.add_argument("--delegation", type=Path, required=True)
    parser.add_argument("--reject", action="store_true")
    parser.add_argument("--origin", help="Use the already running acceptance Host without starting or stopping it")
    args = parser.parse_args()
    root = args.directory.resolve()
    context = json.loads((root / "context.json").read_text())
    saved = json.loads(args.request.read_text())["request"]
    delegation = json.loads(args.delegation.read_text())
    assert delegation["authorized"] is True and delegation["actual_actor"] == "Codex"
    assert delegation["project"] == context["project"] and delegation["root"] == context["root"]
    private = root / ".identities"
    private.mkdir(exist_ok=True, mode=0o700)
    private.chmod(0o700)
    keyfile = private / "delegate.key"
    if not keyfile.exists():
        with keyfile.open("x") as stream:
            keyfile.chmod(0o600)
            stream.write(secrets.token_hex(32))
    key = keyfile.read_text()
    policy = private / "principals.json"
    if not policy.exists():
        now = int(time.time() * 1000)
        policy.write_text(json.dumps({"revision": 1, "subjects": [{
            "subject_id": "codex-delegated-by-hengliu",
            "key_sha256": hashlib.sha256(key.encode()).hexdigest(),
            "grant": {"project_id": context["project"], "role": "approver", "version": 1},
            "membership": {"id": "roadmap-acceptance-delegation", "organization_id": "acceptance",
                           "team_id": "agent-teams-roadmap", "position_id": "delegated-reviewer",
                           "source": "user-chat-delegation-20261213", "starts_at": now,
                           "expires_at": now + 86400000},
        }]}, indent=2) + "\n")
        policy.chmod(0o600)
    for material in saved["data"]["request"]["interaction"]["materials"]:
        assert (root / ("reviewed-" + material["output_id"] + ".json")).is_file()
    env = {**os.environ, "DEVDESK_PRINCIPALS_FILE": str(policy)}
    credentials = subprocess.run(
        ["git", "-c", "credential.helper=", "-c", "credential.helper=osxkeychain", "credential", "fill"],
        input="protocol=https\nhost=github.com\n\n", text=True, capture_output=True, check=True,
        env={**env, "GIT_TERMINAL_PROMPT": "0"})
    env.update(GH_TOKEN=dict(line.split("=", 1) for line in credentials.stdout.splitlines() if "=" in line)["password"],
               GH_PROMPT_DISABLED="1", DEVDESK_GITHUB_LOCAL_AUTH="environment")
    cleanup = None
    child = None
    try:
        if args.origin:
            origins = [args.origin]
        else:
            cleanup = install_probe_auth(root / "data", args.auth.resolve())
            log = root / ("delegated-signing-" + str(time.time_ns()) + ".log")
            with log.open("w") as stream:
                child = subprocess.Popen([str(root / "devdesk-host"), "--data", str(root / "data"), "--port", "0"],
                                         env=env, stdout=stream, stderr=subprocess.STDOUT)
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                origins = [line for line in log.read_text().splitlines() if line.startswith("http://127.0.0.1:")]
                if origins:
                    break
                assert child.poll() is None, "Signing Host exited; inspect its retained log"
                time.sleep(.1)
            else:
                raise TimeoutError("Signing Host startup")
        owner = Client(origins[0], project=context["project"], domain_epoch=context["domain_epoch"])
        current = next(row for row in owner.rpc("query.orchestration", {"root_instance_id": context["root"]})["decisions"]
                       if row["id"] == saved["id"])
        assert current["data"]["status"] == "pending"
        assert current["data"]["request"] == saved["data"]["request"], "Review basis changed"
        materials = []
        for material in saved["data"]["request"]["interaction"]["materials"]:
            expected = json.loads((root / ("reviewed-" + material["output_id"] + ".json")).read_text())
            rows = owner.rpc("workflow.outputs.read", {"id": material["instance_id"], "ids": [material["output_id"]]})["outputs"]
            actual = next(row for row in rows if row["id"] == material["output_id"])["data"]
            assert actual["value"] == expected["value"] and actual["execution_id"] == expected["execution_id"]
            materials.append({"output": material["output_id"], "value_digest": hashlib.sha256(
                json.dumps(actual["value"], sort_keys=True, ensure_ascii=False, separators=(",", ":")).encode()).hexdigest()})
        previous = os.environ.get("DEVDESK_VERIFY_ACCESS_TOKEN")
        os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = key
        try:
            signer = Client(origins[0], project=context["project"], domain_epoch=context["domain_epoch"])
        finally:
            if previous is None:
                os.environ.pop("DEVDESK_VERIFY_ACCESS_TOKEN", None)
            else:
                os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = previous
        reason = "用户授权的 Codex 代理确认；依据本轮明确委托。" + args.opinion
        command_id = "delegated-" + hashlib.sha256((saved["id"] + reason).encode()).hexdigest()
        deadline = time.monotonic() + 120
        while True:
            try:
                result = signer.command("workflow.decision.resolve", saved["id"], current["revision"],
                                        {"approved": not args.reject, "reason": reason}, command_id=command_id)
                break
            except RuntimeError as error:
                if ": storage_busy:" not in str(error) or time.monotonic() >= deadline:
                    raise
                # Replay the identical command and review revision; never rebase
                # a decision onto newer material after an OCC conflict.
                time.sleep(.5)
        receipt = {"actual_actor": "Codex", "subject_id": "codex-delegated-by-hengliu", "user_delegated": True,
                   "request": saved["id"], "request_revision": current["revision"], "materials": materials,
                   "opinion": args.opinion, "approved": not args.reject, "result": result,
                   "delegation_sha256": hashlib.sha256(args.delegation.read_bytes()).hexdigest()}
        path = root / (saved["id"] + "-delegated-signature.json")
        with path.open("x") as stream:
            json.dump(receipt, stream, ensure_ascii=False, indent=2)
        print("Recorded delegated decision", saved["id"], result["status"])
    finally:
        stop_probe_host(child, cleanup)


if __name__ == "__main__":
    main()
