"""Offline W1 scheduler diagnostics. Running this file only prints the scenario list."""
from collections import Counter, defaultdict
import json
import math

# Open projects, actively driven projects, independent roots per active project.
SHAPES = [(1, 1, 1), (1, 1, 4), (2, 2, 2), (10, 2, 2),
          (50, 2, 2), (10, 10, 1), (10, 10, 4), (100, 10, 4)]


def scenarios(connections=False):
    shapes = ([(p, a, r) for a, r in ((2, 2), (10, 4)) for p in (10, 50, 100)]
              if connections else SHAPES)
    for total, active, roots in shapes:
        for clients in (0, 100):
            yield {"projects": total, "active-projects": active,
                   "roots-per-project": roots, "clients": clients}


def distribution(samples):
    values = sorted(samples)
    if not values:
        return {"n": 0}
    return {"n": len(values), "mean": sum(values) / len(values),
            "p50": values[(len(values) - 1) // 2],
            "p95": values[math.ceil(.95 * len(values)) - 1], "max": values[-1]}


def scheduler_trace(lines, start, end):
    """Same-worker-key gaps only. Concurrent roots are separate series."""
    totals = Counter()
    counts = Counter()
    counters = Counter()
    runs = defaultdict(list)
    durations, leases, delays = [], [], []
    refresh = defaultdict(list)
    for line in lines:
        if not line.startswith("{"):
            continue
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        at = record.get("started_at_ms")
        if at is None or not start <= at < end:
            continue
        if record.get("type") == "scheduler_project":
            refresh[record["project"]].append(record["ms"])
            continue
        if record.get("context") not in ("workflow_tick", "scheduler_stage"):
            continue
        data = record["measurement"]
        spans = data.get("spans", {})
        counters.update(data.get("counters", {}))
        for name, item in spans.items():
            if name.startswith(("scheduler.", "owner.")) or name == "read_model.scheduling_hints":
                counts[name] += item["calls"]
                totals[name] += item["total_ms"]
        if record.get("wake_delay_ms") is not None:
            delays.append(record["wake_delay_ms"])
        key = record.get("stage", "")
        if ":driver:" in key or key.endswith(":stage:8"):
            elapsed = data["total_ms"]
            runs[key].append((at, at + elapsed))
            durations.append(elapsed)
            leases.append(spans.get("sqlite.read_pool_wait", {}).get("calls", 0))
    gaps = []
    per_project = Counter()
    for key, items in runs.items():
        items.sort()
        per_project[key.split(":", 1)[0]] += len(items)
        gaps.extend(max(0, b[0] - a[1]) for a, b in zip(items, items[1:]))
    return {
        "scope": "Worker starts in offered window. Gaps use consecutive runs of one key. "
                 "Legacy keys cover a project, new driver keys cover one root. "
                 "Nested timings overlap. Driver runs include rechecks without commits.",
        "driver_ms": distribution(durations), "same_key_gap_ms": distribution(gaps),
        "driver_read_checkouts": distribution(leases), "wake_delay_ms": distribution(delays),
        "driver_runs_by_project": dict(per_project),
        "project_refresh_ms": {k: distribution(v) for k, v in refresh.items()},
        "counters": dict(counters),
        "spans": {k: {"calls": n, "total_ms": totals[k], "mean_ms": totals[k] / n}
                  for k, n in counts.items() if n},
    }


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--connections", action="store_true", help="Print the fixed-active comparison matrix")
    for case in scenarios(parser.parse_args().connections):
        print(" ".join(f"--{k} {v}" for k, v in case.items()))
