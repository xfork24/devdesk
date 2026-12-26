"""Local paired diagnostics on macOS. Refuse to start a case on a busy machine."""

import argparse
import json
import os
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import threading
import time
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path

import host_tuning_services as services
from workbench_release import ROOT, sha256

# The first four cases compare the old and new defaults. The others change
# one knob at a time, or increase history and vary workflow length.
PAIRED = ["hot", "ten", "burst", "services", "ten-20", "ten-10x", "ten-10x-20"]
TUNING = {
    "hot-one": {"project_submitters": 1},
    "hot-four": {"project_submitters": 4},
    "ten-64": {"host_connections": 64},
    "ten-eight": {"project_readers": 8},
    **{f"services-{n}": {"service_slots": n} for n in (4, 12, 16)},
}


def save(path, data):
    temp = path.with_suffix(".tmp")
    temp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    temp.replace(path)


def append(path, data):
    with path.open("a") as stream:
        print(json.dumps(data), file=stream)


def observe():
    # iostat's first line is the average since boot. Only use the next interval.
    io = (
        subprocess.check_output(["iostat", "-c", "2", "-w", "1"], text=True)
        .splitlines()[-1]
        .split()
    )
    procs = subprocess.check_output(["ps", "-A", "-o", "comm="], text=True)
    busy = [
        Path(p).name
        for p in procs.splitlines()
        if re.search(r"(^|/)(rustc|cargo|host-tests|devdesk_host-[a-f0-9]{16})$", p)
    ]
    return {
        "time": datetime.now(timezone.utc).isoformat(),
        "load": os.getloadavg(),
        "idle": float(io[-4]),
        "disk_mib_s": float(io[2]),
        "disk_tps": float(io[1]),
        "swap": subprocess.check_output(
            ["sysctl", "-n", "vm.swapusage"], text=True
        ).strip(),
        "free_gib": round(shutil.disk_usage(ROOT).free / 2**30, 2),
        "builders": busy,
    }


def quiet(row):
    return (
        row["load"][0] < min(8, os.cpu_count())
        and row["idle"] >= 50
        and not row["builders"]
        and row["free_gib"] >= 6
    )


def gate(path, seconds):
    since = time.monotonic()
    while True:
        row = observe()
        append(path, row)
        print(
            "load",
            round(row["load"][0], 2),
            "idle",
            row["idle"],
            "builders",
            row["builders"],
            flush=True,
        )
        if not quiet(row):
            raise SystemExit(
                "Busy machine. No new load started. Re-run with the same output to resume."
            )
        remaining = seconds - (time.monotonic() - since)
        if remaining <= 0:
            return
        time.sleep(min(15, remaining))


def monitor(stop, path):
    while not stop.is_set():
        row = observe()
        row["processes"] = [
            p.strip()
            for p in subprocess.check_output(
                ["ps", "-A", "-o", "pid=,%cpu=,rss=,comm="], text=True
            ).splitlines()
            if "host-tests" in p or "/bin/before-build" in p or "/bin/after-build" in p
        ]
        append(path, row)
        stop.wait(1)


def w1(inputs, root, output, rev, case, seconds, cycles, owner_wal=False, *, layout=68, trace=True):
    hot = case.startswith("hot") or case in ("burst", "compete")
    steps = 20 if case.endswith("-20") else 256
    scale = 10 if "10x" in case else 1
    spec = f"{'hot' if hot else 'ten'}-{steps}-{scale}"
    if owner_wal and rev == "after":
        # Different physical formats require independently created, stopped fixtures.
        spec += f"-owner-v{layout}"
    command = [
        sys.executable,
        "-B",
        str(ROOT / "tests/performance/joint_frontends.py"),
        "--test-binary",
        str(inputs / "bin" / (rev + "-test")),
        "--output",
        str(output),
        "--clients",
        "100",
        *(["--trace"] if trace else []),
        "--seconds",
        str(seconds),
        "--scale",
        str(scale),
        "--steps",
        str(steps),
        "--seed-cache",
        str(root / "seeds" / spec),
    ]
    command.extend(["--hot-project"] if hot else ["--projects", "10"])
    if steps == 20:
        command.append("--renew")
    if case == "compete":
        command.append("--pure-competition")
    if case in ("burst", "compete"):
        command.extend(["--burst-cycles", str(cycles)])
    env = {k: v for k, v in os.environ.items() if not k.startswith("DEVDESK_")}
    if owner_wal and rev == "after":
        env["DEVDESK_SQLITE_OWNER_WAL"] = "1"
    env["DEVDESK_W1_TUNING"] = json.dumps(TUNING.get(case, {}))
    with output.with_suffix(".log").open("w") as log:
        subprocess.run(
            command, check=True, stdout=log, stderr=subprocess.STDOUT, env=env
        )
    summary = json.loads((output / "summary.json").read_text())
    if summary["failure_count"] or summary["cleanup_failure_count"]:
        raise RuntimeError(f"failed W1: {output}")
    if owner_wal and rev == "after":
        totals = {"workflow": 0, "context": 0}
        files = list((output / "dataset").rglob("owners-v1/*.sqlite3"))
        for path in files:
            with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
                if db.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
                    raise RuntimeError("Owner database integrity check failed")
                totals[path.name.split("-")[0]] += db.execute(
                    "SELECT count(*) FROM outbox"
                ).fetchone()[0]
            db.close()
        save(output / "owner-wal.json", {
            "files": len(files), "operations": totals,
            "bytes": sum(p.stat().st_size for p in files),
        })
        if not totals["context"] or (case not in ("burst","compete") and not totals["workflow"]):
            raise RuntimeError(f"Missing owner coverage: {totals}")
    if rev == "after":
        actual = json.loads((output / "effective-tuning.json").read_text())
        expected = {
            "project_readers": 6,
            "project_submitters": 2,
            "host_connections": 96,
        }
        expected.update(TUNING.get(case, {}))
        if not expected.items() <= actual.items():
            raise RuntimeError(f"wrong W1 profile: {actual}")
    return summary


def metrics(case, result):
    if case.startswith("services"):
        for phase in [
            "mixed",
            *(p + n for p in ("first-", "solo-") for n in services.DOMAINS),
        ]:
            for domain, item in result[phase].items():
                for p in ["p95_ms", "p99_ms"]:
                    yield f"{phase}.{domain}.client.{p}", item["client"][p]
                    for k in ["queue", "execute"]:
                        yield f"{phase}.{domain}.{k}.{p}", item["server"][k][p]
                yield f"{phase}.{domain}.rps", item["rps"]
                if phase == "mixed":
                    yield (
                        f"mixed.{domain}.arrivals_during_hot_backlog",
                        item["arrivals_during_hot_backlog"],
                    )
        yield "new_workers_mixed", result["new_workers_mixed"]
        return
    if case == "compete":
        for percentile in ("p95_ms", "p99_ms"):
            yield "compete_group." + percentile, result["burst"]["compete_group"][percentile]
        return
    if case != "burst" and result.get("storage_trace"):
        for stage, sample in result["storage_trace"]["per_request_stage_totals"][
            "write"
        ].items():
            yield "write." + stage + ".p95_ms", sample["p95_ms"]
    for k in (
        ["read_group", "write_group", "compete_group"]
        if case == "burst"
        else ["read", "write"]
    ):
        data = result.get("burst", result)[k]
        for p in ["p95_ms", "p99_ms"]:
            yield k + "." + p, data[p]
    yield (
        "state_commits_per_second",
        result["committed_work_per_second"]["workflow_state_commits"],
    )
    yield "dispatch.p95_ms", result["dependency_accept_to_dispatch"]["p95_ms"]
    yield "peak_rss_kib", result["host_rss_peak_kib"]
    yield "max_wal_bytes", result["max_wal_bytes"]


def report(root):
    measurements = defaultdict(dict)
    for path in root.glob("*/ok.json"):
        run = json.loads(path.read_text())
        measurements[run["case"], run["rev"]][run["round"]] = run["metrics"]
    comparison = {}
    for case in PAIRED + list(TUNING):
        control = (case.split("-")[0], "after") if case in TUNING else (case, "before")
        baseline = measurements[control]
        candidate = measurements[case, "after"]
        rounds = sorted(baseline.keys() & candidate.keys())
        if not rounds:
            continue
        fields = {}
        for key in baseline[rounds[0]]:
            left = [baseline[r][key] for r in rounds]
            right = [candidate[r][key] for r in rounds]
            if None in left + right:
                continue
            a, b = statistics.median(left), statistics.median(right)
            fields[key] = {
                "control": a,
                "candidate": b,
                "change_percent": round((b / a - 1) * 100, 2) if a else None,
                "control_samples": left,
                "candidate_samples": right,
            }
        comparison[case] = {"control": control, "rounds": rounds, "metrics": fields}
    save(root / "comparison.json", comparison)
    lines = [
        "# 单 Host 本机配对诊断",
        "",
        (
            "仅汇总两侧均成功的同轮样本。表中为各轮指标的中位数。正值表示指标上升。"
            "少于三轮仅供排查。参数试验以新版默认值为对照。"
        ),
        "",
        "| 场景 | 对照 | 配对轮数 | 指标 | 对照值 | 试验值 | 变化 |",
        "| --- | --- | ---: | --- | ---: | ---: | ---: |",
    ]
    for case, data in comparison.items():
        for key, values in data["metrics"].items():
            change = values["change_percent"]
            delta = f"{change:+.2f}%" if change is not None else "—"
            lines.append(
                f"| {case} | {'/'.join(data['control'])} | {len(data['rounds'])} | "
                f"{key} | {values['control']:.3f} | {values['candidate']:.3f} | {delta} |"
            )
    (root / "comparison.md").write_text("\n".join(lines) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--seconds", type=int, default=30, choices=range(10, 61))
    parser.add_argument("--cycles", type=int, default=30, choices=range(1, 31))
    parser.add_argument(
        "--cases",
        nargs="+",
        choices=PAIRED + list(TUNING),
        default=PAIRED + list(TUNING),
    )
    parser.add_argument("--rounds", type=int, default=3, choices=range(1, 11))
    parser.add_argument("--owner-wal", action="store_true",
                        help="Use separate, fresh owner WAL fixtures for the candidate and verify routing")
    args = parser.parse_args()
    inputs, root = args.inputs.resolve(), args.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.stat().st_mode & 0o077:
        raise SystemExit("Use a private output directory (0700)")
    files = [
        inputs / "bin" / f"{rev}-{kind}"
        for rev in ("before", "after")
        for kind in ("build", "test")
    ]
    files += [inputs / "packages" / (d + ".zip") for d in services.DOMAINS]
    files += [Path(__file__), Path(services.__file__)]
    files.extend(
        Path(__file__).with_name(name)
        for name in (
            "joint_frontends.py",
            "scheduling_evidence.py",
            "domain_service_calls.py",
            "workbench_release.py",
            "workflow_runtime.py",
        )
    )
    files.append(inputs / "revisions.json")
    identity = {
        "seconds": args.seconds,
        "cycles": args.cycles,
        "hashes": {f.name: sha256(f) for f in files},
    }
    if args.owner_wal:
        identity["owner_wal"] = True
    manifest = root / "manifest.json"
    if manifest.exists() and json.loads(manifest.read_text()) != identity:
        raise SystemExit("Artifact or workload changed. Use a fresh output directory.")
    save(manifest, identity)
    if len({identity["hashes"][f"{rev}-test"] for rev in ("before", "after")}) != 2 or (
        identity["hashes"]["before-build"] == identity["hashes"]["after-build"]
    ):
        raise SystemExit("Expected distinct binaries for each revision")
    gate(root / "gate.jsonl", 120)
    for r in range(1, args.rounds + 1):
        for case in args.cases:
            order = ["before", "after"] if r % 2 else ["after", "before"]
            for rev in ["after"] if case in TUNING else order:
                output = root / f"{r}-{case}-{rev}"
                if (output / "ok.json").exists():
                    continue
                if output.exists():
                    failed = root / f"failed-{output.name}-{time.time_ns()}"
                    output.rename(failed)
                    for suffix in (".log", ".system.jsonl"):
                        log = output.with_suffix(suffix)
                        if log.exists():
                            log.rename(failed.with_suffix(suffix))
                gate(root / "gate.jsonl", 0)
                print(output, flush=True)
                stop = threading.Event()
                observer = threading.Thread(
                    target=monitor, args=(stop, output.with_suffix(".system.jsonl"))
                )
                observer.start()
                try:
                    if case.startswith("services"):
                        slots = TUNING.get(case, {}).get("service_slots", 8)
                        result = services.run(
                            inputs / "bin" / (rev + "-build"),
                            inputs / "packages",
                            output,
                            slots,
                        )
                    else:
                        result = w1(
                            inputs, root, output, rev, case, args.seconds, args.cycles, args.owner_wal
                        )
                    save(
                        output / "ok.json",
                        {
                            "case": case,
                            "rev": rev,
                            "round": r,
                            "metrics": dict(metrics(case, result)),
                        },
                    )
                except Exception as exc:
                    output.mkdir(exist_ok=True)
                    save(
                        output / "failure.json",
                        {
                            "case": case,
                            "revision": rev,
                            "round": r,
                            "error_type": type(exc).__name__,
                        },
                    )
                    raise
                finally:
                    stop.set()
                    observer.join()
                    report(root)


if __name__ == "__main__":
    main()
