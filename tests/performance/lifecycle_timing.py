#!/usr/bin/env python3
"""Where the time of a recorded onboarding run went, from its run.jsonl. Read-only.

    python3 tests/performance/lifecycle_timing.py tests/e2e/onboarding/recordings/silent-1.jsonl

A step's window runs from its durable start to its durable finish, so it includes model
turns, tools and waiting inside the step. An execution the recording never saw finish is
counted up to its last observation and listed as unfinished, so in-step time is a lower
bound. An execution is failed when any observation of it was, even if it was resumed. Time inside the run when no step window is open
is reported as `between_steps`: managers deciding, delegation, approvals, stops and
redeployments. Windows of the two teams can overlap; the union counts them once.
"""

from __future__ import annotations

from collections import defaultdict
import json
from pathlib import Path
import sys
from typing import Any


def union_ms(windows: list[tuple[int, int]]) -> int:
    total, end = 0, 0
    for begin, finish in sorted(windows):
        total += max(0, finish - max(begin, end))
        end = max(end, finish)
    return total


def analyse(path: Path) -> dict[str, Any]:
    rows = [json.loads(line) for line in path.read_text().splitlines() if line.strip()]
    began, ended = min(r["at"] for r in rows), max(r["at"] for r in rows)
    # The last observation of an execution carries its durable start and finish.
    latest = {r["execution"]: r for r in rows if r["kind"] == "step"}
    failed = {r["execution"] for r in rows if r["kind"] == "step" and r["status"] == "failed"}
    windows: list[tuple[int, int]] = []
    steps: dict[tuple[str, str], dict[str, Any]] = defaultdict(
        lambda: {"executions": 0, "failed": 0, "unfinished": 0, "ms": 0})
    for row in latest.values():
        entry = steps[(row["side"], row["step"])]
        entry["executions"] += 1
        entry["failed"] += row["execution"] in failed
        entry["unfinished"] += not row.get("finished")
        if row.get("started"):
            finish = row.get("finished") or max(row["started"], row["at"])
            entry["ms"] += finish - row["started"]
            windows.append((row["started"], finish))
    busy = union_ms(windows)
    return {
        "wall_minutes": round((ended - began) / 60000, 1),
        "in_steps_minutes": round(busy / 60000, 1),
        "between_steps_minutes": round((ended - began - busy) / 60000, 1),
        "sides_minutes": {
            side: round(sum(v["ms"] for (s, _), v in steps.items() if s == side) / 60000, 1)
            for side in sorted({s for s, _ in steps})
        },
        "executions": len(latest),
        "failed_executions": len(failed),
        "unfinished_executions": sum(not r.get("finished") for r in latest.values()),
        "refusals": sum(r["kind"] == "refusal" for r in rows),
        "operator_commands": sum(r["kind"] == "operator" for r in rows),
        "host_starts": sum(r["kind"] == "host" for r in rows),
        "steps": sorted(
            ({"side": side, "step": step, "executions": v["executions"], "failed": v["failed"],
              "unfinished": v["unfinished"], "minutes": round(v["ms"] / 60000, 1)}
             for (side, step), v in steps.items()),
            key=lambda item: -item["minutes"]),
    }


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    print(json.dumps(analyse(Path(sys.argv[1])), ensure_ascii=False, indent=2))
