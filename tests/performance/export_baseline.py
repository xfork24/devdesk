#!/usr/bin/env python3
"""Produce comparable benchmark data from saved browser samples and a real workflow."""
import argparse
import hashlib
import json
import math
import platform
import sqlite3
import statistics
import subprocess
import sys
from collections import Counter, defaultdict
from contextlib import closing
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live"))
from autonomous_orchestration import stored_payload
from client import Client
from export_evidence import evidence_roots
from verify_project_regression import check_confirmation, check_merge, check_test, read_output
from workflow_observer import read_workflow_tree
from workflow_timing import audit, suspension_windows


def json_file(path):
    return json.loads(path.read_text())


def stats(values):
    ordered = sorted(value for value in values if value is not None)
    if not ordered:
        return None
    return {
        "n": len(ordered),
        "p50_ms": round(statistics.median(ordered), 3),
        "p95_ms": round(ordered[math.ceil(len(ordered) * 0.95) - 1], 3),
        "max_ms": round(ordered[-1], 3),
    }


def samples(directory):
    environment = json_file(directory / "environment.json")
    inventory = json_file(directory / "inventory.json")
    with (directory / "samples.jsonl").open() as stream:
        rows = [json.loads(line) for line in stream]
    grouped = defaultdict(list)
    api = defaultdict(list)
    for row in rows:
        grouped[(row["workload"], row["cohort"], row["case_id"])].append(row)
        for call in row["rpc"]:
            api[(row["workload"], row["cohort"], call["method"])].append(call)
    summaries = []
    for (workload, cohort, identity), group in grouped.items():
        valid = [row for row in group if row["settled"] and not row["error"] and not row["browser_errors"]]
        summaries.append({
            "workload": workload, "cohort": cohort, "case_id": identity,
            "group": group[0]["group"], "name": group[0]["name"],
            "attempts": len(group), "failed_or_unsettled": len(group) - len(valid),
            "rpc_failures": dict(Counter(call["error"] for row in group
                                         for call in row["rpc"] if call["error"])),
            "first_paint": stats([row["first_ms"] for row in valid]),
            "ready": stats([row["loaded_ms"] for row in valid]),
            "last_rpc": stats([row["last_rpc_ms"] for row in valid if row["last_rpc_ms"]]),
        })
    rpc = [{"workload": workload, "cohort": cohort, "method": method,
            "attempts": len(calls), "errors": sum(bool(call["error"]) for call in calls),
            "latency": stats([call["ms"] for call in calls if not call["error"]])}
           for (workload, cohort, method), calls in sorted(api.items())]
    return {"environment": environment, "inventory": inventory, "summary": summaries,
            "rpc_summary": rpc, "samples": rows}


def read_queries(path, queries):
    result = {}
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        db.execute("BEGIN")
        for name, query in queries.items():
            count = 0
            digest = hashlib.sha256()
            for row in db.execute(query):
                count += 1
                digest.update(json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode() + b"\n")
            result[name] = {"rows": count, "sha256": digest.hexdigest()}
    return result


def fixture_manifest(root):
    databases = {}
    for path in sorted([root / "core/global.sqlite3", *root.glob("*/projects/*/engineering.sqlite3"),
                        *root.glob("core/conversations/*/engineering.sqlite3")]):
        sections = {
            "catalog": "SELECT reference,type,name,scope,refs,data FROM source_definitions ORDER BY reference",
            "experience": "SELECT id,revision,content_hash FROM governance_records WHERE type='experience' ORDER BY id",
        }
        if path.name == "engineering.sqlite3":
            sections.update({
                "work": ("SELECT id,revision,content_hash FROM governance_records WHERE type IN "
                         "('domain_entity','workflow_instance','workflow_output','workflow_execution_history') ORDER BY id"),
                "snapshots": "SELECT id,kind,capture FROM snapshots ORDER BY id",
                "turns": "SELECT id,session_id,status,started,finished FROM turns ORDER BY id",
            })
        databases[str(path.relative_to(root))] = read_queries(path, sections)
    return databases


def verified_regression(receipt, candidate, repository, expected_files):
    check_test(receipt, candidate)
    assert sorted(file["path"] for file in receipt["execution"]["files"]) == sorted(expected_files)
    for file in receipt["execution"]["files"]:
        blob = subprocess.check_output(["git", "-C", str(repository),
                                        "show", candidate + ":" + file["path"]])
        assert blob == file["content"].encode()
        assert hashlib.sha256(blob).hexdigest() == file["sha256"]
    return {"candidate": candidate, "counts": receipt["counts"],
            "operation": receipt["operation_id"], "container": receipt["container_id"],
            "image": receipt["image_digest"], "report_sha256": receipt["report_sha256"]}


def remote_delivery_evidence(client, tree, records, remote, repository, context):
    match = {row["merge_commit_sha"]: row for row in remote.get("pull_requests", []) if row["merged"]}
    if not match:
        return []
    executions = defaultdict(dict)
    for _, kind, _, data, _ in records:
        if kind == "workflow_execution_history" and data["workflow_instance_id"] in tree:
            executions[data["workflow_instance_id"]][data["id"]] = data
    for identity, view in tree.items():
        for step in view["runtime"]["steps"]:
            executions[identity][step["id"]] = step

    results = []
    for identity, attempts in executions.items():
        def result(step):
            output = read_output(client, identity, step["outputs"]["result"])
            assert output["execution_id"] == step["id"] and output["input_digest"] == step["input_digest"]
            return output["value"]

        steps = [step for step in attempts.values() if step["status"] == "completed" and step["outputs"].get("result")]
        for attempt in (step for step in steps if step["step"] == "publication"):
            publication = result(attempt)
            pr = match.get(publication["revision"])
            if pr is None or pr["number"] != publication["pull_request"]["number"]:
                continue
            regressions = []
            expected_files = context["test_configuration"]["regression"]["files"]
            for label, revision in (("regression", publication["source_revision"]),
                                    ("merge_regression", publication["revision"])):
                for step in (step for step in steps if step["step"] == label):
                    receipt = result(step)
                    if receipt.get("candidate") == revision:
                        verified = verified_regression(receipt, revision, repository, expected_files)
                        regressions.append({"step": label, "execution": step["id"], **verified})
                        break
            independent = None
            if any(step["step"] == "red" for step in steps):
                red, green = [result(next(step for step in steps if step["step"] == label))
                              for label in ("red", "green")]
                check_test(red, red["candidate"], red=True)
                check_test(green, publication["source_revision"])
                assert red["execution"]["files"] == green["execution"]["files"]
                independent = {label: {key: receipt[key] for key in ("candidate", "counts", "report_sha256")}
                               for label, receipt in (("red", red), ("green", green))}
            results.append({"instance": identity, "pr_url": pr["html_url"], "revision": publication["revision"],
                            "publication_execution": attempt["id"], "regressions": regressions,
                            "independent": independent})
    return results


def verified_delivery(client, tree, records, repository, context):
    results = []
    receipts_by_execution = {value["execution_id"]: value
                             for _, kind, _, value, _ in records if kind == "workflow_confirmation"}
    for identity, view in tree.items():
        runtime, plan = view["runtime"], view["plan"]
        steps = {step["step"]: step for step in runtime["steps"]}
        if "publication" not in steps:
            continue
        def output(key):
            step = steps[key]
            assert step["status"] == "completed", (identity, key, step["status"])
            result = read_output(client, identity, step["outputs"]["result"])
            assert (result["execution_id"], result["input_digest"]) == (step["id"], step["input_digest"])
            return result["value"]

        for spec in plan["steps"]:
            if spec.get("confirmation") == "human":
                step = steps[spec["key"]]
                check_confirmation(receipts_by_execution[step["id"]], step)
        publication = output("publication")
        merged = output("merge")
        check_merge(merged, publication)
        regressions = []
        expected_files = context["test_configuration"]["regression"]["files"]
        for key, candidate in (("regression", publication["source_revision"]),
                               ("merge_regression", publication["revision"])):
            result = verified_regression(output(key), candidate, repository, expected_files)
            regressions.append({"step": key, **result})
        independent = None
        if "red" in steps and "green" in steps:
            red, green = output("red"), output("green")
            check_test(red, red["candidate"], red=True)
            check_test(green, publication["source_revision"])
            assert red["execution"]["files"] == green["execution"]["files"]
            assert red["candidate"] != green["candidate"] and red["container_id"] != green["container_id"]
            independent = {label: {key: result[key] for key in ("candidate", "counts", "report_sha256")}
                           for label, result in (("red", red), ("green", green))}
        results.append({"instance": identity, "revision": publication["revision"],
                        "pr_url": merged["pull_request"]["url"], "regressions": regressions,
                        "independent": independent})
    all_regression = [item for result in results for item in result["regressions"]]
    assert len(all_regression) >= 4
    assert len({item["container"] for item in all_regression}) == len(all_regression)
    return results


def workflow(context, live_data, power_log, remote):
    project, root = context["project"], context["root"]
    _, path = evidence_roots(live_data, project)
    client = Client(context["url"], project, domain_epoch=context["domain_epoch"])
    tree = read_workflow_tree(client, root)
    manager = client.rpc("query.orchestration", {"root_instance_id": root})["record"]
    with closing(sqlite3.connect((path / "engineering.sqlite3").as_uri() + "?mode=ro", uri=True)) as db:
        raw = db.execute("SELECT id,type,definition_id,data,created_at FROM governance_records")
        records = [(identity, kind, owner, json.loads(body), at) for identity, kind, owner, body, at in raw]
        command_names = dict(db.execute("SELECT id,name FROM governance_records WHERE type='command_context'"))
        by_id = {identity: (kind, owner, value, at) for identity, kind, owner, value, at in records}
        started = by_id[root][3]
        completion = {owner: at for _, kind, owner, _, at in records if kind == "workflow_completion" and owner in tree}
        manager_id = manager["id"]
        manager_data = manager["data"]
        status = tree[root]["runtime"]["status"]
        settled = status == "completed" and manager_data["status"] == "closed"
        escalations = [{"id": identity, "at_ms": at, "execution": data["recovery_execution_id"],
                        "title": data["interaction"]["title"], "summary": data["interaction"]["review_summary"]}
                       for identity, kind, owner, data, at in records
                       if kind == "controller_interaction" and owner == manager_id
                       and "recovery_execution_id" in data]
        steps = []
        for identity, view in tree.items():
            for step in view["runtime"]["steps"]:
                definition = next(item for item in view["plan"]["steps"] if item["node_id"] == step["node_id"])
                steps.append({"instance": identity, "workflow_ref": view["runtime"]["workflow_ref"],
                              "stage": definition.get("stage"), "name": definition.get("name"),
                              **{k: step.get(k) for k in ("id", "step", "status", "round", "started", "finished",
                                                        "session_id", "turn_id", "agent_revision_id", "failure_code")}})
        history = [{key: data.get(key) for key in ("id", "step", "status", "round", "started", "finished",
                                                   "failure_code", "workflow_instance_id", "turn_id")}
                   for _, kind, _, data, _ in records if kind == "workflow_execution_history"]
        by_execution = {step["id"]: step for step in history + steps}
        approvals = []
        for decision, kind, request, value, signed in records:
            if kind != "workflow_human_decision" or request not in by_id:
                continue
            pending = by_id[request]
            execution = pending[2]["request"]["arguments"].get("execution_id")
            step = by_execution.get(execution, {})
            ready = step.get("finished")
            requested = pending[3]
            approvals.append({"step": step.get("step"), "execution": execution,
                              "request_id": request, "signature_id": decision, "ready_at_ms": ready,
                              "requested_at_ms": requested, "signed_at_ms": signed,
                              "manager_preparation_ms": max(0, requested - ready) if ready else 0,
                              "external_response_ms": signed - requested, "status": pending[2]["status"]})
        approvals.sort(key=lambda entry: entry["requested_at_ms"])
        session_ids = {step["session_id"] for step in steps if step["session_id"]} | {manager_data["session_id"]}
        previous_turns = {item["turn_id"] for item in history if item["turn_id"]}
        all_turns = list(db.execute("SELECT id,session_id,status,started,finished FROM turns"))
        session_ids.update(row[1] for row in all_turns if row[0] in previous_turns)
        turns = [dict(zip(("id", "session", "status", "started", "finished"), row))
                 for row in all_turns if row[1] in session_ids]
        workers = [row for row in db.execute("SELECT session_id,status,started,finished,writer_revoked FROM executions")
                   if row[0] in session_ids]
        calls = [{**{k: data.get(k) for k in ("handler", "status", "started", "finished")},
                  "error_code": (data.get("error") or {}).get("code"), "id": identity}
                 for identity, kind, _, data, _ in records if kind == "platform_call" and data.get("root_instance_id") == root]
        native_methods = Counter(data["method"] for _, kind, owner, data, _ in records
                                 if kind == "controller_tool_call" and owner == manager_id and data["status"] == "succeeded")
        command_contexts = []
        for identity, kind, _, raw_data, at in records:
            if kind != "command_context" or at < started:
                continue
            data = stored_payload(db, raw_data)
            actor = (data.get("context") or data.get("origin") or {}).get("actor") or {}
            if actor.get("kind") == "human":
                command_contexts.append(command_names[identity])
        external_inputs = [{"id": identity, "at_ms": at}
                           for identity, kind, owner, _, at in records
                           if kind == "controller_input" and owner == manager_id]
        manager_view = client.rpc("query.session", {"id": manager_data["session_id"], "limit": 1})
        binding = (manager_view.get("session") or {}).get("runtime_binding") or {}
        closure_at = db.execute("SELECT max(time) FROM events WHERE target=?", (manager_id,)).fetchone()[0]
        workflow_finished = completion.get(root)
        finished = None
        if settled:
            assert workflow_finished and all(row[4] for row in workers)
            finished = max(workflow_finished, closure_at or 0, max((row[3] or 0 for row in workers), default=0))
        def timing_through(endpoint):
            if endpoint is None:
                return None
            events = [row[0] for row in db.execute("SELECT time FROM events WHERE time BETWEEN ? AND ?", (started, endpoint))]
            suspensions = suspension_windows(power_log.read_text() if power_log else "", events, started, endpoint)
            return audit(started, endpoint, [row for row in approvals if row["signed_at_ms"] <= endpoint], suspensions)

        timing = timing_through(finished)
        remote_merges = [row for row in remote.get("pull_requests", []) if row["merged"]]
        feature_merge = next((row for row in remote_merges if row["base_branch"] == context["mainline"]), None)
        remote_at = (round(datetime.fromisoformat(feature_merge["merged_at"].replace("Z", "+00:00")).timestamp() * 1000)
                     if feature_merge else None)
        remote_timing = timing_through(remote_at)
        turn_start = {turn["id"]: turn["started"] for turn in turns}
        wakeups = [{"delivery": delivery, "turn_id": turn, "queued_at_ms": queued,
                    "started_at_ms": turn_start[turn], "queue_ms": turn_start[turn] - queued}
                   for delivery, turn, queued in db.execute(
                       "SELECT id,turn_id,created_at FROM orchestration_wakeups WHERE controller_id=?",
                       (manager_id,)) if turn_start.get(turn) is not None]
    delivery = []
    delivery_error = None
    remote_evidence = remote_delivery_evidence(client, tree, records, remote, path / "repository", context)
    if settled:
        try:
            delivery = verified_delivery(client, tree, records, path / "repository", context)
        except (AssertionError, KeyError, RuntimeError, subprocess.CalledProcessError) as failure:
            delivery_error = str(failure)[:250] or failure.__class__.__name__
    return {
        "project": project, "source_project": context["source_project"], "feature": context["feature"],
        "root": root, "branch": context["mainline"], "workflow_ref": context["workflow_ref"],
        "standard_ref": context["standard_ref"], "status": status, "manager_status": manager_data["status"],
        "role_agent_bindings": context["bindings"], "test_configuration": context["test_configuration"],
        "manager_agent": manager_data["agent_revision_id"],
        "manager_harness": (binding.get("installation") or {}).get("key", {}).get("provider"),
        "manager_model": binding.get("model"), "manager_epoch": manager_data["epoch"],
        "manager_successful_calls": dict(native_methods), "external_steering_count": len(external_inputs),
        "external_steering": external_inputs, "recovery_escalations": escalations,
        "human_command_contexts": command_contexts, "started_at_ms": started, "completed_at_ms": workflow_finished,
        "settled_at_ms": finished, "timing": timing, "approvals": approvals,
        "remote_feature_merge_at_ms": remote_at, "remote_feature_merge_timing": remote_timing,
        "instances": [{"id": identity, "workflow_ref": view["runtime"]["workflow_ref"],
                       "status": view["runtime"]["status"],
                       "steps": dict(Counter(item["status"] for item in view["runtime"]["steps"]))}
                      for identity, view in tree.items()],
        "steps": steps, "earlier_attempts": history, "native_turns": turns, "platform_calls": calls,
        "manager_wakeups": wakeups, "manager_queue_latency": stats([item["queue_ms"] for item in wakeups]),
        "deliveries": delivery, "remote_delivery_evidence": remote_evidence,
        "delivery_verification_error": delivery_error,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--browser", type=Path, action="append", required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--context", type=Path, required=True)
    parser.add_argument("--live-data", type=Path, required=True)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--power-log", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    artifacts = json_file(args.artifacts)
    report = {
        "schema_version": 1,
        "measurement_contract": "devdesk-software-development-performance-v1",
        "artifacts": artifacts,
        "machine": {"os": platform.platform(), "arch": platform.machine()},
        "fixture": fixture_manifest(args.fixture.resolve()),
        "browser": [samples(directory) for directory in args.browser],
        "workflow": workflow(json_file(args.context), args.live_data, args.power_log, artifacts.get("remote", {})),
    }
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
