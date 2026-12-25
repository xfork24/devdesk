#!/usr/bin/env python3
"""Online domain service calls and domain release operations through a release Host.

A model-free `intake-register.register` service is installed, published and called over
the public REST binding with bearer tokens, exactly as an external platform would. Each
handler step runs in the real Docker domain worker. Everything lives in a new dataset
under --output; no user data, model or external service is touched.

    python3 tests/fixtures/intake/build.py target/web/intake-service.zip
    python3 tests/performance/domain_service_calls.py \
        --host target/release/devdesk-host --package target/web/intake-service.zip \
        --output target/perf/service-calls
"""

from __future__ import annotations

import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import threading
import time
from typing import Any, Callable
import urllib.error
import urllib.request
import uuid

from workbench_release import Client, ROOT, sha256, start, stop
from workflow_runtime import summarize

SERVICE = "intake-register.register"
DOMAIN = "intake-register"
FINISHED = {"completed", "failed", "cancelled", "blocked"}


def stats(values: list[float]) -> dict[str, Any]:
    return {k: round(v, 2) if isinstance(v, float) else v for k, v in summarize(values).items()}


class Rest:
    def __init__(self, origin: str, project: str, token: str, service: str = SERVICE) -> None:
        self.origin, self.token = origin, token
        self.scope = f"/v1/projects/{project}/services/{service}/versions/1"

    def call(self, path: str, body: dict | None = None, key: str | None = None) -> Any:
        headers = {"Authorization": f"Bearer {self.token}"}
        if key:
            headers["Idempotency-Key"] = key
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body).encode()
        request = urllib.request.Request(self.origin + path, data=data, headers=headers)
        try:
            with urllib.request.urlopen(request, timeout=90) as reply:
                return json.load(reply)
        except urllib.error.HTTPError as error:
            raise RuntimeError(f"{error.code} {path}: {error.read().decode()}") from None

    def timed(self, path: str) -> float:
        began = time.perf_counter()
        self.call(path)
        return (time.perf_counter() - began) * 1000

    def submit(self, mode: str = "none", key: str | None = None, title: str = "letter") -> str:
        return self.call(
            self.scope + "/requests",
            {"input": {"title": title}, "interaction_mode": mode},
            key or str(uuid.uuid4()),
        )["request_id"]

    def wait(self, request: str, states: set[str], timeout: float = 900) -> dict:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            snapshot = self.call(f"/v1/requests/{request}")
            if snapshot["status"] in states:
                return snapshot
            if snapshot["status"] in FINISHED:
                raise RuntimeError(f"{request} ended as {snapshot['status']}: {snapshot.get('error')}")
            time.sleep(0.01)
        raise TimeoutError(request)


def events_of(dataset: Path, requests: list[str]) -> list[dict[str, int]]:
    """First timestamp of each event type per request, from the Host's durable ledger."""
    database = dataset / "core/domain-services.sqlite3"
    result = []
    with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
        for request in requests:
            stamps: dict[str, int] = {}
            for (body,) in db.execute("SELECT body FROM events WHERE request=? ORDER BY seq", (request,)):
                event = json.loads(body)
                stamps.setdefault(event["type"], event["time_ms"])
            result.append(stamps)
    return result


def server_timings(rows: list[dict[str, int]]) -> dict[str, Any]:
    spans = {
        "queue": ("request.accepted", "request.started"),
        "execute": ("request.started", "request.completed"),
        "accepted_to_completed": ("request.accepted", "request.completed"),
    }
    return {name: stats([row[end] - row[begin] for row in rows]) for name, (begin, end) in spans.items()}


class WorkerCreations:
    """Counts this package's worker containers from a live `docker events` stream.

    The stream is followed for the whole run because a --since/--until window is read
    against the Docker VM clock, which can differ from the Host clock by seconds.
    """

    def __init__(self) -> None:
        # The Host names containers by the package's initials (intake-register -> ir), so
        # workers of other packages on the same daemon are not counted.
        short = "".join(word[0] for word in DOMAIN.split("-"))
        self.prefix = f"devdesk-{short}-shared-worker-"
        self.names: list[str] = []
        self.process = subprocess.Popen(
            ["docker", "events", "--filter", "event=create",
             "--format", "{{.Actor.Attributes.name}}"],
            stdout=subprocess.PIPE, text=True)
        self.reader = threading.Thread(target=self._follow, daemon=True)
        self.reader.start()

    def _follow(self) -> None:
        for line in self.process.stdout:
            if line.startswith(self.prefix):
                self.names.append(line.strip())

    def count(self) -> int:
        time.sleep(1.5)  # let the daemon deliver events for work that just finished
        if self.process.poll() is not None:
            raise RuntimeError("docker events stream ended; container counts are invalid")
        return len(self.names)

    def close(self) -> None:
        self.process.terminate()
        self.process.wait(timeout=15)


def timed(action: Callable[[], Any]) -> tuple[float, Any]:
    began = time.perf_counter()
    result = action()
    return (time.perf_counter() - began) * 1000, result


def release(admin: Client, package: Path, domain: str = DOMAIN, service: str = SERVICE) -> tuple[str, dict[str, float]]:
    """Review, install, activate, create a project and publish: the whole go-live path."""
    archive = base64.b64encode(package.read_bytes()).decode()
    steps: dict[str, float] = {}
    epoch = admin.call("query.domain.active", domain_id=domain)["epoch"]
    steps["domain.review"], review = timed(lambda: admin.call("domain.review", archive=archive))
    steps["domain.install"], installed = timed(lambda: admin.call(
        "domain.install", archive=archive, approved_review_digest=review["review_digest"]))
    steps["domain.activate"], activated = timed(lambda: admin.call(
        "domain.activate", digest=installed["digest"], epoch=epoch))
    steps["domain.project.create"], project = timed(lambda: admin.call(
        "domain.project.create", epoch=activated["epoch"], domain_id=domain,
        title="Service benchmark", command_id=str(uuid.uuid4())))
    steps["service.publish"], _ = timed(lambda: admin.call(
        "service.publish", project_id=project["id"], service=service, version=1, enabled=True))
    return project["id"], steps


def token(admin: Client, project: str, subject: str, role: str) -> str:
    return admin.call("service.grant", project_id=project, service=SERVICE, version=1,
                      source="site", subject=subject, role=role)["token"]


def bench_release_ops(args: argparse.Namespace) -> dict:
    samples: dict[str, list[float]] = {"host.start_empty": [], "host.restart_published": []}
    for index in range(args.release_rounds):
        directory = args.output / f"release-{index}"
        directory.mkdir()
        elapsed, (process, origin) = timed(
            lambda: start(args.host, directory / "data", None, directory))
        samples["host.start_empty"].append(elapsed)
        try:
            _, steps = release(Client(origin, timeout=180), args.package)
            for name, value in steps.items():
                samples.setdefault(name, []).append(value)
        finally:
            stop(process)
        elapsed, (process, _) = timed(lambda: start(args.host, directory / "data", None, directory))
        samples["host.restart_published"].append(elapsed)
        stop(process)
    return {name: stats(values) for name, values in samples.items()}


def closed_loop(rest: Rest, total: int, concurrency: int) -> tuple[list[float], list[str], float]:
    def one(_: int) -> tuple[float, str]:
        began = time.perf_counter()
        request = rest.submit()
        rest.wait(request, {"completed"})
        return (time.perf_counter() - began) * 1000, request

    began = time.perf_counter()
    with ThreadPoolExecutor(concurrency) as pool:
        rows = list(pool.map(one, range(total)))
    return [r[0] for r in rows], [r[1] for r in rows], time.perf_counter() - began


def load(rest: Rest, dataset: Path, workers: WorkerCreations, total: int,
         concurrency: int) -> dict:
    before = workers.count()
    latency, ids, elapsed = closed_loop(rest, total, concurrency)
    return {
        "client": stats(latency),
        "server": server_timings(events_of(dataset, ids)),
        "throughput_rps": round(total / elapsed, 2),
        "containers_created": workers.count() - before,
    }


def burst(rest: Rest, dataset: Path, workers: WorkerCreations, total: int) -> dict:
    """Submit everything at once, then let the scheduler drain it."""
    before = workers.count()
    with ThreadPoolExecutor(32) as pool:
        began = time.perf_counter()
        rows = list(pool.map(lambda _: timed(rest.submit), range(total)))
    submit_wall = time.perf_counter() - began
    ids = [row[1] for row in rows]
    for request in ids:
        rest.wait(request, {"completed"})
    events = events_of(dataset, ids)
    drain = max(e["request.completed"] for e in events) - min(e["request.accepted"] for e in events)
    return {
        "requests": total,
        "submit": stats([row[0] for row in rows]),
        "submit_rps": round(total / submit_wall, 1),
        "server": server_timings(events),
        "completed_rps": round(total / (drain / 1000), 2),
        "containers_created": workers.count() - before,
    }


def bench_reads(rest: Rest, request: str, count: int, concurrency: int) -> dict:
    paths = {
        "service.get": f"/v1/requests/{request}",
        "service.list_requests": rest.scope + "/requests?limit=50",
        "service.describe": rest.scope,
        "service.openapi": rest.scope + "/openapi",
    }
    result = {}
    for name, path in paths.items():
        sequential = [rest.timed(path) for _ in range(count)]
        with ThreadPoolExecutor(concurrency) as pool:
            began = time.perf_counter()
            parallel = list(pool.map(lambda _: rest.timed(path), range(count * 4)))
            elapsed = time.perf_counter() - began
        result[name] = {
            "sequential": stats(sequential),
            "parallel": {**stats(parallel), "concurrency": concurrency,
                         "rps": round(count * 4 / elapsed, 1)},
        }
    return result


def bench_interactive(rest: Rest, reviewer: Rest, count: int) -> dict:
    to_prompt, to_done = [], []
    for _ in range(count):
        began = time.perf_counter()
        request = rest.submit(mode="interactive")
        prompt = rest.wait(request, {"waiting_interaction"})["interaction"]
        to_prompt.append((time.perf_counter() - began) * 1000)
        began = time.perf_counter()
        reviewer.call(
            f"/v1/requests/{request}/interactions/{prompt['interaction_id']}/respond",
            {"action": "confirm", "revision": prompt["revision"], "answer": {}},
            str(uuid.uuid4()),
        )
        rest.wait(request, {"completed"})
        to_done.append((time.perf_counter() - began) * 1000)
    return {"submit_to_question": stats(to_prompt), "answer_to_completed": stats(to_done)}


def bench_calls(args: argparse.Namespace, workers: WorkerCreations) -> dict:
    directory = args.output / "calls"
    directory.mkdir()
    dataset = directory / "data"
    process, origin = start(args.host, dataset, None, directory)
    result: dict[str, Any] = {}
    try:
        admin = Client(origin, timeout=180)
        project, _ = release(admin, args.package)
        secret = token(admin, project, "alice", "requester")

        cold = []
        for _ in range(args.cold_rounds):
            stop(process)
            process, origin = start(args.host, dataset, None, directory)
            rest = Rest(origin, project, secret)
            began = time.perf_counter()
            rest.wait(rest.submit(), {"completed"})
            cold.append((time.perf_counter() - began) * 1000)
        result["cold_first_call"] = stats(cold)
        reviewer = Rest(origin, project, token(Client(origin), project, "editor", "reviewer"))

        result["closed_loop"] = {
            str(c): load(rest, dataset, workers, args.samples, c) for c in args.concurrency
        }
        result["burst"] = burst(rest, dataset, workers, args.burst)

        key = str(uuid.uuid4())
        first = rest.submit(key=key, title="replay")
        rest.wait(first, {"completed"})
        replays = []
        for _ in range(args.samples):
            elapsed, again = timed(lambda: rest.submit(key=key, title="replay"))
            if again != first:
                raise RuntimeError("replay returned a different request")
            replays.append(elapsed)
        result["idempotent_replay"] = stats(replays)

        result["interactive"] = bench_interactive(rest, reviewer, args.interactive)
        result["reads_small_history"] = bench_reads(rest, first, args.samples, 16)

        # Grow the ledger and repeat, to see whether cost follows history size.
        for _ in range(args.history_batches):
            batch = [rest.submit() for _ in range(args.burst)]
            for request in batch:
                rest.wait(request, {"completed"})
        database = dataset / "core/domain-services.sqlite3"
        with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
            result["history_requests"] = db.execute("SELECT count(*) FROM requests").fetchone()[0]
        result["reads_large_history"] = bench_reads(rest, first, args.samples, 16)
        result["warm_large_history"] = load(rest, dataset, workers, args.samples, 1)
    finally:
        stop(process)
    elapsed, (process, _) = timed(lambda: start(args.host, dataset, None, directory))
    stop(process)
    result["host_restart_with_history_ms"] = round(elapsed, 1)
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=lambda v: Path(v).resolve(), required=True)
    parser.add_argument("--package", type=lambda v: Path(v).resolve(), required=True)
    parser.add_argument("--output", type=lambda v: Path(v).resolve(), required=True)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--burst", type=int, default=200)
    parser.add_argument("--concurrency", type=lambda v: [int(x) for x in v.split(",")],
                        default=[1, 2, 4, 8, 16])
    parser.add_argument("--cold-rounds", type=int, default=5)
    parser.add_argument("--release-rounds", type=int, default=5)
    parser.add_argument("--interactive", type=int, default=30)
    parser.add_argument("--history-batches", type=int, default=8)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    summary: dict[str, Any] = {"identity": {
        "source_head": subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "host_sha256": sha256(args.host),
        "package_sha256": sha256(args.package),
        "runner_sha256": sha256(Path(__file__).resolve()),
        "options": {k: v for k, v in vars(args).items() if not isinstance(v, Path)},
    }}
    workers = WorkerCreations()
    try:
        for name, action in (("release", lambda: bench_release_ops(args)),
                             ("calls", lambda: bench_calls(args, workers))):
            summary[name] = action()
            (args.output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    finally:
        workers.close()
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
