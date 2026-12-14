"""Replay usage from a stopped trial's cold copy through a separate release.

No model credentials, live sessions, Git data, user files, environment or
publisher keys are imported. The replica has a fresh loopback access token.
Only query calls are allowed. Keep the original receipt alongside the replay.
"""

import argparse
import os
import re
import secrets
import shutil
import sqlite3
import subprocess
import tempfile
import time
from contextlib import closing
from pathlib import Path

from engineering_approval import digest
from engineering_trial import load, write
from settlement_fault import BASE, database
from settlement_metrics import compare, read
from settlement_repair import isolate_test_settings
from settlement_trial import HERE, REVIEW, sha


def capture(source):
    arms = ["fixed"] if source == BASE else ["intake", "auto"]
    rows = {a: read(a, capture=True) for a in arms}
    for r in rows.values():
        assert all(t["finished"] for t in r["all"]["order"])
        assert all(v == ["ledger.provider"] for v in r["mismatches"].values())
    facts = {"pid": load(source / "host/ready.json")["pid"], "rows": rows}
    path = REVIEW / ("capture-" + source.name + "-" + digest(facts)[:12] + ".json")
    write(path, facts)
    print(path.name)


def load_capture(name):
    assert Path(name).name == name
    result = load(REVIEW / name)
    (source,) = [
        s
        for s in (HERE, BASE)
        if name == "capture-" + s.name + "-" + digest(result)[:12] + ".json"
    ]
    return source, result


def cold_copy(name):
    source, original = load_capture(name)
    assert source.resolve() == source and not source.stat().st_mode & 0o077
    assert not (source / "host/ready.json").exists()
    try:
        os.kill(original["pid"], 0)
    except ProcessLookupError:
        pass
    else:
        raise ValueError("Original Host has not stopped")
    parent = Path(tempfile.mkdtemp(prefix="meter-", dir=REVIEW))
    origin = source / "host/data"
    target = parent / "data"
    assert parent.resolve() == parent and origin.resolve() == origin
    (target / "core").mkdir(parents=True, mode=0o700)
    registry = target / "core/domain-packages.sqlite3"
    database(origin / "core/domain-packages.sqlite3", registry)
    database(origin / "core/global.sqlite3", target / "core/global.sqlite3")
    edits = [isolate_test_settings(target, source=source)]
    shutil.copyfile(origin / "core/.devdesk-dataset", target / "core/.devdesk-dataset")
    databases = {}
    changes = {"file": "core/domain-packages.sqlite3", "before": sha(registry)}
    with closing(sqlite3.connect(registry)) as db, db:
        before = dict(
            db.execute("SELECT project,data_root FROM domain_project_storage")
        )
        assert set(before) >= {
            load(source / f)["project_id"] for f in ("target.json", "sender.json")
        }
        assert not db.execute(
            "SELECT * FROM domain_storage WHERE data_root IS NOT NULL"
        ).fetchall()
        for project, path in before.items():
            assert re.fullmatch("[a-f0-9-]{36}", project)
            old = Path(path)
            assert old.parent == origin and old.resolve() == old
            assert re.fullmatch("[a-z0-9.-]+", old.name)
            marker = old / ".devdesk-domain-storage"
            assert load(marker) == {"host_root": str(origin), "package_id": old.name}
            new = target / old.name
            dest = new / "projects" / project
            dest.mkdir(parents=True, mode=0o700)
            new_marker = new / marker.name
            write(new_marker, {"host_root": str(target), "package_id": old.name})
            edits.append(
                {
                    "file": str(new_marker.relative_to(target)),
                    "field": "host_root",
                    "before": sha(marker),
                    "after": sha(new_marker),
                }
            )
            src = old / "projects" / project
            assert src.resolve() == src
            shutil.copyfile(src / ".devdesk-dataset", dest / ".devdesk-dataset")
            database(src / "project.sqlite3", dest / "project.sqlite3")
            for directory in ("payloads", "artifacts"):
                folder = src / directory
                if folder.exists():
                    assert folder.resolve() == folder
                    assert not any(f.is_symlink() for f in folder.rglob("*"))
                    shutil.copytree(folder, dest / directory)
            databases[project] = sha(dest / "project.sqlite3")
            assert (
                db.execute(
                    "UPDATE domain_project_storage SET data_root=? WHERE project=? AND data_root=?",
                    (str(new), project, path),
                ).rowcount
                == 1
            )
        after = dict(db.execute("SELECT project,data_root FROM domain_project_storage"))
    changes.update(
        {"after": sha(registry), "paths_before": before, "paths_after": after}
    )
    edits.append(changes)
    assert not (source / "host/ready.json").exists()
    write(
        parent / "cold.json",
        {"capture": name, "edits": edits, "database_sha256": databases},
    )
    print(parent.name)


class Reader:
    def __init__(self, client):
        self.client = client

    def call(self, method, **params):
        assert method in {
            "query.workspace",
            "query.configuration_records",
            "query.sessions",
            "query.session",
            "query.workflow_instance",
            "query.workflow_delegation",
        }
        return self.client.call(method, **params)


def project_snapshot(original, replay):
    assert original["host"] != replay["host"]
    for key in ("project", "all", "roots"):
        assert original[key] == replay[key], key
    assert not replay["mismatches"]
    old = {t["turn_id"]: t for t in original["usage"]["turns"]}
    new = {t["turn_id"]: t for t in replay["usage"]["turns"]}
    assert old.keys() == new.keys()
    diff = []
    for key, value in old.items():
        a, b = value.copy(), new[key].copy()
        before, after = a.pop("provider"), b.pop("provider")
        assert a == b
        if before != after:
            assert original["mismatches"][a["session_id"]] == ["ledger.provider"]
            assert after == original["usage"]["sessions"][a["session_id"]]["provider"]
            diff.append({"turn_id": key, "before": before, "after": after})
    return diff


def replay(folder, host):
    from trial import Client

    assert Path(folder).name == folder and folder.startswith("meter-")
    parent = REVIEW / folder
    assert parent.resolve() == parent and not parent.stat().st_mode & 0o077
    facts = load(parent / "cold.json")
    _, original = load_capture(facts["capture"])
    launch = Path(tempfile.mkdtemp(prefix="replay-", dir=parent))
    assert not any(f.is_symlink() for f in (parent / "data").rglob("*"))
    # Only the isolated Host opens these relocated databases.
    data = parent / "data"
    assert host.is_file() and host.name == "devdesk-host"
    for proj, checksum in facts["database_sha256"].items():
        (file,) = data.glob("*/projects/" + proj + "/project.sqlite3")
        assert sha(file) == checksum
    token = secrets.token_urlsafe(32)
    logfile = launch / "meter.log"
    env = {
        "HOME": str(launch),
        "TMPDIR": str(launch),
        "PATH": "/usr/bin:/bin",
        "LANG": "en_US.UTF-8",
        "DEVDESK_ACCESS_TOKEN": token,
    }
    with logfile.open("x") as log:
        proc = subprocess.Popen(
            [host, "--host", "127.0.0.1", "--port", "0", "--data", data],
            env=env,
            cwd=launch,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
        )
        try:
            end = time.monotonic() + 60
            while proc.poll() is None and time.monotonic() < end:
                m = re.search(r"http://127\.0\.0\.1:[1-9]\d*", logfile.read_text())
                if m:
                    break
                time.sleep(0.2)
            else:
                raise RuntimeError("Metering Host failed to start")
            api = Reader(Client(m.group(), token, timeout=90))
            results = {}
            for arm, old in original["rows"].items():
                new = read(arm, replica=(api, sha(host), data))
                diff = project_snapshot(old, new)
                results[arm] = {
                    "same_turns": len(new["usage"]["turns"]),
                    "provider_corrections": diff,
                    "row": new,
                }
                print(arm, len(diff), "corrected")
            write(launch / "verified.json", results)
            print(launch / "verified.json")
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=5)


def main():
    assert __debug__
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("capture", "backup", "replay", "compare"))
    parser.add_argument("name")
    parser.add_argument("--host", type=Path)
    parser.add_argument("--fixed", type=Path)
    args = parser.parse_args()
    if args.action == "capture":
        capture({"auto": HERE, "fixed": BASE}[args.name])
    elif args.action == "backup":
        cold_copy(args.name)
    elif args.action == "replay":
        replay(args.name, args.host.resolve())
    else:
        compare(load(Path(args.name))["auto"]["row"], load(args.fixed)["fixed"]["row"])


if __name__ == "__main__":
    main()
