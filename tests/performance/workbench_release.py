#!/usr/bin/env python3
"""Replay the browser baseline on release artifacts and a disposable benchmark copy."""

import argparse
import base64
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import time
import uuid

from export_baseline import fixture_manifest, samples

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from domain_client import Client

CHECKS = {
    "turns": "status IN ('running','dispatching','waiting_interaction','queued')",
    "executions": "status IN ('running','dispatching','prepared') AND writer_revoked=0",
    "extension_operations": "runnable=1 OR blocking=1",
    "governance_records": """(type='platform_call' AND json_extract(data,'$.status') IN ('prepared','running'))
                            OR (type='workflow_instance' AND json_extract(data,'$.status') IN ('running','dispatching','ready','queued'))""",
}


def copy_fixture(source, destination):
    def ignore(_directory, names):
        return {name for name in names
                if name == "credentials" or name.endswith((".sqlite3", ".sqlite3-wal", ".sqlite3-shm"))}

    shutil.copytree(source, destination, ignore=ignore, symlinks=True)
    for path in source.rglob("*.sqlite3"):
        target = destination / path.relative_to(source)
        if not target.parent.is_dir():
            continue
        if not target.resolve().is_relative_to(destination):
            raise ValueError(f"database escapes the copied dataset: {target}")
        with (
            closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as original,
            closing(sqlite3.connect(target)) as copy,
        ):
            original.backup(copy)
            if path.name == "project.sqlite3":
                for table, predicate in CHECKS.items():
                    if copy.execute(f"SELECT 1 FROM {table} WHERE {predicate} LIMIT 1").fetchone():
                        raise ValueError(f"active work in {path.relative_to(source)} ({table})")

    # The domain registry records absolute storage roots. A SQLite backup alone
    # leaves the copied Host opening the source project database.
    registry = destination / "core/domain-packages.sqlite3"
    with closing(sqlite3.connect(registry)) as db, db:
        for project, root in db.execute("SELECT project,data_root FROM domain_project_storage").fetchall():
            relative = Path(root).resolve(strict=True).relative_to(source)
            rebased = (destination / relative).resolve(strict=True)
            if not rebased.is_relative_to(destination):
                raise ValueError(f"project {project} escapes the copied dataset")
            db.execute("UPDATE domain_project_storage SET data_root=? WHERE project=?",
                       (str(rebased), project))


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def web_manifest(path):
    return {item.relative_to(path).as_posix(): sha256(item)
            for item in sorted(path.rglob("*")) if item.is_file()}


def start(host, dataset, web, output):
    if web is not None:
        index = Path(web) / "index.html"
        if not web or not index.is_file() or not index.stat().st_size:
            raise ValueError(f"Missing or empty Web entry point: {index}")
    # The benchmark uses no external credential or developer .env. The documented
    # fixture is quiescent and runs from a different working directory.
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith(("GH_", "GITHUB_", "DEVDESK_"))
                   and not key.endswith(("_TOKEN", "_API_KEY"))}
    gh_config = output / "gh-config"
    gh_config.mkdir(exist_ok=True)
    environment.update(GH_CONFIG_DIR=str(gh_config), GH_PROMPT_DISABLED="1")
    if os.environ.get("DEVDESK_BENCHMARK_TRACE") == "1":
        environment["DEVDESK_PERF_LOG"] = "1"
    log_path = output / "host.log"
    web_args = ["--web-dir", str(web)] if web is not None else []
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [str(host), "--data", str(dataset), *web_args,
             "--host", "127.0.0.1", "--port", "0"],
            cwd=output, env=environment, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline and process.poll() is None:
                found = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log_path.read_text())
                if found:
                    return process, found.group()
                time.sleep(.05)
            raise RuntimeError(f"release Host did not start. See {output / 'host.log'}")
        except BaseException:
            stop(process)
            raise


def stop(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def measure_local_writes(client, epoch, project_id, count):
    entity = str(uuid.uuid4())
    target = {"epoch": epoch, "project_id": project_id, "entity_id": entity}
    for revision in range(count):
        title = f"Performance fixture revision {revision + 1}"
        started = time.monotonic_ns()
        saved = client.call(
            "domain.entity.put", **target, type_ref="software-development.feature:1",
            command_id=str(uuid.uuid4()), expected_revision=revision, data={"title": title},
        )
        committed = time.monotonic_ns()
        actual = client.call("query.domain.entity", **target)
        verified = time.monotonic_ns()
        if (saved["id"] != entity or actual["id"] != entity
                or actual["revision"] != revision + 1 or actual["data"]["title"] != title):
            raise ValueError("feature write did not read back at the committed revision")
        yield {"operation": "feature.create" if revision == 0 else "feature.update",
               "revision": revision + 1, "commit_ms": (committed - started) / 1e6,
               "readback_ms": (verified - started) / 1e6}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("host", "web", "domain", "fixture", "baseline", "output"):
        parser.add_argument(f"--{flag}", type=lambda value: Path(value).resolve(), required=True)
    parser.add_argument("--write-samples", type=int, default=0,
                        help="After the read-only run, time local Feature writes on the disposable copy")
    parser.add_argument("--write-only", action="store_true")
    args = parser.parse_args()
    if args.write_samples < 0 or (args.write_only and not args.write_samples):
        parser.error("--write-only requires a positive --write-samples")
    baseline = json.loads(args.baseline.read_text())
    browser_fixture = next(row for row in baseline["browser"]
                           if row["environment"]["workload"] == "idle")
    reference_inventory = max(baseline["browser"], key=lambda row: len(row["inventory"]["references"]))
    project = browser_fixture["environment"]
    args.output.mkdir(parents=True, exist_ok=False)
    dataset = args.output / "dataset"
    copy_fixture(args.fixture, dataset)
    fixture = fixture_manifest(dataset)
    if fixture != baseline["fixture"]:
        changed = sorted(key for key in fixture.keys() | baseline["fixture"].keys()
                         if fixture.get(key) != baseline["fixture"].get(key))
        raise ValueError(f"fixture differs from saved database digests: {changed}")

    package_digest = sha256(args.domain)
    artifacts = {
        "source_head": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "tracked_diff_sha256": hashlib.sha256(
            subprocess.check_output(["git", "diff", "--binary", "HEAD"], cwd=ROOT)
        ).hexdigest(),
        "host_sha256": sha256(args.host), "domain_sha256": package_digest,
        "web_sha256": web_manifest(args.web), "fixture": fixture,
        "measurement_contract": baseline["measurement_contract"],
        "system": subprocess.check_output(["uname", "-smr"], text=True).strip(),
    }
    (args.output / "identity.json").write_text(json.dumps(artifacts, indent=2) + "\n")
    inventory = args.output / "frozen-inventory.json"
    inventory.write_text(json.dumps(reference_inventory["inventory"]) + "\n")
    process, origin = start(args.host, dataset, args.web, args.output)
    try:
        client = Client(origin)
        current = client.call("query.domain.active")
        if current["active"]["digest"] != package_digest:
            package = client.call("domain.install", archive=base64.b64encode(args.domain.read_bytes()).decode())
            client.call("domain.activate", epoch=current["epoch"], digest=package["digest"])
        active = client.call("query.domain.active")
        if active["active"]["digest"] != package_digest:
            raise ValueError("running domain does not match the chosen release archive")
        for key in ("project", "otherProject"):
            view = client.call("query.workspace", project_id=project[key], domain_epoch=active["epoch"])
            database = Path(view["project_database"]).resolve(strict=True)
            if not database.is_relative_to(dataset):
                raise ValueError(f"running Host opened a project outside the benchmark copy: {database}")
        (args.output / "active-domain.json").write_text(json.dumps(active["active"], indent=2) + "\n")
        if not args.write_only:
            subprocess.run(
                ["node", str(Path(__file__).with_name("workbench-baseline.mjs")),
                 origin, str(args.output), *(project[key] for key in
                 ("project", "feature", "otherProject", "otherFeature"))],
                cwd=ROOT, check=True, env={**os.environ, "DEVDESK_BENCHMARK_INVENTORY": str(inventory)},
            )
            if fixture_manifest(dataset) != fixture:
                raise RuntimeError("browser replay changed the fixture facts")
            summary = json.dumps(samples(args.output), ensure_ascii=False)
            (args.output / "browser.json").write_text(summary + "\n")
        if args.write_samples:
            with (args.output / "writes.jsonl").open("w") as writes:
                for row in measure_local_writes(client, active["epoch"], project["project"], args.write_samples):
                    writes.write(json.dumps(row) + "\n")
                    writes.flush()
    finally:
        stop(process)
        if fixture_manifest(args.fixture) != baseline["fixture"]:
            raise RuntimeError("source fixture no longer matches its frozen database digests")


if __name__ == "__main__":
    main()
