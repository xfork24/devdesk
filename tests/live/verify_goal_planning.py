"""Independently audit native planning, committed order and duplicate roots."""
import argparse
import gzip
import hashlib
import json
from pathlib import Path
import sqlite3

from autonomous_orchestration import stored_payload


def digest(value):
    # AgentPlanProposal is hashed as a typed record, in its declared field order.
    value = {"reason": value["reason"], "nodes": [
        {"key": node["key"], "dependencies": node["dependencies"],
         "task": node.get("task"), "role_ref": node.get("role_ref")}
        for node in value["nodes"]], "result": value.get("result")}
    return hashlib.sha256(json.dumps(value, ensure_ascii=False,
                                     separators=(",", ":"), allow_nan=False).encode()).hexdigest()


def verify(directory):
    directory = directory.resolve()
    result = json.loads((directory / "result.json").read_text())
    identity = json.loads((directory / "identity.json").read_text())
    assert result["passed"] and len(result["goals"]) == 2
    assert len({goal["root"] for goal in result["goals"]}) == 2
    proofs = []
    with sqlite3.connect((directory / "data/core/domain-packages.sqlite3").as_uri() + "?mode=ro", uri=True) as registry:
        locations = dict(registry.execute("SELECT project,data_root FROM domain_project_storage"))
    for index, goal in enumerate(result["goals"]):
        root, project = goal["root"], goal["project"]
        location = (Path(locations[project]) / "projects" / project).resolve()
        assert location.is_relative_to(directory / "data")
        with sqlite3.connect((location / "project.sqlite3").as_uri() + "?mode=ro", uri=True) as connection:
            records = {key: (kind, json.loads(raw)) for key, kind, raw in connection.execute(
                "SELECT id,type,data FROM governance_records")}
            request_id, admission_id = "workflow-plan-request:" + root, "workflow-plan-admission:" + root
            request = records[request_id][1]
            admission = records[admission_id][1]
            actor = admission["actor"]
            assert request["goal"] == identity["goals"][index][0] == admission["request"]["goal"]
            assert admission["request"]["required"] is None
            assert digest(admission["proposal"]) == admission["proposal_digest"]
            starts = []
            for key, (kind, call) in records.items():
                if kind != "controller_tool_call" or call.get("method") != "workflow.start":
                    continue
                if call["session_id"] != actor["session_id"] or call["turn_id"] != actor["turn_id"]:
                    continue
                arguments = stored_payload(connection, call["arguments"])
                if call["status"] == "succeeded" and arguments["inputs"]["plan"] == admission["proposal"]:
                    starts.append(key)
            assert len(starts) == 1, "Admission must match one actual successful native plan submission"
            dispatches = []
            for key, (kind, decision) in records.items():
                if kind == "workflow_decision" and decision.get("instance_id") == root:
                    assert decision["actor"]["kind"] == "controller"
                    if decision["operation"] == "dispatch":
                        dispatches.append(key)
            assert len(dispatches) == len(goal["plan"]["steps"])
            cursors = {}
            required = {request_id, admission_id, *dispatches}
            blocks = {}
            for cursor, raw in connection.execute("SELECT id,detail FROM events WHERE kind='resource.changed' ORDER BY id"):
                if raw.startswith("\x1dh:"):
                    _, _, block, block_index = raw.split(":")
                    if block not in blocks:
                        sha, size = connection.execute("SELECT digest,bytes FROM history_blocks WHERE id=?", (int(block),)).fetchone()
                        path = location / "history" / (sha + ".json.gz")
                        assert path.resolve().is_relative_to(location) and not path.is_symlink()
                        assert 0 <= size <= 32 * 1024 * 1024
                        with gzip.open(path, "rb") as stream:
                            body = stream.read(size + 1)
                        assert len(body) == size and hashlib.sha256(body).hexdigest() == sha
                        blocks[block] = json.loads(body)
                    entry = blocks[block][int(block_index)]
                    assert entry["table"] == "events" and entry["id"] == str(cursor)
                    raw = entry["body"]
                for change in json.loads(raw):
                    if isinstance(change, list):
                        kind, key, revision = change
                    else:
                        kind, key, revision = change["resource"]["kind"], change["resource"]["id"], change["revision"]
                    if kind == "governance" and key in required and revision == 1:
                        assert key not in cursors
                        cursors[key] = cursor
            assert required == cursors.keys()
            assert cursors[request_id] < cursors[admission_id] < min(cursors[key] for key in dispatches)
            roots = [key for key, (kind, data) in records.items()
                     if kind == "workflow_instance" and data.get("owner_id") == project]
            assert roots == [root], "Replaying the start or restarting the Host created another root"
            ledger = json.loads((directory / f"goal-{index}-usage.json").read_text())
            assert ledger[0]["scope_totals"]["unknown_usage_turns"] == 0
            proofs.append({"project": project, "root": root, "native_start": starts[0],
                           "plan_digest": admission["proposal_digest"], "commit_cursors": cursors,
                           "usage": ledger[0]["scope_totals"]})
    assert proofs[0]["plan_digest"] != proofs[1]["plan_digest"]
    return {"passed": True, "goals": proofs, "formal_business": False}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.write_text(json.dumps(verify(args.directory), ensure_ascii=False, indent=2) + "\n")
