#!/usr/bin/env python3
"""Explain the slow requests of one `joint_frontends.py --trace` output directory.

    trace_report.py MIXED_LOAD_OUTPUT

Lists, per method, the mean segments of the requests the client saw take more
than 40 ms; the mean segments of every scheduling stage; and the P50/P95/P99 of
write transactions. Segments are inclusive times, so nested ones overlap.
Exits 1 when a request in rpc.jsonl has no Host record in server.log.
"""
import argparse
import json
import re
import sys
from collections import Counter, defaultdict
from pathlib import Path

from joint_frontends import stats

SLOW_MS = 40
PROJECT_ID = re.compile(r"^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}(?=:)")


def read_records(output: Path) -> tuple[dict[str, dict], list[tuple[str, dict]]]:
    """Host records of server.log: by request id, and (stage name, record) pairs."""
    requests, stages = {}, []
    with (output / "server.log").open() as log:
        for line in log:
            if not line.startswith("{"):
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError:
                continue  # the Host was stopped in the middle of a line
            if "measurement" not in record:
                continue
            if "request_id" in record:
                requests[str(record["request_id"])] = record
            else:
                stages.append((record.get("stage") or record["context"], record))
    return requests, stages


def segments(records: list[dict]) -> list[str]:
    """Mean time of each segment over the records; one that was not entered counts as zero."""
    totals = Counter()
    for record in records:
        for name, span in record["measurement"].get("spans", {}).items():
            totals[name] += span["total_ms"]
    return [f"  {name:<40}{total / len(records):10.1f}" for name, total in totals.most_common()]


def mean(values: list[float]) -> float:
    return sum(values) / len(values)


def slow_requests(rows: list[dict], requests: dict[str, dict]) -> list[str]:
    offered = Counter(row["method"] for row in rows)
    slow = defaultdict(list)
    for row in rows:
        record = requests.get(row.get("host_request_id"))
        if record and row["ms"] > SLOW_MS:
            slow[row["method"]].append((row["ms"], record))
    lines = [f"== slow requests (client above {SLOW_MS} ms), mean ms"]
    for method, found in sorted(slow.items(), key=lambda item: -len(item[1])):
        records = [record for _, record in found]
        lines.append(
            f"{method}: {len(found)} of {offered[method]} slow, "
            f"client {mean([ms for ms, _ in found]):.1f} ms, "
            f"host {mean([record['request_ms'] for record in records]):.1f} ms")
        lines += segments(records)
    return lines if slow else [*lines, "none"]


def scheduling(stages: list[tuple[str, dict]]) -> list[str]:
    grouped = defaultdict(list)
    for name, record in stages:
        # "<project id>:stage:8" runs once per project; group it across projects.
        group = re.sub(r":driver:.+:(\d+)$", r":driver:root:\1", name)
        grouped[PROJECT_ID.sub("project", group)].append(record)
    lines = ["== scheduling stages, mean ms per run"]
    for name, records in sorted(grouped.items()):
        total = mean([record["measurement"]["total_ms"] for record in records])
        lines.append(f"{name}: {len(records)} runs, total {total:.1f} ms")
        lines += segments(records)
    return lines


def attempts(records: list[dict]) -> list[dict]:
    return [row for record in records for row in record["measurement"].get("transactions", [])]


def transactions(requests: dict[str, dict], stages: list[tuple[str, dict]]) -> list[str]:
    groups = {"rpc": list(requests.values()), "scheduling": [record for _, record in stages]}
    groups["all"] = [*groups["rpc"], *groups["scheduling"]]
    lines = ["== write transactions, ms"]
    for name, records in groups.items():
        found = stats([row["transaction_ms"] for row in attempts(records) if "transaction_ms" in row])
        if found["count"]:
            lines.append(f"{name:<12}count {found['count']}  p50 {found['p50_ms']:.1f}  "
                         f"p95 {found['p95_ms']:.1f}  p99 {found['p99_ms']:.1f}")
        else:
            lines.append(f"{name:<12}count 0")
    unbegun = Counter(row.get("outcome") for row in attempts(groups["all"])
                      if "transaction_ms" not in row)
    omitted = sum(record["measurement"].get("transactions_omitted", 0)
                  for record in groups["all"])
    return [*lines,
            "attempts that began no transaction: "
            + (", ".join(f"{outcome} {count}" for outcome, count in unbegun.items()) or "0"),
            f"not recorded by the Host: {omitted}"]


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("output", type=Path, help="mixed load output directory of a --trace run")
    output = parser.parse_args().output
    requests, stages = read_records(output)
    with (output / "rpc.jsonl").open() as stream:
        rows = [json.loads(line) for line in stream]
    unmatched = [row for row in rows if row.get("host_request_id") not in requests]
    print(f"{len(rows)} requests, {len(rows) - len(unmatched)} with a Host record")
    for section in (slow_requests(rows, requests), scheduling(stages),
                    transactions(requests, stages)):
        print("\n".join(section))
    if not rows:
        print("FAIL rpc.jsonl holds no request")
    for method, count in Counter(row["method"] for row in unmatched).items():
        print(f"FAIL {count} {method} requests have no Host record (was the run made with --trace?)")
    return 1 if unmatched or not rows else 0


if __name__ == "__main__":
    sys.exit(main())
