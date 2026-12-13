"""Confirm an actually reviewed analyst version as the delegated principal, then compile it."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time

from client import Client
from delivery_target import stop_probe_host


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--review", type=Path, required=True)
    args = parser.parse_args()
    root = args.directory.resolve()
    context = json.loads((root / "context.json").read_text())
    reviewed = json.loads((root / "latest-rules.json").read_text())
    review = json.loads(args.review.read_text())
    assert review["actual_actor"] == "Codex" and review["user_delegated"] is True
    assert review["approved_digest"] == reviewed["digest"]
    assert not reviewed["basis"]["rules"]["issues"]
    private = root / ".identities"
    private.mkdir(mode=0o700, exist_ok=True)
    keyfile = private / "delegate.key"
    if not keyfile.exists():
        keyfile.write_text(secrets.token_hex(32))
        keyfile.chmod(0o600)
    key = keyfile.read_text()
    policy = private / "principals.json"
    now = int(time.time() * 1000)
    if not policy.exists():
        save(policy, {"revision": 1, "subjects": [{
        "subject_id": "codex-delegated-by-hengliu",
        "key_sha256": hashlib.sha256(key.encode()).hexdigest(),
        "grant": {"project_id": context["project"], "role": "approver", "version": 1},
        "membership": {"id": "roadmap-business-delegation", "organization_id": "acceptance",
                       "team_id": "agent-teams-roadmap", "position_id": "delegated-reviewer",
                       "source": "user-chat-delegation-20261213", "starts_at": now,
                       "expires_at": now + 86400000}}]})
    policy.chmod(0o600)
    log = root / f"compile-host-{time.time_ns()}.log"
    child = None
    try:
        with log.open("w") as stream:
            child = subprocess.Popen([str(args.host.resolve()), "--data", str(root / "data"), "--port", "0"],
                                     env={**os.environ, "DEVDESK_PRINCIPALS_FILE": str(policy)},
                                     stdout=stream, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            origins = [line for line in log.read_text().splitlines() if line.startswith("http://127.0.0.1:")]
            if origins:
                break
            assert child.poll() is None, "Compiler Host exited; inspect retained log"
            time.sleep(.1)
        else:
            raise TimeoutError("Compiler Host startup")
        previous = os.environ.get("DEVDESK_VERIFY_ACCESS_TOKEN")
        os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = key
        try:
            client = Client(origins[0], project=context["project"])
        finally:
            if previous is None:
                os.environ.pop("DEVDESK_VERIFY_ACCESS_TOKEN", None)
            else:
                os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = previous
        current = client.rpc("query.discussion_rules", {"id": context["session"]})
        assert current["basis"] == reviewed["basis"] and current["digest"] == reviewed["digest"]
        if current["confirmation"] is None:
            result = client.command("conversation.confirm_rules", context["session"], current["revision"],
                                    {"digest": current["digest"]}, command_id="delegated-rules-" + current["digest"])
            save(root / "delegated-confirmation.json", {"actual_actor": "Codex", "user_delegated": True,
                 "review_sha256": hashlib.sha256(args.review.read_bytes()).hexdigest(), "result": result})
        else:
            assert current["confirmation"]["subject_id"] == "codex-delegated-by-hengliu"
            assert (root / "delegated-confirmation.json").is_file()
        command = ["node", str(args.sdk.resolve() / "cli/devdesk-domain.mjs"), "compile-rules", context["session"],
                   "--project", context["project"], "--digest", current["digest"], "--url", origins[0],
                   "--out", str(root / "compiled")]
        with (root / f"compile-{time.time_ns()}.log").open("w") as stream:
            subprocess.run(command, env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": key,
                           "DEVDESK_PYTHON": sys.executable},
                           stdout=stream, stderr=subprocess.STDOUT, check=True)
        print(json.dumps({"compiled": str(root / "compiled"), "digest": current["digest"],
                          "subject_id": "codex-delegated-by-hengliu"}))
    finally:
        stop_probe_host(child, None)


if __name__ == "__main__":
    main()
