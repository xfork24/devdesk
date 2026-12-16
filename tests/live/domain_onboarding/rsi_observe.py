"""Inspect paired trials. --apply requires the inspected candidate digest for this exact trial."""

import argparse
import hashlib
import json
import re
import time
from collections import Counter
from functools import cache
from pathlib import Path
from uuid import NAMESPACE_URL, uuid5

from rsi import TASKS, Client, expected_result, read, revision, scenario, write
from rsi_decision import consistent
from rsi_dispatch import FIELD


def actor(out, proof, revision_id=None):
    original = read(out / "experience.json")["binding"]["agent_configuration"]
    assert proof["agent_revision_id"] == (revision_id or original["agent_revision_id"])
    assert proof["harness_ref"] == original["harness_revision_id"]
    assert proof["model_ref"] == original["model_revision_id"]
    assert proof["output_id"] and proof["native_session"]


def paired(out, state, *, audit_failure=None, client=None, method_terms=None):
    if audit_failure:
        assert state["status"] == "finished"
        assert state["outcome"] in {"inconclusive", "rejected"}
        assert state["evaluation_report"]["decision"] == state["outcome"]
        assert not state.get("independent_review")
        assert not any(
            state.get(key) for key in ("adoption", "adoption_preview", "use_receipt")
        )
    baseline, candidate = state["baseline_verification"], state["verification"]
    assert len(baseline) == len(candidate) == 15
    proposal = state["proposal_output"]
    actor(out, proposal)
    personal = out.name != "dispatch"
    changes = state["candidate"]
    if personal and not audit_failure:
        assert changes["classification"] == "project"
        terms = method_terms or (TASKS[out.name][2],)
        assert changes["body"] and all(term in changes["body"] for term in terms)
    elif not personal and not audit_failure:
        assert changes["replacements"] == [{"path": FIELD, "value": "/receipt"}]
    seen = set()
    runs = set()
    counts = Counter()
    receipts = []
    cases = {item["key"]: item for item in state["policy"]["verification_cases"]}
    for index, (left, right) in enumerate(zip(baseline, candidate, strict=True)):
        assert {left["measurement"]["ordinal"], right["measurement"]["ordinal"]} == {
            2 * index,
            2 * index + 1,
        }
        for key in (
            "case",
            "inputs_digest",
            "task_digest",
            "environment_digest",
        ):
            assert left["measurement"][key] == right["measurement"][key]
        counts[left["case"]] += 1
        for sample, new in ((left, False), (right, True)):
            m = sample["measurement"]
            assert sample["case"] == m["case"]
            assert m["run_id"] == sample["run_id"] and sample["run_id"] not in runs
            runs.add(sample["run_id"])
            assert m["tokens"] is not None and not m["interventions"]
            assert m["passed"] == sample["passed"]
            if not audit_failure and method_terms is None:
                assert sample["passed"] == (
                    new or sample["case"] not in {"case-0", "case-1"}
                )
            if personal:
                proof = sample["agent_output"]
                actor(out, proof, state["candidate_agent_ref"] if new else None)
                assert sample["skill_ref"] == (
                    state["candidate_ref"] if new else "@new"
                )
                assert not sample["usage"]["unknown_usage_turns"] and proof["read_only"]
                assert proof["native_session"] not in seen
                seen.add(proof["native_session"])
                case = cases[sample["case"]]
                if out.name == "engineer" and len(case["checks"]) > 1:
                    code = (
                        case["inputs"]["scenario"]["question"]
                        .split("登记编号 ")[1]
                        .split("。")[0]
                    )
                    assert case["inputs"] == scenario(out.name, code)
                    trigger = sample["case"] in {"case-0", "case-1"}
                    checks = {x["pointer"][1:]: x["equals"] for x in case["checks"]}
                    structured = "matched" in checks
                    assert checks == expected_result(
                        out.name, code, trigger, structured=structured
                    )
                    actual = expected_result(out.name, code, new and trigger)
                    if audit_failure or structured:
                        reader = audit_failure or client
                        assert reader, (
                            "Structured checks require the sealed Host receipts"
                        )
                        [row] = reader.rpc(
                            "workflow.outputs.read",
                            {"id": sample["run_id"], "ids": [proof["output_id"]]},
                        )["outputs"]
                        assert row["immutable"] and row["id"] == proof["output_id"]
                        value = row["data"]["value"]
                        actual = {field: value[field] for field in checks}
                        assert sample["passed"] == (actual == checks)
                        valid = not structured or consistent(
                            value, code, TASKS[out.name][2] if new else "-"
                        )
                        if not audit_failure:
                            assert valid
                        receipts.append(
                            {
                                "ordinal": m["ordinal"],
                                "run_id": sample["run_id"],
                                "output_id": row["id"],
                                "candidate": new,
                                "code": code,
                                "checks": checks,
                                "value": value,
                                "consistent": valid,
                                "internally_consistent": consistent(
                                    value, code, value["rule_prefix"]
                                )
                                if structured
                                else None,
                                "passed": sample["passed"],
                            }
                        )
                    observations = {x["pointer"][1:]: x for x in sample["observations"]}
                    assert (
                        len(observations) == len(sample["observations"]) == len(checks)
                    )
                    for field, expected in actual.items():
                        observation = observations[field]
                        assert observation["matched"] == (expected == checks[field])
                        assert observation["output"]["output_id"] == proof["output_id"]
                        assert (
                            observation["output"]["digest"]
                            == hashlib.sha256(json.dumps(expected).encode()).hexdigest()
                        )
            else:
                assert sample["workflow_ref"] == (
                    state["candidate_ref"] if new else state["policy"]["baseline_ref"]
                )
    assert counts == {f"case-{i}": 3 for i in range(5)}
    if receipts:
        assert len(receipts) == 30
        write(out / "observations.json", receipts)
    summary = {"distinct_threads": len(seen), "runs": len(runs)}
    for label, rows in (("baseline", baseline), ("candidate", candidate)):
        summary[label] = {
            "passed": sum(r["passed"] for r in rows),
            "tokens": sum(r["measurement"]["tokens"] for r in rows),
            "attempts": len(rows),
        }
    write(out / "pairs.json", summary)
    return summary


def inspect(out, state, project, request, *, client=None, method_terms=None):
    paired(out, state, client=client, method_terms=method_terms)
    assert state["evaluation_report"]["decision"] == "eligible"
    review = state["independent_review"]
    receipt = review["receipt"]
    assert receipt["request_id"] == request and receipt["reason"].strip()
    assert receipt["candidate_digest"] == state["candidate_digest"]
    reviewer = review["output"]
    assert reviewer["read_only"] and reviewer["native_session"]
    assert (
        reviewer["agent_revision_id"] == state["policy"]["evaluation"]["reviewer_ref"]
    )
    assert (
        reviewer["model_identity"]["family"]
        != state["proposal_output"]["model_identity"]["family"]
    )
    if not receipt["approve"]:
        assert state["status"] == "finished" and state["outcome"] == "rejected"
        assert state["last_feedback"] == receipt
        assert not any(
            state.get(key) for key in ("adoption", "adoption_preview", "use_receipt")
        )
        return None
    preview = state["adoption_preview"]
    assert preview["project_id"] == project and preview["request_id"] == request
    assert preview["candidate_digest"] == state["candidate_digest"]
    assert preview["action"] == "adopt" and not preview["permission_changes"]
    assert preview["selection_id"] == read(out / "selection.json")["id"]
    if out.name == "dispatch":
        assert preview["to_ref"] == state["candidate_ref"]
        assert preview["from_ref"] == state["candidate"]["baseline_ref"]
    else:
        assert preview["to_ref"] == state["candidate_agent_ref"]
        assert preview["from_ref"] == state["proposal_output"]["agent_revision_id"]
    return preview


def execution(c, out, label, key):
    run = c.wait(
        lambda: c.rpc("query.workflow_instance", {"id": key})["record"]["data"],
        lambda d: (
            d["status"] in {"completed", "failed", "cancelled", "needs_reconciliation"}
        ),
        480,
    )
    write(out / (label + "_run.json"), run)
    assert run["status"] == "completed"
    response = c.rpc(
        "workflow.outputs.read",
        {"id": key, "ids": list(run["steps"][-1]["outputs"].values())},
    )
    write(out / (label + "_outputs.json"), response)
    [receipt] = response["outputs"]
    assert receipt["data"]["port"] == "receipt"
    return receipt["data"]["value"]


def bindings(c, out, state, project):
    """Verify measured sessions against immutable selected records without copying secrets."""

    @cache
    def source(ref):
        [record] = c.rpc("query.configuration_records", {"refs": [ref]})["records"]
        assert record["id"] == ref and record["immutable"]
        return record

    def snapshot(session_id, expected, proof=None):
        detail = c.rpc("query.session", {"id": session_id})
        session = detail["session"]
        assert session["project_id"] == project and session["agent"] == expected
        assert session["external_session"]
        config = session["runtime_binding"]["agent_configuration"]
        agent = source(expected)
        cap = source(agent["capability_ref"])
        assert config["agent_revision_id"] == expected
        assert config["harness_revision_id"] == cap["harness_ref"]
        assert config["model_revision_id"] == cap["model_ref"]
        assert config["tool_revisions"] == cap["tools"]
        if proof:
            assert proof["native_session"] == session["external_session"]
            assert proof["tool_refs"] == cap["tools"]
            assert proof["read_only"]
        permissions = session["runtime_binding"]["permissions"]["binding_lock"]
        return {
            "session": session_id,
            "agent": expected,
            "role": agent["role_ref"],
            "capability": cap["id"],
            "model": cap["model_ref"],
            "harness": cap["harness_ref"],
            "tools": cap["tools"],
            "skills": cap.get("skills", []),
            "permissions": {
                k: v["binding"]["permission_revision_id"]
                for k, v in permissions.items()
            },
        }

    records = {}
    stages = {
        "proposal": state["proposal_output"],
        "feedback": state["feedback_output"],
    }
    if state.get("independent_review"):
        stages["review"] = state["independent_review"]["output"]
    for name, proof in stages.items():
        records[name] = snapshot(proof["session_id"], proof["agent_revision_id"], proof)
    initial = records["proposal"]
    selected = read(out / "selection.json")["data"]["role_agent_bindings"]
    assert selected[initial["role"]] == initial["agent"] == records["feedback"]["agent"]
    if out.name != "dispatch" and state["outcome"] == "accepted":
        adopted = state["use_receipt"]["agent_output"]
        for label, expected, proof in (
            ("used", state["candidate_agent_ref"], adopted),
            ("restored", initial["agent"], None),
        ):
            run = read(out / (label + "_run.json"))
            step = run["steps"][-1]
            assert step["agent_revision_id"] == expected
            assert run["role_agent_bindings"][initial["role"]] == expected
            if proof:
                assert proof["session_id"] == step["session_id"]
            records[label] = snapshot(step["session_id"], expected, proof)
        new = records["used"]
        prior = records["restored"]
        skill = source(state["candidate_ref"])
        assert skill["data"]["body"] == state["candidate"]["body"]
        for record in (skill, source(new["agent"]), source(new["capability"])):
            assert record["scope"] == "project:" + project
        assert new["skills"] == prior["skills"] + [skill["id"]]
        assert prior["skills"] == initial["skills"]
        for field in ("tools", "model", "harness", "role", "permissions"):
            assert new[field] == prior[field]
    write(out / "bindings.json", records)


def observe(base, name, apply=None):
    if not __debug__:
        raise RuntimeError("Verification requires Python assertions")
    out = base / name
    project = read(out / "project.json")["id"]
    request = read(out / "admission.json")["workflow_improvement_id"]
    addr = read(base / "ready.json")["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", addr)
    c = Client(addr, project, domain_epoch=read(base / "active.json")["epoch"])
    row = c.rpc("query.workflow_improvement", {"id": request})
    state = row["data"]
    write(out / "request.json", state)
    phases = [
        state.get(phase, []) for phase in ("baseline_verification", "verification")
    ]
    status = state["status"]
    print(
        name,
        status,
        *map(len, phases),
        state.get("reason") or state.get("candidate_digest"),
        flush=True,
    )
    if status in {"blocked", "rejected", "needs_reconciliation"}:
        raise RuntimeError(f"{name}: inspect failed trial")
    if status == "finished" and state.get("evaluation_report", {}).get("decision") in {
        "inconclusive",
        "rejected",
    }:
        summary = paired(out, state, audit_failure=c)
        actor(out, state["feedback_output"])
        bindings(c, out, state, project)
        feedback = execution(c, out, "feedback", state["feedback_execution_id"])
        assert feedback["request_id"] == request and feedback["summary"].strip()
        write(
            out / (state["outcome"] + ".json"),
            {
                "request": request,
                "project_id": project,
                "reason": state["evaluation_report"]["reason"],
                "feedback": feedback,
                "pairs": summary,
            },
        )
        raise RuntimeError("Paired evaluation closed without adoption.")
    if status not in {"awaiting_decision", "using", "finished"}:
        if list(map(len, phases)) == [15, 15] and status == "verifying":
            paired(out, state, client=c)
        key = state.get("lifecycle", {}).get("observed_execution_id")
        if key:
            current = c.rpc("query.workflow_instance", {"id": key})["record"]["data"]
            if any(s["status"] == "needs_reconciliation" for s in current["steps"]):
                write(out / "blocked.json", current)
                raise RuntimeError(f"{name}: requires reconciliation")
        return status
    preview = inspect(out, state, project, request, client=c)
    if preview is None:
        actor(out, state["feedback_output"])
        feedback = execution(c, out, "feedback", state["feedback_execution_id"])
        assert feedback["request_id"] == request and feedback["summary"].strip()
        bindings(c, out, state, project)
        write(
            out / "rejected.json",
            {
                "request": request,
                "project_id": project,
                "review": state["independent_review"]["receipt"],
                "feedback": feedback,
                "pairs": read(out / "pairs.json"),
            },
        )
        raise RuntimeError("Independent review rejected this candidate. No adoption.")
    if not apply:
        return status
    assert apply == state["candidate_digest"]
    assert state["policy"]["proposer_ref"].startswith("domain-onboarding.agent.")
    flow = read(out / "workflow.json")
    assert (flow["id"] if name == "dispatch" else flow) == state["policy"][
        "baseline_ref"
    ]

    def command(key, method, target, version, payload):
        path = out / (key + ".json")
        if not path.exists():
            cmd = str(uuid5(NAMESPACE_URL, request + ":" + key))
            for backoff in (0, 1, 3, 6):
                time.sleep(backoff)
                try:
                    result = c.command(method, target, version, payload, command_id=cmd)
                except RuntimeError as exc:
                    # SQLite short-transaction contention is explicitly not_applied.
                    # Keep the same id, revision and payload. Never replay an unknown.
                    if backoff == 6 or not str(exc).startswith(
                        method + ": storage_busy:"
                    ):
                        raise
                else:
                    write(path, result)
                    break
        return read(path)

    if status == "awaiting_decision":
        assert name != "dispatch"
        fresh = c.rpc(
            "query.workflow_improvement", {"id": request, "view": "adoption_preview"}
        )
        assert fresh == preview
        ack = command(
            "decision",
            "workflow.improvement.decide",
            request,
            row["revision"],
            {"decision": "accept", "preview_digest": fresh["preview_digest"]},
        )
        assert (
            ack["candidate_digest"] == apply
            and ack["preview_digest"] == fresh["preview_digest"]
        )
        return status
    if name == "dispatch":
        inputs = state["policy"]["verification_cases"][0]["inputs"]
    else:
        prefix = TASKS[name][2]
        structured = any(
            check["pointer"] == "/matched"
            for check in state["policy"]["verification_cases"][0]["checks"]
        )
        inputs = scenario(name, prefix + "61")
        if status == "using":
            command(
                "use",
                "workflow.start",
                project,
                revision(c),
                {
                    "work_configuration_ref": state["adoption"]["selection_id"],
                    "inputs": inputs,
                },
            )
    if status != "finished":
        return status
    assert state["outcome"] == "accepted"
    actor(out, state["feedback_output"])
    feedback = execution(c, out, "feedback", state["feedback_execution_id"])
    assert feedback["request_id"] == request and feedback["summary"].strip()
    used = state["use_receipt"]
    result = execution(c, out, "used", used["run_id"])
    if name == "dispatch":
        assert result["target"] == "crew-B"
    else:
        assert used["run_id"] == read(out / "use.json")["id"]
        actor(out, used["agent_output"], state["adoption"]["agent_ref"])
        assert result["extra_check"] is True
        if structured:
            assert consistent(result, prefix + "61", prefix)
        for field, value in expected_result(
            name, prefix + "61", True, structured=structured
        ).items():
            assert result[field] == value
    if not (out / "rollback.json").exists():
        rev = c.rpc(
            "query.workflow_improvement", {"id": request, "view": "rollback_preview"}
        )
        write(out / "rollback_preview.json", rev)
        assert (
            rev["action"] == "rollback"
            and rev["project_id"] == project
            and rev["request_id"] == request
        )
        assert rev["candidate_digest"] == apply and not rev["permission_changes"]
        assert (
            rev["from_ref"] == preview["to_ref"]
            and rev["to_ref"] == preview["from_ref"]
        )
        assert rev["selection_id"] == state["adoption"]["selection_id"]
        ack = command(
            "rollback",
            "workflow.improvement.rollback",
            request,
            rev["policy_revision"],
            {"preview_digest": rev["preview_digest"]},
        )
        assert (
            ack["request_id"] == request
            and ack["preview_digest"] == rev["preview_digest"]
        )
    restored = read(out / "rollback.json")
    retry = command(
        "restored",
        "workflow.start",
        project,
        revision(c),
        {"work_configuration_ref": restored["selection_id"], "inputs": inputs},
    )
    previous = execution(c, out, "restored", retry["id"])
    if name == "dispatch":
        assert previous["target"] == "crew-A"
    else:
        assert previous["extra_check"] is False
        if structured:
            assert consistent(previous, prefix + "61", "-")
        for field, value in expected_result(
            name, prefix + "61", False, structured=structured
        ).items():
            assert previous[field] == value
    bindings(c, out, state, project)
    write(
        out / "verified.json",
        {
            "request": request,
            "candidate_digest": apply,
            "project_id": project,
            "adoption": state["adoption"]["selection_id"],
            "used": result,
            "restored": previous,
            "rollback": restored["selection_id"],
            "pairs": read(out / "pairs.json"),
        },
    )
    return "verified"


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("name", choices=(*TASKS, "dispatch"))
    parser.add_argument(
        "--apply", help="Inspected candidate SHA256, isolated projects only"
    )
    args = parser.parse_args()
    print(observe(args.output.resolve(), args.name, args.apply))
