#!/usr/bin/env python3
"""Scheduling latency of a production cluster under an open load, one phase after another.

  cluster_load.py --host HOST --out DIR --phase idle:1:300 --phase steps:0.5:60:"steps 20" --phase burst:200

A phase is NAME:RATE:SECONDS[:TITLE], submitted at that rate whatever the answers do, or NAME:COUNT[:TITLE],
all at once. The title says what a request does (see runtime_scenes.py). Each phase ends when its requests
have ended, and reports the times of `cluster_latency.py`, how late the load itself was, and the requests
that waited over five seconds although a place was free. Database, object store, Control, Runtimes and load
share this machine: the figures say nothing about several machines."""
import argparse
import json
import os
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "entrypoints"))
import cluster_latency  # noqa: E402
from domain_runtime import ROOT, until  # noqa: E402
from runtime_scenes import scene  # noqa: E402
from runtime_throughput import OPEN  # noqa: E402

CALLERS = 64
DRAIN_SECONDS = 900


@dataclass(frozen=True)
class Phase:
    name: str
    count: int
    rate: float  # 0: all at once
    title: str


def phase(text):
    """Reads NAME:RATE:SECONDS[:TITLE] or NAME:COUNT[:TITLE]."""
    name, first, *rest = text.split(":")
    try:
        if rest and rest[0].replace(".", "", 1).isdigit():
            rate = float(first)
            found = Phase(name, round(rate * float(rest[0])), rate, rest[1] if len(rest) > 1 else "plain")
        else:
            found = Phase(name, int(first), 0, rest[0] if rest else "plain")
    except ValueError as error:
        raise argparse.ArgumentTypeError(f"{text}: {error}") from error
    if found.count < 1 or found.rate < 0:
        raise argparse.ArgumentTypeError(f"{text}: no requests")
    return found


def offer(pool, load):
    """Submits the requests of a phase at their times. Returns how late each one was sent, in ms."""
    begun = time.monotonic()

    def one(number):
        due = begun + (number / load.rate if load.rate else 0)
        time.sleep(max(0, due - time.monotonic()))
        late = time.monotonic() - due
        pool.submit(load.title)
        return round(1000 * late)

    with ThreadPoolExecutor(CALLERS) as callers:
        return list(callers.map(one, range(load.count)))


def run(pool, load, slots):
    after = pool.sql("SELECT cursor FROM runtime_authority")
    before, begun = os.getloadavg()[0], time.monotonic()
    late = offer(pool, load)
    offered = time.monotonic() - begun
    until(lambda: pool.sql(OPEN) == "0", DRAIN_SECONDS)
    rows = cluster_latency.collect(pool.sql, after)
    (pool.out / f"{load.name}.jsonl").write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows))
    return {"phase": load.name, "title": load.title, "rate": load.rate, "requests_offered": load.count,
            "offered_seconds": round(offered, 1), "drained_seconds": round(time.monotonic() - begun, 1),
            "sent_late": cluster_latency.quantiles(late), "load_before": round(before, 1),
            "load_after": round(os.getloadavg()[0], 1), **cluster_latency.measure(rows, slots)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--phase", type=phase, action="append", required=True)
    parser.add_argument("--runtimes", type=int, default=2)
    parser.add_argument("--places", type=int, default=4, help="requests one Runtime executes at once")
    args = parser.parse_args()
    args.host = args.host if args.host.is_absolute() else ROOT / args.host
    found = []
    with scene(args, concurrency=1024, queue_limit=100_000) as pool:
        pool.start("control")
        pool.cfg["parallel_requests"] = args.places
        for _ in range(args.runtimes):
            pool.start("runtime")
        until(lambda: pool.sql(OPEN) == "0", 60)
        for load in args.phase:
            row = run(pool, load, args.runtimes * args.places)
            found.append(row)
            print(json.dumps(row, ensure_ascii=False), flush=True)
            (args.out / "load.json").write_text(json.dumps(found, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
