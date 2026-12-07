#!/usr/bin/env python3
"""Evaluate each workbench case against its budget and retain its slowest trace."""

import argparse
from collections import Counter, defaultdict
import json
import math
from pathlib import Path
import sys

from export_baseline import stats

CASCADED_OPERATIONS = {
    "打开 Agent 讨论",
    "团队主管 · 审批历史",
    "角色经验 · 展开快照",
}


def json_lines(path):
    with path.open() as stream:
        for line in stream:
            if not line.endswith("\n"):
                break
            if line.startswith("{"):
                yield json.loads(line)


def budget(row, references):
    if row["cohort"] == "cold-browser-context" or row["name"].startswith("项目切换 · "):
        return "navigation", 500
    if row["group"] == "引用链接":
        kind = references.get(row["name"], {}).get("kind", "")
        return ("navigation" if kind.startswith(("配置引用", "原始阅读页")) else "interaction"), 500
    if row["name"] in CASCADED_OPERATIONS:
        return "interaction", 500
    return "interaction", 200


def latency(values):
    values = sorted(value for value in values if value is not None)
    result = stats(values)
    if result:
        result["p99_ms"] = round(values[math.ceil(len(values) * .99) - 1], 3)
    return result


def abort_kind(call, calls):
    if call["error"] != "net::ERR_ABORTED":
        return call["error"]
    if any(other is not call and other["method"] == call["method"]
           and other.get("scope") == call.get("scope")
           and other.get("started_ms", 0) >= call.get("started_ms", 0)
           and not other["error"] for other in calls):
        return "client_aborted_then_same_scope_succeeded"
    return "client_aborted"


def trace_for(row, host_by_id, host_by_trace):
    requests = []
    for rpc in row["rpc"]:
        trace_id = (rpc.get("trace_id") or "").replace("-", "")
        host = host_by_id.get(str(rpc.get("request_id"))) or host_by_trace.get(trace_id)
        requests.append({
            **rpc,
            "host": host["measurement"]["spans"] if host else None,
            "host_error": host["error_code"] if host else None,
        })
    return {**row, "rpc": requests}


def summarize(directory, phase, minimum):
    rows = list(json_lines(directory / "samples.jsonl"))
    inventory = directory / "inventory.json"
    references = {}
    if inventory.exists():
        references = {row["sample_key"]: row for row in json.loads(inventory.read_text())["references"]}
    host_path = directory / "host.log"
    host_by_id = {}
    host_by_trace = {}
    if host_path.exists():
        for row in json_lines(host_path):
            if row.get("type") == "performance" and "request_id" in row:
                host_by_id[str(row["request_id"])] = row
                if row.get("trace_id"):
                    host_by_trace[row["trace_id"]] = row
    cases = defaultdict(list)
    for row in rows:
        cases[(row["workload"], row["cohort"], row["case_id"])].append(row)

    reports = []
    for (workload, cohort, case), actions in cases.items():
        category, target = budget(actions[0], references)
        if phase == "navigation" and category != phase:
            continue
        if phase == "interactions" and (cohort != "warm-browser" or category != "interaction"):
            continue
        valid = [row for row in actions if row["settled"] and not row["error"] and not row["browser_errors"]]
        errors = Counter(abort_kind(rpc, row["rpc"]) for row in actions for rpc in row["rpc"] if rpc["error"])
        failures = Counter(row.get("failure_kind") or "browser_error" for row in actions if row not in valid)
        ready = latency(row["loaded_ms"] for row in valid)
        p95 = ready["p95_ms"] if ready else None
        if failures or p95 is None:
            result = "failed_operation"
        elif len(valid) < minimum:
            result = "insufficient_samples"
        elif p95 > target:
            result = "over_budget"
        else:
            result = "passed"
        slowest = max(valid, key=lambda row: row["loaded_ms"], default=None)
        reports.append({"workload": workload, "cohort": cohort, "case_id": case,
                        "budget_ms": target, "attempts": len(actions), "successes": len(valid),
                        "first": latency(row["first_ms"] for row in valid),
                        "ready": ready, "failures": failures, "rpc_errors": errors, "result": result,
                        "slowest": trace_for(slowest, host_by_id, host_by_trace) if slowest else None})
    return reports


def missing_cases(directory, phase, reports):
    inventory = json.loads((directory / "inventory.json").read_text())
    expected = set()
    if phase in {"all", "navigation"}:
        expected.update(("cold-browser-context", "左侧入口:" + name)
                        for _, name in inventory["sidebar"])
        expected.add(("cold-browser-context", "左侧入口:领域管理 · 直接打开"))
    for reference in inventory["references"]:
        kind = reference["kind"]
        if (phase == "all" or
            (phase == "navigation" and kind.startswith(("配置引用", "原始阅读页"))) or
            (phase == "interactions" and kind == "定位来源会话")):
            expected.add(("warm-browser", "引用链接:" + reference["sample_key"]))
    for name in inventory["operations"]:
        switch = name.startswith("项目切换 · ")
        if phase == "all" or (phase == "navigation" and switch) or (phase == "interactions" and not switch):
            expected.add(("warm-browser", "常见操作:" + name))
    if phase in {"all", "interactions"}:
        expected.add(("warm-browser", "左侧入口:领域管理"))
        expected.update(("warm-browser", "左侧入口:" + name) for _, name in inventory["sidebar"])
        expected.update(("warm-browser", f"右侧顶部标签:{page} · {label}")
                        for _, page, tabs in inventory["top"] for label in tabs)
    observed = {(report["cohort"], report["case_id"]) for report in reports}
    return sorted(expected - observed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--phase", choices=["navigation", "interactions", "all"], default="all")
    parser.add_argument("--minimum", type=int, default=10)
    parser.add_argument("--enforce", action="store_true")
    args = parser.parse_args()
    if args.minimum < 1:
        parser.error("minimum must be positive")
    reports = summarize(args.directory, args.phase, args.minimum)
    print(json.dumps(reports, ensure_ascii=False, indent=2))
    if not args.enforce:
        return 0
    missing = missing_cases(args.directory, args.phase, reports)
    if missing:
        print("Unmeasured cases: " + json.dumps(missing, ensure_ascii=False), file=sys.stderr)
    return 1 if missing or any(row["result"] != "passed" for row in reports) else 0


if __name__ == "__main__":
    raise SystemExit(main())
