#!/usr/bin/env python3
"""Regression gate for one run_all.sh output directory.

    check_thresholds.py RUN_DIR [--baseline PATH]
    check_thresholds.py --make-baseline RUN_DIR RUN_DIR RUN_DIR [--baseline PATH]

Exits 1 when a metric is above 1.5 times its baseline value, or when a file or a
metric the gate reads is missing. A new baseline holds the median of three runs
and leaves out a metric whose maximum exceeds 1.5 times that median; it is made
only from runs whose run.log ends with "finished failed=0".
"""
import argparse
import json
import math
import statistics
import sys
from pathlib import Path
from typing import NamedTuple

LIMIT = 1.5
DEFAULT_BASELINE = Path(__file__).resolve().parents[2] / "docs/benchmarks/baseline.json"
SERVICE = "service-calls/summary.json"
HANDOFF = "workflow-handoffs/summary.json"
NAVIGATION = "navigation/browser/summary.json"
MIXED_PROFILES = ("1x", "10x", "10x-20steps")
WARM = "warm | "


class Metric(NamedTuple):
    name: str
    file: str
    path: tuple[str, ...]


def table_metrics() -> list[Metric]:
    """Every gated metric with a fixed name; warm page scenes come from the runs."""
    metrics = [
        Metric(f"service-calls.closed_loop.{level}.client.{field}", SERVICE,
               ("calls", "closed_loop", level, "client", field))
        for level in ("1", "4")
        for field in ("p50_ms", "p95_ms")
    ]
    metrics.append(Metric(
        "service-calls.reads_large_history.service.list_requests.parallel.p50_ms", SERVICE,
        ("calls", "reads_large_history", "service.list_requests", "parallel", "p50_ms")))
    metrics.append(Metric("workflow-handoffs.p95_ms", HANDOFF, ("p95_ms",)))
    for profile in MIXED_PROFILES:
        file = f"mixed-load-{profile}/summary.json"
        for path in (("read", "p95_ms"), ("dependency_accept_to_dispatch", "p50_ms")):
            metrics.append(Metric(".".join((f"mixed-load-{profile}", *path)), file, path))
    return metrics


def scene_metric(scene: str) -> Metric:
    return Metric(f"navigation.{scene}.loaded.p95_ms", NAVIGATION, (scene, "loaded", "p95_ms"))


def is_number(value: object) -> bool:
    return (isinstance(value, (int, float)) and not isinstance(value, bool)
            and math.isfinite(value))


def read_run(directory: Path) -> tuple[dict[str, object], list[str]]:
    """The summary files the gate reads, and what could not be read."""
    documents, problems = {}, []
    for file in sorted({metric.file for metric in table_metrics()} | {NAVIGATION}):
        try:
            documents[file] = json.loads((directory / file).read_text())
        except (OSError, ValueError) as error:
            problems.append(f"missing file {directory / file}: {error}")
    return documents, problems


def lookup(documents: dict[str, object], metric: Metric) -> float | None:
    value = documents.get(metric.file)
    for key in metric.path:
        if not isinstance(value, dict):
            return None
        value = value.get(key)
    return value if is_number(value) else None


def warm_scenes(documents: dict[str, object]) -> list[str]:
    navigation = documents.get(NAVIGATION)
    if not isinstance(navigation, dict):
        return []
    return [scene for scene in navigation if scene.startswith(WARM)]


def read_baseline(path: Path) -> list[tuple[Metric, float]]:
    entries = json.loads(path.read_text())
    if not isinstance(entries, list) or not entries:
        raise ValueError("a baseline is a non-empty array")
    baseline = []
    for entry in entries:
        metric = Metric(entry["name"], entry["file"], tuple(entry["path"]))
        if not is_number(entry["value"]):
            raise ValueError(f"no value for {metric.name}")
        baseline.append((metric, entry["value"]))
    return baseline


def check(run: Path, baseline_path: Path) -> int:
    try:
        baseline = read_baseline(baseline_path)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"FAIL unusable baseline {baseline_path}: {error!r}")
        return 1
    documents, problems = read_run(run)
    gated = {metric.name for metric, _ in baseline}
    # A metric the baseline left out as noisy still proves that its step measured.
    unmeasured = [metric for metric in table_metrics()
                  if metric.name not in gated and lookup(documents, metric) is None]
    problems += [f"missing metric {metric.name}" for metric in unmeasured]
    if not warm_scenes(documents):
        problems.append(f"missing metric: no warm scene in {NAVIGATION}")
    for metric, expected in baseline:
        value = lookup(documents, metric)
        if value is None:
            problems.append(f"missing metric {metric.name}")
        elif value > expected * LIMIT:
            problems.append(
                f"regression {metric.name}: {value:g} ms is above {LIMIT} x baseline {expected:g} ms")
    for problem in problems:
        print(f"FAIL {problem}")
    if problems:
        return 1
    print(f"ok {len(baseline)} metrics within {LIMIT} x of {baseline_path}")
    return 0


def finished_cleanly(run: Path) -> bool:
    """Benchmarks write their summary even when they fail, so ask run_all.sh's log."""
    try:
        lines = (run / "run.log").read_text().splitlines()
    except (OSError, ValueError):
        return False
    return bool(lines) and lines[-1].endswith("finished failed=0")


def make_baseline(runs: list[Path], baseline_path: Path) -> int:
    loaded = [read_run(run) for run in runs]
    problems = [f"failed or unfinished run {run}: run.log does not end with 'finished failed=0'"
                for run in runs if not finished_cleanly(run)]
    problems += [problem for _, found in loaded for problem in found]
    documents = [document for document, _ in loaded]
    scenes = list(dict.fromkeys(scene for document in documents for scene in warm_scenes(document)))
    if not scenes:
        problems.append(f"missing metric: no warm scene in {NAVIGATION}")
    measured = [(metric, [lookup(document, metric) for document in documents])
                for metric in [*table_metrics(), *map(scene_metric, scenes)]]
    for metric, values in measured:
        problems += [f"missing metric {metric.name} in {run}"
                     for run, value in zip(runs, values) if value is None]
    if problems:
        for problem in problems:
            print(f"FAIL {problem}")
        print("no baseline written")
        return 1
    entries, noisy = [], []
    for metric, values in measured:
        median = statistics.median(values)
        if max(values) > median * LIMIT:
            noisy.append(f"left out {metric.name}: {', '.join(f'{v:g}' for v in values)} ms")
        else:
            entries.append({"name": metric.name, "file": metric.file,
                            "path": list(metric.path), "value": median})
    for line in noisy:
        print(line)
    if not entries:
        print("FAIL every metric is too noisy, no baseline written")
        return 1
    baseline_path.parent.mkdir(parents=True, exist_ok=True)
    baseline_path.write_text(json.dumps(entries, ensure_ascii=False, indent=2) + "\n")
    print(f"wrote {len(entries)} metrics to {baseline_path}, left out {len(noisy)}")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("run", nargs="?", type=Path, help="run_all.sh output directory to check")
    source.add_argument("--make-baseline", nargs=3, type=Path, metavar="RUN_DIR",
                        help="write the baseline from three run_all.sh output directories")
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    args = parser.parse_args()
    if args.make_baseline:
        return make_baseline(args.make_baseline, args.baseline)
    return check(args.run, args.baseline)


if __name__ == "__main__":
    sys.exit(main())
