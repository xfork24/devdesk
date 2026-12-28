"""The check of a deployment file: every mistake in one run, and a start that only reports them."""

import json
import os
import subprocess

from runtime_scenes import main, scene

SECRET = "configuration-scene-secret"
TOKEN = SECRET + "-0123456789-0123456789"
# A mistake of every kind, and the field and problem that the report has to name.
WRONG = {
    "namespace": ("test", None),
    "tenant": ("demo", None),
    "project_id": ("test", None),
    "service": ("intake-register.register", None),
    "version": ("1", "invalid_value"),
    "database": (f"postgresql://app:{SECRET}@127.0.0.1:1/db?sslmode=verify", "invalid_value"),
    "bucket": ("https://s3.example/bucket", None),
    "access": ("access", None),
    "secret": (SECRET, None),
    "digest": ("a" * 64, "conflict"),
    "packages": ({}, None),
    "lease_ms": (200, "invalid_value"),
    "leese_ms": (30000, "unknown_field"),
    "tokens": ({TOKEN: {"principal": "p", "role": "requester"}}, "field_of_another_role"),
    "stall_ms": (SECRET, "invalid_value"),
}


def private(path, value):
    path.touch(mode=0o600)
    path.write_text(json.dumps(value))
    return path


def check(args, path, role, *options):
    command = [args.host, "--role", "preflight", "--config", path, "--for", role, *options]
    env = {k: v for k, v in os.environ.items() if k != "DEVDESK_CLUSTER_CONFIG"}
    done = subprocess.run(command, capture_output=True, text=True, env=env)
    assert SECRET not in done.stdout + done.stderr, "a secret was printed"
    return done


def report(args):
    """All mistakes of a sample at once, as JSON and as text, without a database."""
    args.out.mkdir(parents=True, exist_ok=True)
    path = private(args.out / "wrong.json", {k: v for k, (v, _) in WRONG.items()})
    done = check(args, path, "runtime", "--json")
    assert done.returncode == 1, done
    whole = json.loads(done.stdout)
    found = {(f["path"], f["problem"]) for f in whole["findings"] if f["severity"] == "error"}
    wanted = {(k, problem) for k, (_, problem) in WRONG.items() if problem}
    wanted.add(("generation", "missing_field"))
    assert found == wanted, found ^ wanted
    assert whole["errors"] == len(wanted) and not whole["ok"]
    assert all(f["expected"] and f["found"] for f in whole["findings"])
    paths = [f["path"] for f in whole["findings"]]
    assert paths == sorted(paths)
    text = check(args, path, "runtime")
    assert text.returncode == 1
    assert all(place in text.stdout for place, _ in wanted)
    (args.out / "report.json").write_text(json.dumps(whole, ensure_ascii=False, indent=1))
    (args.out / "report.txt").write_text(text.stdout)


# A Runtime that starts with a misspelled field, and with one that only Control reads.
IGNORED = [("leese_ms", "unknown_field"), ("stop_drain_ms", "field_of_another_role")]


def start(args):
    """A file without mistakes is reported as such, and one with ignored fields still works."""
    with scene(args) as pool:
        processes = [pool.start("control"), pool.start("runtime", leese_ms=9000)]
        files = {json.loads(f.read_text())["node"]: f for f in pool.root.glob("*/cluster.json")}
        for name, path in files.items():
            role = name.split("-")[0]
            done = check(args, path, role, "--json")
            whole = json.loads(done.stdout)
            wrong = [(f["path"], f["problem"]) for f in whole["findings"] if f["severity"] == "error"]
            assert wrong == (IGNORED if role == "runtime" else []), whole
            assert done.returncode == (role == "runtime")
        rid = pool.submit("plain")
        assert pool.settled(rid)["status"] == "completed"
        assert all(p.poll() is None for p in processes)
        for name in files:
            rows = []
            for line in (pool.out / f"{name}.log").read_text().splitlines():
                if '"configuration.finding"' in line:
                    rows.append(json.loads(line))
            wrong = [(row["path"], row["problem"]) for row in rows]
            assert wrong == (IGNORED if name.startswith("runtime") else []), rows


if __name__ == "__main__":
    main(__doc__, {"report": report, "start": start})
