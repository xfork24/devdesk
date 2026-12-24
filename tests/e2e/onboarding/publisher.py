"""Where a run publishes: the account, and a repository name no earlier run has used.

The names are kept beside the signing keys, because a run's own folder may be deleted
while its repository stays on GitHub.
"""
import json
import re
import subprocess
import urllib.request
from pathlib import Path

import scenario
from host import KEYS

LEDGER = Path(KEYS, "repositories.json")


def ledger():
    return json.loads(LEDGER.read_text()) if LEDGER.exists() else {}


def keep(**changes):
    LEDGER.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    LEDGER.write_text(json.dumps({**ledger(), **changes}, ensure_ascii=False, indent=2) + "\n")


def owner():
    """The account this checkout is pushed to."""
    remote = subprocess.run(["git", "remote", "get-url", "origin"], cwd=scenario.ROOT, capture_output=True, text=True, check=False).stdout
    found = re.search(r"github\.com[:/]([^/]+)/", remote)
    if not found:
        raise SystemExit("看不出发布账号，请用 --repository OWNER/NAME 指定仓库")
    return found.group(1)


def account_id(login):
    """The numeric GitHub id of an account, looked up once."""
    known = ledger().get("accounts") or {}
    if login not in known:
        try:
            with urllib.request.urlopen(f"https://api.github.com/users/{login}", timeout=20) as reply:
                known = {**known, login: json.loads(reply.read())["id"]}
        except (OSError, ValueError, KeyError) as error:
            raise SystemExit(f"查不到 {login} 的 GitHub 数字编号（{error}），请用 --actor-id 指定") from error
        keep(accounts=known)
    return known[login]


def used():
    runs = [json.loads(path.read_text())["repository"] for path in scenario.RUNS.glob("*/run.json")]
    return {*runs, *(ledger().get("repositories") or [])}


def next_repository(name, login):
    """`OWNER/nameN`, one above every number used so far. The first runs were called `name` and `name-2`."""
    pattern = re.compile(re.escape(f"{login}/{name}") + r"-?(\d*)")
    taken = [int(found.group(1) or 1) for item in used() if (found := pattern.fullmatch(item))]
    return f"{login}/{name}{max(taken, default=0) + 1}"


def reserve(repository):
    keep(repositories=sorted({*(ledger().get("repositories") or []), repository}))
