"""Read-only P5 audit of the tester's own three trial-receipt inspections.

Never submit tools, copy materials to the tester or infer an inspection from
an upload, a prompt, another role, or the text of an acceptance report.
"""

import hashlib
import json
import re

TOOL = "builtin-tool-material-process:4"
CASES = ("wrong_day", "corrected", "resubmitted")


def session_events(client, scope, actor):
    """Index Pi start/end pairs by native caller identity across event pages."""
    session = actor["session"]
    completed, events, seen = set(), {}, set()
    cursor = None
    while True:
        page = client.call(
            "query.session",
            **scope,
            id=session,
            limit=100,
            **({"cursor": cursor} if cursor else {}),
        )
        assert page["session"]["project_id"] == scope["project_id"]
        binding = page["session"]["runtime_binding"]["agent_configuration"]
        assert binding["agent_revision_id"] == actor["agent"]
        completed.update(t["id"] for t in page["turns"] if t["status"] == "completed")
        for e in page["events"]:
            if e["kind"] != "tool" or "devdesk_material_process" not in e["content"]:
                continue
            assert e["session_id"] == session
            call = json.loads(e["content"])
            if call.get("toolName") == "devdesk_material_process":
                key = (e["turn_id"], call["toolCallId"])
                events.setdefault(key, {})[call["type"]] = e, call
        # query.session is a tail cursor. At EOF it returns the last
        # sequence unchanged and no events. A repeated nonempty page
        # still violates progress and must not count as new evidence.
        next_cursor = page.get("next_cursor")
        if not page["events"] and next_cursor == cursor:
            break
        cursor = next_cursor
        if not cursor:
            break
        key = json.dumps(cursor, sort_keys=True)
        assert key not in seen
        seen.add(key)
    assert actor["turn"] in completed
    for key, pair in events.items():
        if (
            key[0] not in completed
            or not {"tool_execution_start", "tool_execution_end"} <= pair.keys()
        ):
            continue
        start, request = pair["tool_execution_start"]
        end, response = pair["tool_execution_end"]
        if response.get("isError") is not False or start["sequence"] >= end["sequence"]:
            continue
        details = response.get("result", {}).get("details", {})
        if details.get("success", True) is True:
            yield key, (request["args"], start["id"], end["id"])


def native_calls(client, case, actor, events):
    offset = 0
    while True:
        page = client.call(
            "query.tool_calls",
            **case["scope"],
            session_id=actor["session"],
            tool_ref=TOOL,
            offset=offset,
            limit=25,
        )
        for record in page["records"]:
            data = record["data"]
            if record["type"] != "platform_call" or data["status"] != "succeeded":
                continue
            req = data["request"]
            caller = req.get("caller") or {}
            key = (caller.get("turn_id"), caller.get("call_id"))
            if (
                req["project_id"] != case["scope"]["project_id"]
                or req["instance_id"] != case["root"]
                or caller.get("tool_ref") != TOOL
                or caller.get("execution_id") != actor["execution"]
                or caller.get("session_id") != actor["session"]
                or req["arguments"].get("operation") != "inspect"
                or key not in events
            ):
                continue
            args, start, end = events[key]
            receipt = data["receipt"]
            assert args == req["arguments"]
            assert receipt["success"] is True
            assert receipt["structured_content"] == data["platform_receipt"]
            for ref, result in zip(
                args["materials"],
                receipt["structured_content"]["materials"],
                strict=True,
            ):
                yield (
                    ref,
                    result,
                    {
                        "turn": key[0],
                        "call": key[1],
                        "record": record["id"],
                        "start_event": start,
                        "end_event": end,
                    },
                )
        offset += len(page["records"])
        if offset >= page["total"]:
            break
        assert page["records"], "Empty page in native tool audit"


def verify_inspection(client, case, candidate, decision, actor):
    """Validate signed source, scoped reads and reported execution IDs."""
    assert decision["kind"] == actor["step"] == "acceptance"
    assert decision["instance_id"] == case["root"]
    assert decision["execution_id"] == actor["execution"]
    assert decision["data"]["passed"] is True
    assert isinstance(decision["data"]["checks"], list)
    trial = candidate["trial"]["trial"]
    archive = candidate["archive"]["sha256"]
    assert archive == decision["data"]["archive_sha256"] == trial["archive_sha256"]
    assert candidate["sample"]["sha256"] == decision["data"]["sample_sha256"]
    refs = candidate["trial"].get("batch_evidence", {})
    assert set(refs) == set(CASES), "Missing public trial batch receipts"
    pins = {(r["material_id"], r["sha256"]): k for k, r in refs.items()}
    assert len(pins) == len(CASES)
    events = dict(session_events(client, case["scope"], actor))
    reads = {}
    checks = json.dumps(decision["data"]["checks"], ensure_ascii=False)
    for ref, result, trace in native_calls(client, case, actor, events):
        name = pins.get((ref["material_id"], ref["sha256"]))
        if not name or name in reads:
            continue
        pin = refs[name]
        assert pin["project_id"] == case["scope"]["project_id"]
        assert pin["purpose"] == "trial-batch"
        assert all(pin[k] == v for k, v in ref.items())
        assert result["partial"] is False
        raw = result["text"].encode()
        assert len(raw) == pin["size"]
        assert hashlib.sha256(raw).hexdigest() == result["sha256"] == pin["sha256"]
        row = json.loads(raw)
        assert row["source"] == "isolated_host_rpc" and row["case"] == name
        assert row["build_id"] == candidate["build_id"]
        assert row["requirements"] == candidate["requirements"]
        assert row["plan_digest"] == candidate["manifest"]["plan_digest"]
        for k in (
            "project_id",
            "archive_sha256",
            "input_digests",
            "workflow_ref",
            "standard_ref",
        ):
            assert row[k] == trial[k]
        assert row["revision"] == (2 if name == "resubmitted" else 1)
        assert (row["status"] == "completed") == (name != "wrong_day")
        execution = row["execution_id"]
        assert execution and re.search(
            r"(?<![\w-])" + re.escape(execution) + r"(?![\w-])", checks, re.ASCII
        ), ("H2 checks omit trial execution", name, execution)
        reads[name] = {
            **trace,
            "material_id": pin["material_id"],
            "sha256": pin["sha256"],
            "execution_id": execution,
            "status": row["status"],
            "revision": row["revision"],
        }
        if name == "resubmitted" and "web" in row:
            web = row["web"]
            assert web["source"] == "isolated_host_browser"
            assert web["original_download"] == trial["artifact_sha256"]
            assert web["retained_revisions"] == [1, 3, 4]
            assert web["current_after_rejection"] == 4
            third, fourth, failed = web["results"]
            assert third["verified"] and fourth["verified"]
            assert third["sha256"] != fourth["sha256"]
            assert third["totals"] != fourth["totals"]
            assert "sha256" not in failed and "业务日期" in failed["rejected"]
            assert all(not r["outputs"] and r["reason"] for r in web["rpc_rejections"])
            reads[name]["web"] = web
    assert len(reads) == len(CASES), (
        "No matching completed tester inspection",
        sorted(set(CASES) - reads.keys()),
    )
    assert len({r["execution_id"] for r in reads.values()}) == len(CASES)
    assert trial["execution_id"] == reads["corrected"]["execution_id"]
    return {
        "session": actor["session"],
        "execution": actor["execution"],
        "output": decision["output"],
        "archive": archive,
        "reads": reads,
    }


def review_pending(client, case, view, release):
    """Read-only precursor to audit for a tester result awaiting H2."""
    (decision,) = [d for d in release["decisions"] if d["kind"] == "acceptance"]
    (step,) = [
        s for s in view["runtime"]["steps"] if s["id"] == decision["execution_id"]
    ]
    assert step["outputs"]["result"] == decision["output"]
    # query.workflow_release puts the exact bound build before byte-identical ones.
    candidate = release["builds"][0]["value"]
    return verify_inspection(
        client,
        case,
        candidate,
        decision,
        {
            "session": step["session_id"],
            "agent": step["agent_revision_id"],
            "turn": step["turn_id"],
            "execution": step["id"],
            "step": step["step"],
        },
    )
