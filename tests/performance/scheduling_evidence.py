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
            if name.startswith(("scheduler.", "owner.", "driver.", "workflow.step.", "workflow.header")) or name == "read_model.scheduling_hints":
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
    by_root = {}
    per_project = Counter()
    for key, items in runs.items():
        items.sort()
        by_root[key] = {"visits": len(items), "first_worker_from_window_ms": items[0][0] - start,
                        "completion_gaps_ms": distribution([b[1] - a[1] for a,b in zip(items,items[1:])])}
        per_project[key.split(":", 1)[0]] += len(items)
        gaps.extend(max(0, b[0] - a[1]) for a, b in zip(items, items[1:]))
    return {
        "scope": "Worker starts in offered window. Gaps use consecutive runs of one key. "
                 "Legacy keys cover a project, new driver keys cover one root. "
                 "Nested timings overlap. Driver runs include rechecks without commits.",
        "driver_ms": distribution(durations), "same_key_gap_ms": distribution(gaps),
        "driver_read_checkouts": distribution(leases), "wake_delay_ms": distribution(delays),
        "driver_runs_by_project": dict(per_project), "by_worker": by_root,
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


def dispatch_phases(lines, dispatches, start, end):
    """Match field clocks only for the gate-free W1 control graph. No synthetic matches."""
    runs = defaultdict(list)
    occupied = 0
    for line in lines:
        if not line.startswith("{"):
            continue
        try:
            record = json.loads(line)
        except ValueError:
            continue
        project, sep, root = record.get("stage", "").partition(":driver:workflow-driver:")
        if not sep or record.get("context") != "scheduler_stage":
            continue
        a = record["started_at_ms"]
        b = a + record["measurement"]["total_ms"]
        runs[project, root.rsplit(":", 1)[0]].append((a, b))
        occupied += max(0, min(end, b) - max(start, a))
    for intervals in runs.values():
        intervals.sort()
    parts = defaultdict(list)
    counts = Counter()
    for item in dispatches:
        intervals = runs[item["project"], item["instance"]]
        a, b = item["dependency_accept_field_ms"], item["started_field_ms"]
        def match(at):
            return [i for i, (left, right) in enumerate(intervals) if left <= at <= right + 1]
        x, y = match(a), match(b)
        if len(x) != 1 or len(y) != 1 or a > b or x[0] > y[0]:
            counts["unknown"] += 1
            continue
        i, j = x[0], y[0]
        if i == j:
            counts["same_visit"] += 1
            parts["same_visit_ms"].append(b - a)
        elif j == i + 1 and intervals[i][1] <= intervals[j][0]:
            counts["adjacent"] += 1
            parts["after_accept_ms"].append(max(0, intervals[i][1] - a))
            parts["between_visits_ms"].append(intervals[j][0] - intervals[i][1])
            parts["before_dispatch_ms"].append(b - intervals[j][0])
        elif j > i + 1:
            counts["multiple_visits"] += 1
        else:
            counts["unknown"] += 1
    return {"counts": dict(counts), "driver_slots": occupied / (end - start),
            **{key: distribution(values) for key, values in parts.items()}}


def read_target(n, clients, roots, methods, uniform):
    if uniform:
        # Visit each (root, method) once per matrix. Rotate the method between sweeps.
        return roots[n % len(roots)], methods[(n % len(roots) + n // len(roots)) % len(methods)]
    return roots[(n % clients + n // clients) % len(roots)], methods[n % len(methods)]
