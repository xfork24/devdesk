"""A23. Offline copy of an unmerged PR solely for the independent repair drill.

Never rewrite a workflow, a candidate or a published archive. The only injected
fault is a real, independently committed mainline change to the local copy,
before merging. A stale PR cannot merge until the target has been refreshed.
"""

import json
import os
import re
import shutil
import sqlite3
import subprocess
from contextlib import closing

import engineering_trial as trial
import rsi_credentials
from engineering_approval import digest
from engineering_trial import load, write
from local_engineering_git import SAFE
from settlement_fault import BASE, REPAIR, snapshot
from settlement_trial import sha


def isolate_test_settings(target, *, source=BASE):
    """Exclude credentials and only their own setting versions from a cold copy."""
    if target != REPAIR / "host/data":
        from settlement_trial import HERE, REVIEW

        assert source in (HERE, BASE)
        assert target.parent.parent == REVIEW and target.parent.name.startswith(
            ("meter-", "fault-")
        )
        assert target.name == "data"
    else:
        assert source == BASE
    assert target.resolve() == target
    current = target / "core/global.sqlite3"
    assert current.resolve() == current and current.stat().st_nlink == 1
    assert not current.samefile(source / "host/data/core/global.sqlite3")
    assert not (target.parent / "ready.json").exists()
    before = sha(current)
    expected = {
        f"credentials.{h}." + ("" if h == "dsh" else h + "-") + "zai-coding-cn"
        for h in rsi_credentials.HARNESS
    }
    with closing(sqlite3.connect(current)) as db, db:
        keys = dict(db.execute("SELECT key,value FROM settings WHERE key LIKE 'cred%'"))
        assert {k for k in keys if k.startswith("credentials.")} == expected
        intents = set(keys) - expected
        assert intents and all(
            re.fullmatch(r"credential\.intent\.[a-f0-9]{64}", k) for k in intents
        )
        for k in expected:
            _, account = rsi_credentials.validate(json.loads(keys[k]), source / "host")
            assert account.startswith(k.split(".")[1] + "-")
        for k in keys:
            assert db.execute("DELETE FROM settings WHERE key=?", (k,)).rowcount == 1
            assert (
                db.execute(
                    "DELETE FROM resource_versions WHERE kind='setting' AND resource_id=?",
                    (k,),
                ).rowcount
                == 1
            )
    return {
        "file": "core/global.sqlite3",
        "field": "settings[key] and resource_versions[setting,key]",
        "excluded": {
            "credentials.*": len(expected),
            "credential.intent.*": len(intents),
        },
        "before": before,
        "after": sha(current),
    }


def domain_state(root, client):
    src, target = load(root / "sender.json"), load(root / "target.json")
    base = load(root / "launch.json")["execution_id"]
    (ticket,) = client.call("query.workflow_delegation", **src, root=base)["items"]
    assert ticket["value"]["status"] == "running"
    parts = {}
    for scope, run in [(src, base), (target, ticket["value"]["target_root"])]:
        view = client.call("query.workflow_instance", **scope, id=run, view="detail")
        assert view["record"]["id"] == view["runtime"]["root_instance_id"] == run
        parts[run] = {
            "scope": scope,
            "revision": view["record"]["revision"],
            "plan": view["runtime"]["active_plan_revision_id"],
            "steps": [
                {
                    key: step.get(key)
                    for key in ("step", "id", "status", "input_digest", "outputs")
                }
                for step in view["runtime"]["steps"]
            ],
        }
    return {"ticket": digest(ticket), "work": parts}


def restore_isolated_driver(folder, client, initial):
    """Only a pre-merge fault replica may return to the configured Rust driver."""
    from settlement_trial import REVIEW

    assert folder == folder.resolve() and folder != BASE
    if folder == REPAIR:
        data = REPAIR / "host/data"
    else:
        assert folder.parent == REVIEW and folder.name.startswith(
            ("fault-merge-", "fault-seal-")
        )
        data = folder / "data"
    assert client.call("query.workspace")["data_root"] == str(data / "core")
    assert (data / "core").resolve() == data / "core"
    assert not (data / "core/global.sqlite3").samefile(
        BASE / "host/data/core/global.sqlite3"
    )
    assert not (folder / "loopback/trial.git").samefile(BASE / "loopback/trial.git")
    assert load(BASE / "saved.json")["data"]["orchestration"]["mode"] == "rust"
    assert domain_state(BASE, client) == initial
    scope = load(BASE / "target.json")
    (root,) = [run for run, row in initial["work"].items() if row["scope"] == scope]
    (approval,) = [
        step for step in initial["work"][root]["steps"] if step["step"] == "approval"
    ]
    assert approval["status"] == "waiting_confirmation"
    driver = client.call("query.workflow_driver", **scope, id=root)["driver"]
    previous = driver["data"]
    if previous["mode"] == "rust":
        return
    saved = load(BASE / "automatic-handoff.json")
    assert driver == saved and previous["mode"] == "agent-workflow"
    assert previous["origin"]["kind"] == "driver" and previous["recovery_execution_id"]
    view = client.call("query.workflow_instance", **scope, id=root, view="detail")
    command = {
        **scope,
        "target": root,
        "expected_revision": view["record"]["revision"],
        "command_id": "fault-only-restore-" + digest(driver),
        "payload": {
            "mode": "rust",
            "expected_driver_epoch": previous["epoch"],
            "plan_revision_id": view["runtime"]["active_plan_revision_id"],
            "control_version": view["runtime"]["control_version"],
        },
    }
    write(folder / "driver-before.json", {"driver": driver, "command": command})
    receipt = client.call("workflow.driver.select", **command)
    after = client.call("query.workflow_driver", **scope, id=root)["driver"]
    assert after["data"] == receipt["driver"] and after["data"]["mode"] == "rust"
    assert after["data"]["epoch"] == previous["epoch"] + 1
    assert after["data"]["controller_id"] is None
    final = domain_state(BASE, client)
    assert final == initial
    write(
        folder / "driver-after.json",
        {"receipt": receipt, "driver": after, "unchanged_work": final},
    )


def copy_before_pr(token):
    assert re.fullmatch(r"[0-9a-f]{64}", token)
    assert load(BASE / "candidate-proof.json")["request"] == token
    assert digest(load(BASE / "approvals" / (token + ".json"))) == token
    assert REPAIR.resolve() == REPAIR and not REPAIR.exists()
    assert BASE != REPAIR and BASE.resolve() == BASE
    trial.HOST = BASE / "host"
    client = trial.connect()
    original = domain_state(BASE, client)
    REPAIR.mkdir(mode=0o700)
    snapshot(REPAIR, repair=True)
    assert domain_state(BASE, client) == original
    write(REPAIR / "before.json", original)
    for name in (
        "target.json",
        "sender.json",
        "launch.json",
        "saved.json",
        "discovery.json",
        "fixtures.json",
        "unimplemented.json",
        "candidate-proof.json",
        "host/active.json",
        "host/sources.json",
        "host/release.json",
        "host/publisher.ed25519.pub",
        "host/publisher.ed25519.pem",
    ):
        path = BASE / name
        assert path.is_file() and path.resolve() == path
        shutil.copyfile(path, REPAIR / name)
    for directory in ("samples/public", "approvals"):
        src = BASE / directory
        assert not any(p.is_symlink() for p in src.rglob("*"))
        shutil.copytree(src, REPAIR / directory)
    assert not (REPAIR / "host/data/core/credentials").exists()
    # The launcher requires a seed directory when resuming, but Git itself
    # uses only the separately copied bare repository.
    assert not any(p.is_symlink() for p in (BASE / "seed").rglob("*"))
    shutil.copytree(BASE / "seed", REPAIR / "seed")
    assert not (REPAIR / "seed/.git/objects/info/alternates").exists()
    assert not (REPAIR / "seed/.git").is_symlink()
    print("Disconnected backup ready", REPAIR.name, digest(original))


def git(*args):
    bare = REPAIR / "loopback/trial.git"
    assert bare.resolve() == bare and not (bare / "objects/info/alternates").exists()
    return subprocess.check_output(
        ["git", "--git-dir", str(bare), *args],
        env={**os.environ, **SAFE, "GIT_ALLOW_PROTOCOL": "file"},
        text=True,
    ).strip()


def introduce_fault():
    """Separately authored local maintenance before PR merge. No remote writes."""
    assert trial.HOST == REPAIR / "host" and not (REPAIR / "fault.json").exists()
    old = load(REPAIR / "before.json")
    host = trial.connect()
    assert domain_state(REPAIR, host) == old
    restore_isolated_driver(REPAIR, host, old)
    before = git("rev-parse", "main")
    assert before == load(REPAIR / "discovery.json")["revision"]
    root = REPAIR / "isolated-maintenance"
    assert root.resolve() == root and not root.exists()
    env = {**os.environ, **SAFE, "GIT_ALLOW_PROTOCOL": "file"}
    subprocess.run(
        [
            "git",
            "clone",
            "--no-hardlinks",
            "--single-branch",
            "--branch",
            "main",
            str(REPAIR / "loopback/trial.git"),
            str(root),
        ],
        env=env,
        check=True,
    )

    def local(*args):
        return subprocess.check_output(
            [
                "git",
                "-C",
                str(root),
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "user.name=Isolated Fault Drill",
                "-c",
                "user.email=synthetic@localhost",
                "-c",
                "commit.gpgSign=false",
                *args,
            ],
            env=env,
            text=True,
        ).strip()

    worker = root / "runtime/worker.mjs"
    assert worker.resolve() == worker
    assert sha(worker) == load(REPAIR / "unimplemented.json")["worker"]
    old_text = worker.read_text()
    needle = "settled: groups.map("
    assert old_text.count(needle) == 1
    worker.write_text(old_text.replace(needle, "settled: groups.slice(0, 12).map("))
    patch = local("diff", "--", "runtime/worker.mjs")
    assert local("diff", "--name-only") == "runtime/worker.mjs"
    local(
        "commit",
        "-m",
        "A23 isolated maintenance fault before merge",
        "--",
        "runtime/worker.mjs",
    )
    after = local("rev-parse", "HEAD")
    assert local("rev-parse", "HEAD^") == before
    assert local("remote", "get-url", "origin") == str(REPAIR / "loopback/trial.git")
    local("push", "origin", after + ":refs/heads/main")
    assert git("rev-parse", "main") == after
    write(
        REPAIR / "fault.json",
        {"from": before, "to": after, "patch": patch, "source": digest(old)},
    )
    print("Isolated pre-merge target changed", before, after)
