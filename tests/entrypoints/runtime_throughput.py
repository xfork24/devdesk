"""Completed requests per second for one to four Runtimes with one or four places each.

The keys are independent and the handler does almost nothing, so the store is what is measured.
The numbers mean something only on a machine that does nothing else. The load is printed too."""

import argparse
import json
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_registry import managed
from runtime_scenes import scene

OPEN = """SELECT count(*) FROM runtime_record WHERE kind='request'
    AND body->>'status' NOT IN ('completed','failed','cancelled')"""
# From the first claim of the last node until nothing is left to claim, every node has work.
RATE = """WITH started AS (SELECT event->>'node' node,(event->>'time_ms')::bigint at
     FROM runtime_events WHERE cursor>{after} AND event->>'type'='request.started'),
   busy AS (SELECT max(first) since,(SELECT max(at) FROM started) until,count(*) nodes
     FROM (SELECT min(at) first FROM started GROUP BY node) n)
   SELECT nodes,until-since,(SELECT count(*) FROM runtime_events WHERE cursor>{after}
     AND event->>'type'='request.completed' AND (event->>'time_ms')::bigint BETWEEN since AND until)
   FROM busy"""


def measure(pool, runtimes, places, total, title):
    """Everything is queued before the first Runtime starts."""
    after = pool.sql("SELECT cursor FROM runtime_authority")
    with ThreadPoolExecutor(8) as callers:
        list(callers.map(lambda _: pool.submit(title), range(total)))
    pool.cfg["parallel_requests"] = places
    workers = [pool.start("runtime") for _ in range(runtimes)]
    until(lambda: pool.sql(OPEN) == "0", 600)
    for worker in workers:
        stop(worker)
    nodes, window, done = map(int, pool.sql(RATE.format(after=after)).split("|"))
    assert nodes == runtimes and window > 0, "too few requests to keep every node busy"
    return round(1000 * done / window, 1), round(window / 1000, 1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--requests", type=int, default=200, help="for each Runtime")
    parser.add_argument("--title", default="plain", help="what each request does")
    parser.add_argument("--runtimes", type=int, nargs="+", default=[1, 2, 4])
    parser.add_argument("--places", type=int, nargs="+", default=[1, 4])
    parser.add_argument("--managed", action="store_true", help="with managed releases")
    args = parser.parse_args()
    found = []
    settings = dict(concurrency=1024, queue_limit=100_000)
    with managed(args, **settings) if args.managed else scene(args, **settings) as pool:
        if args.managed:
            pool, releases = pool
        pool.start("control")
        if args.managed:
            worker = pool.start("runtime")
            releases.first()
            stop(worker)
        for places in args.places:
            for runtimes in args.runtimes:
                load = os.getloadavg()[0]
                rate, window = measure(
                    pool, runtimes, places, args.requests * runtimes, args.title
                )
                row = {
                    "runtimes": runtimes,
                    "parallel_requests": places,
                    "completed_per_second": rate,
                    "seconds": window,
                    "load_before": round(load, 1),
                    "load_after": round(os.getloadavg()[0], 1),
                }
                found.append(row)
                print(json.dumps(row), flush=True)
    (args.out / "throughput.json").write_text(json.dumps(found, indent=2))


if __name__ == "__main__":
    main()
