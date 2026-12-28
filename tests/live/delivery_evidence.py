"""Join an authorized, read-only project snapshot to complete query.sessions usage pages.

One row per executed delivery attempt. No input, reply, file, tool argument, error
message or provider credential is exported. Counts overlap: a formatting repair
can precede a rejection. Missing observations are not zero-cost calls.
"""

import argparse
import json
import sqlite3
from collections import Counter, defaultdict
from contextlib import closing
from pathlib import Path


def usage_rows(pages, project, root):
    if not pages:
        raise ValueError("usage pages required")
    totals = pages[0]["scope_totals"]
    seen = set()
    cursors = set()
    for index, page in enumerate(pages):
        if page["project_id"] != project or page["scope_totals"] != totals:
            raise ValueError("usage scope changed")
        if bool(page.get("next_cursor")) != (index + 1 < len(pages)):
            raise ValueError("incomplete usage pagination")
        if page.get("next_cursor"):
            cursor = json.dumps(page["next_cursor"], sort_keys=True)
            if cursor in cursors or not page["turns"]:
                raise ValueError("non-progressing usage cursor")
            cursors.add(cursor)
        for turn in page["turns"]:
            key = turn["session_id"], turn["turn_id"]
            if turn["root_instance_id"] != root or key in seen:
                raise ValueError("different workflow or repeated turn")
            seen.add(key)
            yield turn
    if len(seen) != totals["turn_count"]:
        raise ValueError("usage count mismatch")


def elapsed(start, end):
    if type(start) is int and type(end) is int and start <= end:
        return end - start
    return None


def describe(step, turns, facts):
    execution = step["id"]
    relevant = {t["turn_id"]: t for t in turns}
    final = step.get("turn_id")
    if final and final not in relevant:
        raise ValueError("missing execution terminal turn")
    if any(t["session_id"] != step["session_id"] for t in turns):
        raise ValueError("unrelated session")
    edits, asked, joined = set(), set(), set()
    rejected = False
    for kind, row in facts:
        if kind == "workflow_human_decision":
            rejected = True
        elif kind == "workflow_agent_output_format_repair":
            edits.add(row["turn_id"])
        elif kind == "workflow_repair_attempt" and row.get("phase") == "output":
            asked.add(row["source_turn_id"])
        elif kind == "workflow_output_completion":
            joined.add(row["turn_id"])
    if (edits | asked | joined) - relevant.keys():
        raise ValueError("missing turn evidence")
    failure = (step.get("failure") or {}).get("code")
    rejected = rejected or failure == "delivery_rejected"
    accepted = (
        not rejected and step["status"] == "completed" and bool(step.get("outputs"))
    )
    redo = bool(step.get("rework")) and bool(turns)
    first = bool(
        accepted
        and final
        and len(turns) == 1
        and not (
            edits
            or asked
            or joined
            or redo
            or rejected
            or step.get("retry_of")
            or step.get("previous_execution_id")
        )
    )
    metrics = []
    for turn in turns:
        timing = turn.get("timing") or {}
        totals = turn.get("totals") or {}
        metrics.append(
            {
                "turn_id": turn["turn_id"],
                "provider_observed_ms": timing.get("provider_observed_ms"),
                "tool_ms": timing.get("tool_ms"),
                "host_turn_ms": elapsed(turn.get("started"), turn.get("finished")),
                "known_tokens": totals.get("known_tokens"),
                "unknown_usage": totals.get("unknown_usage_turns") != 0,
                "known_micros_by_currency": totals.get("known_micros_by_currency"),
                "unknown_cost": totals.get("unknown_cost_turns") != 0,
            }
        )
    return {
        "execution_id": execution,
        "first_pass": first,
        "format_edit_turns": len(edits),
        "format_resubmissions_requested": len(asked),
        "merged_replies": len(joined),
        "delivery_rejected": rejected,
        "output_invalid": failure == "output_invalid",
        "business_rework": redo,
        "accepted": accepted,
        "dispatch_to_first_turn_ms": elapsed(
            step.get("started"),
            min(
                (t["started"] for t in turns if isinstance(t.get("started"), int)),
                default=None,
            ),
        ),
        "terminal_to_step_ms": elapsed(
            relevant.get(final, {}).get("finished"), step.get("finished")
        ),
        "turns": metrics,
    }


def report(conn, project, root, pages):
    turns = defaultdict(list)
    for row in usage_rows(pages, project, root):
        if row.get("step_execution_id"):
            turns[row["step_execution_id"]].append(row)
    steps = {}
    found = False
    for instance, raw in conn.execute(
        """SELECT id,data FROM governance_records
           WHERE type='workflow_instance' AND owner_project=?
             AND (id=? OR json_extract(data, '$.root_instance_id')=?)""",
        (project, root, root),
    ):
        obj = json.loads(raw)
        if instance == root:
            found = obj.get("root_instance_id", root) == root
        for step in obj["steps"]:
            steps[step["id"]] = step
        for (previous,) in conn.execute(
            """SELECT data FROM governance_records
               WHERE type='workflow_execution_history' AND owner_project=?
                 AND json_extract(data, '$.workflow_instance_id')=?""",
            (project, instance),
        ):
            old = json.loads(previous)
            steps.setdefault(old["id"], old)
    if not found or not turns or turns.keys() - steps.keys():
        raise ValueError("missing workflow or execution evidence")
    facts = defaultdict(list)
    for kind, execution, raw in conn.execute(
        """SELECT type,definition_id,json_object(
            'execution_id',json_extract(data,'$.execution_id'),
            'turn_id',json_extract(data,'$.turn_id'),
            'phase',json_extract(data,'$.phase'),
            'source_turn_id',json_extract(data,'$.source_turn_id'))
            FROM governance_records WHERE owner_project=? AND immutable=1 AND type IN
            ('workflow_agent_output_format_repair','workflow_repair_attempt','workflow_output_completion')""",
        (project,),
    ):
        data = json.loads(raw)
        eid = (
            execution if kind == "workflow_output_completion" else data["execution_id"]
        )
        if eid in turns:
            facts[eid].append((kind, data))
    for (eid,) in conn.execute(
        """SELECT json_extract(data, '$.request.arguments.execution_id')
           FROM governance_records WHERE owner_project=? AND immutable=1
             AND type='workflow_human_decision' AND json_extract(data, '$.approved')=0
             AND json_extract(data,'$.request.operation') IN ('workflow.step.confirm','workflow.step.accept')""",
        (project,),
    ):
        if eid in turns:
            facts[eid].append(("workflow_human_decision", {}))
    for step in steps.values():
        if (
            step.get("agent_revision_id")
            and step.get("turn_id")
            and step["id"] not in turns
        ):
            raise ValueError("missing agent execution usage")
    attempts = [describe(steps[k], turns[k], facts[k]) for k in sorted(turns)]
    counts = Counter()
    for attempt in attempts:
        counts.update(
            {
                key: int(val)
                for key, val in attempt.items()
                if isinstance(val, (bool, int)) and not key.endswith("_ms")
            }
        )
    return {"root_instance_id": root, "attempts": attempts, "counts": dict(counts)}


def snapshot(database, project, root, pages):
    uri = database.resolve().as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("BEGIN")
        return report(db, project, root, pages)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("--project", required=True)
    parser.add_argument("--root", required=True)
    parser.add_argument(
        "--usage",
        type=Path,
        required=True,
        help="JSON array of all query.sessions result pages, view=usage for this root",
    )
    args = parser.parse_args()
    pages = json.loads(args.usage.read_text())
    print(json.dumps(snapshot(args.database, args.project, args.root, pages), indent=2))


if __name__ == "__main__":
    main()
