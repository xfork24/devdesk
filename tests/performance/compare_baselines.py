#!/usr/bin/env python3
"""Join two published baselines by scenario identity and report cohort differences."""
import argparse
import json
from pathlib import Path


def delta(old, new):
    if old is None or new is None:
        return None
    return {"old_ms": old, "new_ms": new, "delta_ms": round(new - old, 3),
            "delta_percent": round((new - old) / old * 100, 2) if old else None}


def browser_cases(report):
    return {(row["workload"], row["cohort"], row["case_id"]): (section["environment"], row)
            for section in report["browser"] for row in section["summary"]}


def reference_cases(report):
    return {(section["environment"]["workload"], row["sample_key"])
            for section in report["browser"] for row in section["inventory"]["references"]}


def comparable_environment(report, environment):
    return {
        "fixture": report["fixture"],
        "machine": report["artifacts"]["machine"],
        "host_profile": report["artifacts"]["browser"]["profile"],
        **{name: environment.get(name) for name in
           ("chromium", "node", "project", "feature", "other_project", "other_feature", "viewport")},
    }


def compare(old, new):
    if (old["schema_version"], old["measurement_contract"]) != (
            new["schema_version"], new["measurement_contract"]):
        raise SystemExit("Measurement contracts differ. Compare only metrics with identical definitions.")
    before, after = browser_cases(old), browser_cases(new)
    rows = []
    for key in sorted(before.keys() & after.keys()):
        old_env, prior = before[key]
        new_env, latest = after[key]
        old_case, new_case = comparable_environment(old, old_env), comparable_environment(new, new_env)
        differences = [name for name in old_case if old_case[name] != new_case[name]]
        rows.append({
            "workload": key[0], "cohort": key[1], "case_id": key[2],
            "cohort_differences": differences,
            "old_attempts": prior["attempts"], "new_attempts": latest["attempts"],
            "old_errors": prior["failed_or_unsettled"], "new_errors": latest["failed_or_unsettled"],
            **{f"{stage}_{percentile}": delta((prior[stage] or {}).get(percentile),
                                              (latest[stage] or {}).get(percentile))
               for stage in ("first_paint", "ready") for percentile in ("p50_ms", "p95_ms", "max_ms")},
        })
    old_flow, new_flow = old["workflow"], new["workflow"]
    old_flow_artifacts, new_flow_artifacts = old["artifacts"], new["artifacts"]
    flow_differences = [
        field for field in ("workflow_ref", "standard_ref", "manager_harness", "manager_model",
                            "role_agent_bindings", "test_configuration", "external_steering_count")
        if old_flow.get(field) != new_flow.get(field)
    ]
    for field in ("git_fixture_base", "requirement_sha256", "machine"):
        if old_flow_artifacts.get(field) != new_flow_artifacts.get(field):
            flow_differences.append(field)
    if old_flow_artifacts["workflow"]["profile"] != new_flow_artifacts["workflow"]["profile"]:
        flow_differences.append("host_profile")
    old_references, new_references = reference_cases(old), reference_cases(new)
    return {"browser": rows, "removed_cases": sorted(before.keys() - after.keys()),
            "added_cases": sorted(after.keys() - before.keys()),
            "removed_reference_targets": sorted(old_references - new_references),
            "added_reference_targets": sorted(new_references - old_references),
            "workflow": {
                "cohort_differences": flow_differences,
                "old_status": old_flow["status"], "new_status": new_flow["status"],
                "old_delivery_verified": bool(old_flow["deliveries"]),
                "new_delivery_verified": bool(new_flow["deliveries"]),
                "net": delta((old_flow["timing"] or {}).get("workflow_net_ms"),
                             (new_flow["timing"] or {}).get("workflow_net_ms")),
                "through_remote_merge": delta(
                    (old_flow.get("remote_feature_merge_timing") or {}).get("workflow_net_ms"),
                    (new_flow.get("remote_feature_merge_timing") or {}).get("workflow_net_ms")),
            }}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    args = parser.parse_args()
    print(json.dumps(compare(json.loads(args.old.read_text()), json.loads(args.new.read_text())),
                     ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
