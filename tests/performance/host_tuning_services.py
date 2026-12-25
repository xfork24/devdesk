"""Three independent SDK packages, one production Host, real Docker service calls."""

import copy
import json
import sqlite3
import sys
import time
import uuid
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing

from domain_service_calls import (
    Rest,
    WorkerCreations,
    events_of,
    release,
    server_timings,
    stats,
)
from workbench_release import ROOT, Client, start, stop

sys.path.insert(0, str(ROOT / "tests/fixtures/intake"))
from build import build

DOMAINS = ("bench-hot", "bench-quick", "bench-long")
INTERNAL = "bench-quick.child"


def customize(package, manifest):
    service = manifest["services"][0]
    if service["id"] == "bench-quick.register":
        child = dict(copy.deepcopy(service), id=INTERNAL, internal=True)
        manifest["services"].append(child)
    if service["id"] != "bench-long.register":
        return
    service["dependencies"] = [{"service": INTERNAL, "version": 1}]
    with (package / "runtime/worker.mjs").open("a") as stream:
        stream.write("""
handlers["bench-long.register"] = ({ input, state, receipt }) => {
  const next = (phase, effect) => ({ state: { phase }, effect });
  const edge = { call_key: "child", call_revision: 1 };
  if (!state) return next("start", { kind: "wait", seconds: 1 });
  if (state.phase === "start") return next("poll", {
    ...edge, kind: "call", service: "bench-quick.child", version: 1,
    budget: 1, interaction_mode: "none", input
  });
  if (state.phase === "adopted")
    return next("done", {kind: "complete", files: [], result: receipt.result});
  if (receipt?.status === "completed")
    return next("adopted", { ...edge, kind: "adopt", files: [] });
  if (["failed", "cancelled"].includes(receipt?.status))
    throw new Error("child failed");
  if (state.phase === "poll")
    return next("observe", { kind: "wait", seconds: 1 });
  return next("poll", { ...edge, kind: "observe" });
};
""")


def packages(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for name in DOMAINS:
        build(folder / (name + ".zip"), domain=name, customize=customize)


def install(admin, folder):
    projects = {}
    for name in DOMAINS:
        projects[name], _ = release(
            admin, folder / (name + ".zip"), name, name + ".register"
        )
    admin.call(
        "service.bind",
        project_id=projects["bench-long"],
        service="bench-long.register",
        version=1,
        target_project_id=projects["bench-quick"],
        target_service=INTERNAL,
        target_version=1,
        enabled=True,
        source="site",
        review=False,
    )
    return {
        name: (
            project,
            admin.call(
                "service.grant",
                project_id=project,
                service=name + ".register",
                version=1,
                source="site",
                subject="load",
                role="requester",
            )["token"],
        )
        for name, project in projects.items()
    }


def sample(clients, dataset, sequence, output, label):
    def one(i):
        name = sequence[i]
        rest = clients[name]
        title = f"{label}-{i}"
        key = str(uuid.uuid4())
        sent = time.perf_counter()
        rid = rest.submit(title=title, key=key)
        accepted = time.perf_counter()
        reply = rest.wait(rid, {"completed"}, timeout=60)
        ended = time.perf_counter()
        if reply["result"]["title"] != title:
            raise AssertionError(f"incorrect result for {rid}")
        # Check the completed request, including the nested call, outside the timer.
        if label.startswith("first-") and rest.submit(title=title, key=key) != rid:
            raise AssertionError("non-idempotent service replay")
        return {
            "name": name,
            "id": rid,
            "sent": sent,
            "submit_ms": 1000 * (accepted - sent),
            "client_ms": 1000 * (ended - sent),
            "end": ended,
        }

    # OS scheduling can reorder submissions. Count the actual backlog at
    # admission from ledger timestamps instead of inferring it from input order.
    with ThreadPoolExecutor(max_workers=len(sequence)) as pool:
        rows = list(pool.map(one, range(len(sequence))))
    events = events_of(dataset, [r["id"] for r in rows])
    for row, stamps in zip(rows, events, strict=True):
        row["events"] = stamps
    for row in rows:
        at = row["events"]["request.accepted"]
        row["hot_queued"] = sum(
            other["name"] == DOMAINS[0]
            and other["events"]["request.accepted"]
            < at
            < other["events"]["request.started"]
            for other in rows
        )
    (output / f"{label}.json").write_text(json.dumps(rows, indent=2))
    start_at = min(r["sent"] for r in rows)
    result = {}
    for name in set(sequence):
        selected = [r for r in rows if r["name"] == name]
        result[name] = {
            "arrivals_during_hot_backlog": sum(r["hot_queued"] > 0 for r in selected),
            "client": stats([r["client_ms"] for r in selected]),
            "submit": stats([r["submit_ms"] for r in selected]),
            "server": server_timings([r["events"] for r in selected]),
            "rps": len(selected) / (max(r["end"] for r in selected) - start_at),
        }
    return result


def run(host, folder, output, slots, *, functional=False):
    output.mkdir(mode=0o700)
    dataset = output / "data"
    profile = None
    proc, url = start(host, dataset, None, output)
    try:
        admin = Client(url, timeout=90)
        credentials = install(admin, folder)
        settings = admin.call("query.settings")
        if "host_tuning" in settings:
            profile = dict(settings["host_tuning"]["recommended"], service_slots=slots)
            guard = [
                v for v in settings["versions"] if v["resource"]["id"] == "host_tuning"
            ]
            admin.call(
                "settings.update",
                command_id=str(uuid.uuid4()),
                preconditions=guard,
                payload={"host_tuning": profile},
            )
        elif slots != 8:
            raise ValueError("Baseline supports only the original 8-slot profile")
    finally:
        stop(proc)
    (output / "host.log").rename(output / "setup.log")
    proc, url = start(host, dataset, None, output)
    workers = None
    result = {}
    try:
        admin = Client(url)
        active = admin.call("query.settings").get("host_tuning", {}).get("active")
        if active != profile:
            raise AssertionError("Host loaded a different profile")
        result["active"] = active
        clients = {
            name: Rest(url, project, token, name + ".register")
            for name, (project, token) in credentials.items()
        }
        if not functional:
            workers = WorkerCreations()
            workers.prefix = tuple(
                "devdesk-b" + name.split("-")[1][0] + "-shared-worker-"
                for name in DOMAINS
            )
        hot, quick, long = DOMAINS
        for name in DOMAINS:
            result["first-" + name] = sample(
                clients, dataset, [name], output, "first-" + name
            )
        if not functional:
            for name, count in zip(DOMAINS, (24, 6, 2), strict=True):
                result["solo-" + name] = sample(
                    clients, dataset, [name] * count, output, "solo-" + name
                )
            result["new_workers_before_mixed"] = workers.count()
            result["mixed"] = sample(
                clients, dataset, [hot] * 24 + [quick] * 6 + [long] * 2, output, "mixed"
            )
            result["new_workers_mixed"] = (
                workers.count() - result["new_workers_before_mixed"]
            )
        with closing(
            sqlite3.connect(
                (dataset / "core/domain-services.sqlite3").as_uri() + "?mode=ro",
                uri=True,
            )
        ) as db:
            states = Counter(
                (status, json.loads(body)["service"])
                for status, body in db.execute("SELECT status,body FROM requests")
            )
            expected = Counter(
                {
                    ("completed", n + ".register"): 1 if functional else 1 + 2 * c
                    for n, c in zip(DOMAINS, (24, 6, 2), strict=True)
                }
            )
            expected["completed", INTERNAL] = expected["completed", long + ".register"]
            if states != expected:
                raise AssertionError(states)
            result["receipts"] = {k[1]: v for k, v in states.items()}
            result["ledger_wal_bytes"] = sum(
                f.stat().st_size
                for f in (dataset / "core").glob("domain-services.sqlite3-wal")
            )
            result["quick_check"] = db.execute("PRAGMA quick_check").fetchone()[0]
            if (
                result["quick_check"] != "ok"
                or db.execute("PRAGMA foreign_key_check").fetchone()
            ):
                raise AssertionError("ledger integrity")
    finally:
        stop(proc)
        if workers:
            workers.close()
    (output / "summary.json").write_text(json.dumps(result, indent=2))
    return result
