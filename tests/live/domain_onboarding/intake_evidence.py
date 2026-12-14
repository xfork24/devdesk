"""Check the actual managed runs and sign-offs. Never manufacture workflow data."""

import json
from uuid import uuid4

from batch_trace import verify_inspection
from rsi_host import write


def read(out, name):
    return json.loads((out / (name + ".json")).read_text())


def usage(client, scope, root):
    # The server deduplicates provider events before projecting project usage.
    # Retain unknown pricing and usage, never extrapolate charges from tokens.
    cursor = None
    totals = None
    turns = {}
    while True:
        page = client.call(
            "query.sessions",
            **scope,
            view="usage",
            root_instance_id=root,
            limit=40,
            **({"cursor": cursor} if cursor else {}),
        )
        if totals is None:
            totals = page["scope_totals"]
        assert totals == page["scope_totals"]
        for row in page["turns"]:
            assert row["root_instance_id"] == root
            key = row["turn_id"]
            assert key not in turns
            turns[key] = {
                k: row.get(k)
                for k in (
                    "session_id",
                    "role_ref",
                    "status",
                    "model_revision_id",
                    "step",
                    "step_execution_id",
                    "started",
                    "finished",
                    "unknown_reason",
                )
            }
        cursor = page["next_cursor"]
        if not cursor:
            break
    assert len(turns) == totals["turn_count"]
    return {
        "totals": totals,
        "actual_bill": page["actual_bill"],
        "cost_complete": page["complete"],
        "turns": turns,
    }


def audit_controller(client, scope, root, *, wait_for_close):
    """A completed workflow may still have a supervisor saving its last turn."""
    from time import monotonic, sleep

    deadline = monotonic() + 90
    while True:
        controller = client.call(
            "query.orchestration", **scope, root_instance_id=root
        )["record"]["data"]
        assert controller["root_instance_id"] == root
        if not wait_for_close or controller["status"] == "closed":
            return controller
        if controller["status"] != "active" or monotonic() >= deadline:
            raise AssertionError(
                f"Supervisor still {controller['status']}. Check the original session "
                "and rerun audit only after closure."
            )
        sleep(1)


def audit(out, client, case, view, release, *, partial=False):
    root = case["root"]
    scope = case["scope"]
    run = view["runtime"]
    assert run["root_instance_id"] == root
    plan = run["plan"]
    source, frozen = (
        case["launch"]["work_configuration_ref"],
        plan["work_configuration_ref"],
    )
    records = client.call(
        "query.configuration_records", **scope, refs=[source, frozen]
    )["records"]
    config = {r["id"]: r["data"] for r in records}
    saved, original = config[source], config[frozen]
    assert original["source_configuration_ref"] == source
    for key in ("standard_ref", "workflow_ref", "role_agent_bindings", "orchestration"):
        assert saved[key] == original[key], key
    assert saved["standard_ref"] == plan["standard_ref"]
    assert saved["workflow_ref"] == run["workflow_ref"]
    assert saved["role_agent_bindings"] == run["role_agent_bindings"]
    assert saved["orchestration"]["mode"] == "agent_auto"
    controller = audit_controller(
        client, scope, root, wait_for_close=not partial and run["status"] == "completed"
    )
    assert controller["role_ref"] == saved["orchestrator_role_ref"]
    actors = []

    def record(role, step, session, agent, execution=None):
        raw = client.call("query.session", **scope, id=session)
        assert raw["session"]["project_id"] == scope["project_id"]
        binding = raw["session"]["runtime_binding"]
        live = binding["agent_configuration"]
        assert live["agent_revision_id"] == agent == saved["role_agent_bindings"][role]
        major = role.split(".")[-1].split(":")[0] in (
            "coordinator",
            "analyst",
            "architect",
        )
        if major:
            assert live["harness_revision_id"] == "builtin-harness-codex-managed:2"
            assert live["model_revision_id"] == "builtin-model-gpt-6-2-sol-high:1"
            assert live["model_parameters"]["reasoning_effort"] == "high"
        else:
            assert live["model_revision_id"] == "builtin-model-glm-5-3-flash:1"
        install = binding["installation"]
        if execution:
            native = execution["runtime_context"]["binding"]
            assert native["session_id"] == session
            assert native["recipe_digest"] == install["recipe_digest"]
            assert native["artifact"] == install["artifact"]
            assert any(
                t["id"] == execution["turn_id"] and t["status"] == "completed"
                for t in raw["turns"]
            )
        actors.append(
            {
                "step": step,
                "role": role,
                "session": session,
                "agent": agent,
                "model": live["model_revision_id"],
                "harness": live["harness_revision_id"],
                "image": install["artifact"],
                "recipe": install["recipe_digest"],
                "turn": execution["turn_id"] if execution else None,
                "execution": execution["id"] if execution else None,
            }
        )

    record(
        controller["role_ref"],
        "manager",
        controller["session_id"],
        controller["agent_revision_id"],
    )
    steps = {s["key"]: s for s in plan["document"]["steps"]}
    history = []
    for s in run["steps"]:
        if not partial:
            assert s["status"] == "completed", s["step"]
        history.append(
            {
                k: s[k]
                for k in (
                    "step",
                    "round",
                    "sequence",
                    "id",
                    "outputs",
                    "status",
                    "started",
                    "finished",
                )
            }
        )
        executor = steps[s["step"]]["executor"]
        if executor["type"] == "agent" and s["status"] == "completed":
            record(
                executor["role_ref"],
                s["step"],
                s["session_id"],
                s["agent_revision_id"],
                s,
            )
    evidence = {
        "source": source,
        "frozen": frozen,
        "root": root,
        "scope": scope,
        "steps": history,
        "actors": actors,
    }
    print(
        "Verified runtime bindings",
        [(a["step"], a["harness"].split("-")[2]) for a in actors],
    )
    if not partial:
        assert run["status"] == "completed"
        assert len({a["harness"] for a in actors}) == 5
        assert {a["role"] for a in actors} == set(saved["role_agent_bindings"])
        verify_release(out, client, case, release, evidence)
        evidence["usage"] = usage(client, scope, root)
        print("Metering", evidence["usage"]["totals"])
    write(out / ("partial.json" if partial else "verified.json"), evidence)


def inspected_handoff(client, case, session, history):
    """A delivery can arrive during a turn, after its initial input was frozen."""
    completed = {t["id"] for t in history["turns"] if t["status"] == "completed"}
    inspections = {}
    page = history
    seen = set()
    while True:
        for event in page["events"]:
            turn = event["turn_id"]
            if turn not in completed or event["kind"] != "tool":
                continue
            if "devdesk_workflow_" not in event["content"]:
                continue
            call = json.loads(event["content"])
            if (
                call.get("type") != "dynamicToolCall"
                or call.get("status") != "completed"
                or call.get("success") is not True
                or call.get("arguments", {}).get("instance_id") != case["root"]
            ):
                continue
            if call["tool"] == "devdesk_workflow_inspect":
                result = json.loads(call["contentItems"][0]["text"])
                status = result.get("service_status") or {}
                if status.get("state") == "handed_over":
                    inspections[turn] = (event, status)
            elif call["tool"] == "devdesk_workflow_complete" and turn in inspections:
                inspected, status = inspections[turn]
                assert inspected["sequence"] < event["sequence"]
                assert inspected["session_id"] == event["session_id"] == session
                assert inspected["time"] >= status["first"]["verified_at"]
                return {
                    "turn": turn,
                    "status": status,
                    "inspect_event": inspected["id"],
                    "complete_event": event["id"],
                }
        cursor = page.get("next_cursor")
        if not cursor or (not page["events"] and cursor in seen):
            raise AssertionError("No verified handoff before supervisor completion")
        assert cursor not in seen
        seen.add(cursor)
        page = client.call(
            "query.session", **case["scope"], id=session, cursor=cursor, limit=100
        )


def verify_release(out, client, case, release, evidence):
    (job,) = [j["value"] for j in release["items"]]
    assert job["state"] == "handed_over" and len(set(job["approvals"])) == 3
    signatures = {}
    for d in release["decisions"]:
        assert d["signed"] and d["status"] == "completed"
        step = d["kind"]
        record = read(out, step + "-" + d["output"])
        assert (
            record["command"]["target"] == case["root"]
            and record["receipt"]["accepted"]
        )
        assert record["decision"]["data"] == d["data"]
        assert record["command"]["payload"]["outputs"]["result"] == d["output"]
        signatures[step] = d["output"]
    assert set(signatures) == {"requirements", "acceptance", "release"}
    (decision,) = [d for d in release["decisions"] if d["kind"] == "acceptance"]
    (tester,) = [
        a for a in evidence["actors"] if a["execution"] == decision["execution_id"]
    ]
    evidence["batch_inspection"] = verify_inspection(
        client, case, job["candidate"], decision, tester
    )
    print(
        "Verified tester inspections",
        tester["session"],
        sorted(evidence["batch_inspection"]["reads"]),
    )
    first = read(out, "first")["job"]["first"]
    second = read(out, "repeat/verified")
    assert (
        first == job["first"]
        and first["transfer_id"]
        and first["verified_at"] >= first["received_at"]
    )
    assert first["project_configuration_id"] == job["adopted"]["id"]
    for key in ("workflow_ref", "standard_ref"):
        assert first[key] == job["configuration"][key]
    assert second["release"] == job["release_id"]
    assert second["receipt"]["reference"]["sha256"] != first["sha256"]
    verified = read(out, "pre-h2-" + signatures["acceptance"] + "/verified")
    assert (
        verified["archive"]
        == release["holdout"]["archive_sha256"]
        == job["installed_digest"]
    )
    supervisor = next(
        actor for actor in evidence["actors"] if actor["step"] == "manager"
    )
    history = client.call("query.session", **case["scope"], id=supervisor["session"])
    for turn in history["turns"]:
        key = '"service_status":'
        if turn["status"] != "completed" or key not in turn["input"]:
            continue
        projection, _ = json.JSONDecoder().raw_decode(
            turn["input"].split(key, 1)[1].lstrip()
        )
        if not projection or projection.get("state") != "handed_over":
            continue
        evidence["supervisor_handoff"] = {"turn": turn["id"], "status": projection}
        break
    else:
        evidence["supervisor_handoff"] = inspected_handoff(
            client, case, supervisor["session"], history
        )
    projection = evidence["supervisor_handoff"]["status"]
    assert projection["release_id"] == job["release_id"]
    assert projection["project"] == job["project"]
    for field in ("root", "entity", "sha256", "verified_at", "received_at"):
        assert projection["first"][field] == first[field]
    tickets = client.call(
        "query.workflow_delegation", **case["scope"], root=case["root"]
    )["items"]
    if case["data"]["destination"]:
        (t,) = [r["value"] for r in tickets if r["value"]["status"] == "accepted"]
        assert t["request"]["destination"] == case["data"]["destination"]
        assert t["id"] == job["candidate"]["implementation"]["delegation_id"]
        evidence["software"] = {k: t[k] for k in ("id", "target_root", "report_digest")}
    else:
        assert not tickets
    evidence.update(
        signatures=signatures,
        approvals=job["approvals"],
        archive=job["installed_digest"],
        first=first,
        repeat=second,
    )
    print("Verified end-to-end", case["root"], job["release_id"])


def feedback(out, client, case, release):
    (job,) = [j["value"] for j in release["items"]]
    assert (
        job["state"] == "handed_over" and read(out, "verified")["root"] == case["root"]
    )
    first = job["first"]
    command = out / "method-feedback.json"
    if not command.exists():
        write(
            command,
            {
                "project_id": job["project"],
                "domain_epoch": job["epoch"],
                "workbook_id": first["entity"],
                "sha256": first["sha256"],
                "command_id": str(uuid4()),
                "category": "method",
                "description": "本次补验发现，明细连接后总量和工时同时翻倍，工效仍可能正确。建议在访谈时让业务人员分别核对两个总量，并确认同键、同值的明细是否累加。请给出可复用的分析方法，保留人工确认。",
            },
        )
    body = read(out, "method-feedback")
    # The first delivery starts a managed discussion on a cold Harness.
    client.timeout = max(client.timeout, 240)
    result = client.call("workflow.release.feedback", **body)
    assert result == client.call("workflow.release.feedback", **body)
    assert (
        result["state"] == "discussion"
        and result["source_project"] == case["scope"]["project_id"]
    )
    write(out / "method-discussion.json", result)
    current = client.call("query.session", **case["scope"], id=result["session_id"])
    assert current["session"]["runtime_binding"]["agent_configuration"][
        "agent_revision_id"
    ] == next(
        x["agent"] for x in read(out, "verified")["actors"] if x["step"] == "interview"
    )
    (turn,) = [t for t in current["turns"] if t["id"] == result["turn_id"]]
    print("Method feedback", result["turn_id"], turn["status"])
    if turn["status"] == "completed":
        replies = [e["content"] for e in current["events"] if e["kind"] == "assistant"]
        assert replies and body["description"] in turn["input"]
        write(out / "method-replies.json", replies)
