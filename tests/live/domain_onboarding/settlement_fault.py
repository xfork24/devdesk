"""Crash probes for the fixed, synthetic J2 receiver, never the scoring Host.

Run once per fault from a separately reviewed, quiescent final PR snapshot.
Only the backup is operated. No agent session state, model credentials, host
tokens or external Git remotes are mounted in the disposable process.
"""

import argparse
import os
import re
import secrets
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

import engineering_trial as trial
from engineering_trial import load, write
from local_engineering_git import install
from settlement_trial import HERE, REVIEW, sha

BASE = HERE.with_name("p5-j2-fixed-20261214")
REPAIR = HERE.with_name("p5-j2-fixed-2026121401")


def database(original, path):
    assert original.is_file() and not original.is_symlink() and not path.exists()
    with (
        sqlite3.connect(original.as_uri() + "?mode=ro", uri=True) as src,
        sqlite3.connect(path) as dst,
    ):
        src.backup(dst)
        assert dst.execute("PRAGMA integrity_check").fetchone() == ("ok",)
    dst.close()
    src.close()


def snapshot(root, *, check=False, repair=False):
    """Backup data stores only, excluding private sessions and transient locks."""
    assert BASE.resolve() == BASE and not BASE.stat().st_mode & 0o077
    assert root.resolve() == root and not root.stat().st_mode & 0o077
    if repair:
        assert root == REPAIR and not check
    else:
        assert root.parent == REVIEW.resolve() and root.name.startswith("fault-")
    origin = BASE / "host/data"
    target = root / ("host/data" if repair else "data")
    assert not target.exists()
    (target / "core").mkdir(parents=True, mode=0o700)

    def copied(name):
        src = origin / name
        dst = target / name
        if not src.exists():
            return
        assert src.resolve() == src
        if src.is_dir():
            # Copy only explicitly enumerated artifact and repository trees.
            assert not any(p.is_symlink() for p in src.rglob("*"))
            shutil.copytree(src, dst)
        elif src.name.endswith(".sqlite3"):
            database(src, dst)
        else:
            shutil.copyfile(src, dst)

    for name in (
        ".devdesk-dataset",
        "domain-packages.sqlite3",
        "global.sqlite3",
        "github-publication-policy.json",
    ):
        copied("core/" + name)
    projects = [("software-development", load(BASE / "target.json"))]
    from settlement_repair import isolate_test_settings

    changes = [isolate_test_settings(target)]
    if repair:
        (root / "host").chmod(0o700)
    if not check:
        projects.append((trial.DOMAIN, load(BASE / "sender.json")))
    for name, scope in projects:
        project = scope["project_id"]
        assert re.fullmatch(r"[a-f0-9-]{36}", project)
        folder = Path(name) / "projects" / project
        dest = target / folder
        (dest / "execution").mkdir(parents=True, mode=0o700)
        copied(Path(name) / ".devdesk-domain-storage")
        marker = target / name / ".devdesk-domain-storage"
        assert load(marker) == {"host_root": str(origin), "package_id": name}
        changes.append(
            {
                "file": str(marker.relative_to(target)),
                "field": "host_root",
                "before": sha(marker),
            }
        )
        write(marker, {"host_root": str(target), "package_id": name})
        changes[-1]["after"] = sha(marker)
        for file in (
            ".devdesk-dataset",
            "project.sqlite3",
            "artifacts",
            "payloads",
            "repository",
            "execution/git-operations",
            "execution/worktrees",
        ):
            copied(folder / file)
        # Worktree markers are Git's local relocation metadata. Do not let Git
        # discover the original worktree. No receipt, input or SQL row is edited.
        for marker in [
            *(dest / "repository/worktrees").glob("*/gitdir"),
            *(dest / "execution/worktrees").rglob(".git"),
        ]:
            if marker.is_file():
                assert str(origin) in marker.read_text()
                changes.append(
                    {
                        "file": str(marker.relative_to(target)),
                        "field": "gitdir",
                        "before": sha(marker),
                    }
                )
                marker.write_text(marker.read_text().replace(str(origin), str(target)))
                changes[-1]["after"] = sha(marker)
        assert not (dest / "execution/sessions").exists()
        assert not (dest / "repository/objects/info/alternates").exists()
        assert not (dest / "repository/.git").exists()
    # The domain registry records absolute storage roots, so the detached backup's
    # storage pointer must be rebased BEFORE opening it. The public configure
    # operation affects future projects only. No workflow table is updated.
    registry = target / "core/domain-packages.sqlite3"
    assert registry.resolve().is_relative_to(root) and not registry.samefile(
        origin / "core/domain-packages.sqlite3"
    )
    changes.append(
        {
            "file": "core/domain-packages.sqlite3",
            "field": "domain_project_storage.data_root",
            "before": sha(registry),
        }
    )
    with sqlite3.connect(registry) as db:
        before = dict(
            db.execute("SELECT project,data_root FROM domain_project_storage")
        )
        assert before == {
            scope["project_id"]: str(origin / name) for name, scope in projects
        }
        assert not db.execute(
            "SELECT * FROM domain_storage WHERE data_root IS NOT NULL"
        ).fetchall()
        for project, old in before.items():
            new = target / Path(old).relative_to(origin)
            assert new.resolve(strict=True).is_relative_to(root)
            assert (
                db.execute(
                    "UPDATE domain_project_storage SET data_root=? WHERE project=? AND data_root=?",
                    (str(new), project, old),
                ).rowcount
                == 1
            )
        after = dict(db.execute("SELECT project,data_root FROM domain_project_storage"))
    db.close()
    changes[-1]["after"] = sha(registry)
    write(
        root / "offline-relocation.json",
        {"paths_before": before, "paths_after": after, "relocated": changes},
    )
    original = BASE / "loopback/trial.git"
    assert original.resolve() == original and not any(
        p.is_symlink() for p in original.rglob("*")
    )
    assert not (original / "objects/info/alternates").exists()
    shutil.copytree(original, root / "loopback/trial.git")
    if (BASE / "pulls.json").is_file():
        shutil.copyfile(BASE / "pulls.json", root / "pulls.json")
    assert not (target / "core/credentials").exists()


@contextmanager
def replica(root, logfile):
    """Private bootstrap with a new access token and no model login."""
    from trial import Client

    host = Path(os.environ["P5_HOST"]).resolve()
    assert sha(host) == load(BASE / "host/ready.json")["host_sha256"]
    token = secrets.token_urlsafe(32)
    socket = os.environ["DOCKER_HOST"]
    assert socket.startswith("unix:///")
    env = {
        "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
        "HOME": str(root),
        "TMPDIR": str(root),
        "LANG": "en_US.UTF-8",
        "DEVDESK_ACCESS_TOKEN": token,
        "DEVDESK_GITHUB_LOCAL_AUTH": "cli",
        "DEVDESK_PYTHON": sys.executable,
        "DEVDESK_SDK": os.environ["P5_SDK"],
        "DOCKER_HOST": socket,
    }
    # This issuer was generated for this one fixed trial, not an account login.
    sign = root / "publisher.ed25519.pem"
    assert sign.is_file() and not sign.is_symlink()
    env["DEVDESK_DOMAIN_SIGN_KEY"] = str(sign)
    path = root / logfile
    with path.open("x") as log:
        proc = subprocess.Popen(
            [host, "--host", "127.0.0.1", "--port", "0", "--data", root / "data"],
            env=env,
            stdout=log,
            stderr=log,
            stdin=subprocess.DEVNULL,
            cwd=root,
        )
        try:
            deadline = time.monotonic() + 60
            while proc.poll() is None and time.monotonic() < deadline:
                addr = re.search(r"http://127\.0\.0\.1:[1-9]\d*", path.read_text())
                if addr:
                    client = Client(addr.group(), token, timeout=90)
                    assert client.call("query.workspace")["data_root"] == str(
                        root / "data/core"
                    )
                    workspace = client.call(
                        "query.workspace", **load(BASE / "target.json")
                    )
                    assert (
                        workspace["active_project"]["title"]
                        == "Synthetic construction package"
                    )
                    yield proc, client
                    return
                time.sleep(0.2)
            raise RuntimeError("Disposable Host did not start")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=12)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=6)


def run(action, token=None, opinion=None, risk_path=None):
    assert __debug__
    os.umask(0o077)
    check = action == "check"
    if check:
        assert not (BASE / "launch.json").exists()
    else:
        from settlement_repair import domain_state, restore_isolated_driver

        assert re.fullmatch(r"[0-9a-f]{64}", token or "")
        assert opinion and len(opinion.strip()) >= 18
        assert load(BASE / "candidate-proof.json")["request"] == token
        assert (BASE / "approvals" / (token + ".json")).is_file()
        trial.HOST = BASE / "host"
        original = trial.connect()
        initial = domain_state(BASE, original)
    root = Path(tempfile.mkdtemp(prefix="fault-" + action + "-", dir=REVIEW))
    snapshot(root, check=check)
    daemon = install(root, None)
    key = root / "publisher.ed25519.pem"
    try:
        assert (
            BASE / "host/publisher.ed25519.pem"
        ).resolve() == BASE / "host/publisher.ed25519.pem"
        shutil.copyfile(BASE / "host/publisher.ed25519.pem", key)
        if not check:
            import settlement_cut

            settlement_cut.instrument(root, action)
        with replica(root, "before.log") as (proc, client):
            print("Replica ready", root, flush=True)
            if check:
                assert not (BASE / "launch.json").exists()
                target = load(BASE / "target.json")
                discovery = client.call("query.project_test_configuration", **target)
                assert (
                    discovery["revision"] == load(BASE / "discovery.json")["revision"]
                )
                write(
                    root / "controls.json",
                    {"project": target, "revision": discovery["revision"]},
                )
                return
            assert domain_state(BASE, original) == initial
            restore_isolated_driver(root, client, initial)
            before = settlement_cut.cut(
                root, proc, client, action, token, opinion, risk_path
            )
        with replica(root, "restarted.log") as (_, client):
            settlement_cut.recovered(root, client, before)
        assert domain_state(BASE, original) == initial
    finally:
        key.unlink(missing_ok=True)
        daemon.terminate()
        daemon.wait(timeout=12)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("check", "merge", "seal"))
    parser.add_argument("--token")
    parser.add_argument("--opinion")
    parser.add_argument("--acknowledgements", type=Path)
    args = parser.parse_args()
    run(args.action, args.token, args.opinion, args.acknowledgements)
