"""Compare measured turn, role, timing and disclosed cost data across A26 arms.

A switch counts two adjacent dispatches to different roles in actual start
order. It does not assume a dependency between concurrent task branches.
"""

import argparse
import os
from collections import Counter
from itertools import pairwise

import engineering_trial as trial
from client import Client
from engineering_approval import digest
from engineering_trial import load, write
from rsi_accounting import account, ledger, summarize
from settlement_fault import BASE
from settlement_trial import HERE, REVIEW


def stats(turns, sessions):
    ordered = sorted(turns, key=lambda t: (t["started"] or 0, t["turn_id"]))

    def role(row):
        return sessions[row["session_id"]]["role_ref"]

    coordinators = [
        r for r in ordered if "team-manager" in role(r) or "coordinator" in role(r)
    ]
    steps = Counter((r["instance_id"], r["step"]) for r in ordered if r.get("step"))
    elapsed = None
    if ordered and all(t["finished"] and t["started"] for t in ordered):
        elapsed = max(t["finished"] for t in ordered) - min(
            t["started"] for t in ordered
        )
    return {
        "total": summarize(ordered),
        "manager": summarize(coordinators),
        "role_changes_in_start_order": sum(
            role(a) != role(b) for a, b in pairwise(ordered)
        ),
        "agent_span_ms": elapsed,
        "repeated_turns": [
            {"instance_id": r, "step": s, "turns": n}
            for (r, s), n in steps.items()
            if n > 1
        ],
        "status": dict(Counter(row["status"] for row in ordered)),
        "order": [
            {
                "role": role(t),
                **{
                    k: t.get(k)
                    for k in (
                        "turn_id",
                        "step",
                        "step_execution_id",
                        "instance_id",
                        "started",
                        "finished",
                        "status",
                    )
                },
            }
            for t in ordered
        ],
    }


class Meter:
    def __init__(self, api, scope):
        self.api = api
        self.scope = scope
        self.project = scope["project_id"]

    def rpc(self, method, params):
        assert method in {
            "query.configuration_records",
            "query.session",
            "query.sessions",
        }
        return self.api.call(method, **self.scope, **params)


def read(arm, *, replica=None, capture=False):
    target = BASE if arm == "fixed" else HERE
    trial.HOST = target / "host"
    project = load(target / ("source.json" if arm == "intake" else "target.json"))
    if replica:
        api, host, data = replica
        client = Meter(api, project)
    else:
        api = trial.connect()
        client = Client(
            api.origin,
            project=project["project_id"],
            domain_epoch=project["domain_epoch"],
        )
        host = load(trial.HOST / "ready.json")["host_sha256"]
        data = trial.HOST / "data"
    assert api.call("query.workspace")["data_root"] == str(data / "core")
    raw = account(client)
    turns, totals = ledger(client)
    assert totals == raw["totals"] and {r["turn_id"] for r in turns} == {
        r["turn_id"] for r in raw["turns"]
    }
    disagreements = {
        key: row["mismatches"]
        for key, row in raw["sessions"].items()
        if row["mismatches"]
    }
    source = load(target / "sender.json")
    root = load(target / "launch.json")["execution_id"]
    tickets = api.call("query.workflow_delegation", **source, root=root)["items"]
    roles = raw["sessions"]
    result = {
        "project": project,
        "host": host,
        "usage": raw,
        "mismatches": disagreements,
        "all": stats(turns, roles),
        "roots": {},
    }
    if arm == "intake":
        assert all(t["root_instance_id"] == root for t in turns)
    else:
        roots = {
            x["value"]["target_root"]: x["value"]
            for x in tickets
            if x["value"].get("target_root")
        }
        assert all(t["root_instance_id"] in roots for t in turns)
        for ident, ticket in roots.items():
            req = ticket["request"]
            body = req["data"].copy()
            attachments = [r["sha256"] for r in body.pop("materials")]
            subset = [t for t in turns if t["root_instance_id"] == ident]
            view = api.call(
                "query.workflow_instance", **project, id=ident, view="detail"
            )
            row = stats(subset, roles)
            row.update(
                {
                    "id": ident,
                    "ticket": ticket["id"],
                    "status": ticket["status"],
                    "revision": req["revision"],
                    "public_data_digest": digest(body),
                    "files": attachments,
                    "workflow": view["runtime"]["workflow_ref"],
                    "standard": view["runtime"]["plan"]["standard_ref"],
                    "mode": load(target / "saved.json")["data"]["orchestration"][
                        "mode"
                    ],
                    "first_step_ms": min(
                        (
                            s["started"]
                            for s in view["runtime"]["steps"]
                            if s.get("started")
                        ),
                        default=None,
                    ),
                    "last_step_ms": max(
                        (
                            s["finished"]
                            for s in view["runtime"]["steps"]
                            if s.get("finished")
                        ),
                        default=None,
                    ),
                }
            )
            result["roots"][str(req["revision"])] = row
    file = REVIEW / (arm + "-usage-" + digest(result)[:12] + ".json")
    write(file, result)
    print(file.name, totals)
    if not capture:
        assert not disagreements, disagreements
    return result


def compare(a, b):
    assert not a["mismatches"] and not b["mismatches"]
    assert a["roots"]["1"]["status"] == "cancelled"
    principal = a["roots"]["2"]
    comparison = b["roots"]["2"]
    for field in ("public_data_digest", "files", "workflow", "standard"):
        assert principal[field] == comparison[field]
    assert principal["mode"] == "agent_auto" and comparison["mode"] == "rust"
    assert principal["manager"]["turn_count"] > 0
    handoff = load(BASE / "fixed-proof.json")["automatic_handoff"]
    if handoff:
        assert handoff["origin"]["kind"] == "driver"
        assert handoff["recovery_execution_id"]
        assert comparison["manager"]["turn_count"] > 0
    else:
        assert comparison["manager"]["turn_count"] == 0
    for project, path in [(principal, HERE), (comparison, BASE)]:
        assert project["status"] in ("reported", "accepted")
        project["workflow_step_span_ms"] = (
            project["last_step_ms"] - project["first_step_ms"]
        )
        evidence = load(path / "agent-evidence.json")
        assert sorted(map(len, evidence["phases"].values())) == [2, 2, 4]
        project["agents"] = evidence
        project["pulls"] = load(path / "pulls.json")["pulls"]
        assert len(project["pulls"]) == 3
    write(
        REVIEW / "A26-comparison.json",
        {
            "pure_fixed_comparison": handoff is None,
            "automatic_handoff": handoff,
            "scope": (
                "Fixed driver initially, then automatic manager recovery. No pure fixed comparison."
                if handoff
                else "Fixed driver throughout."
            ),
            "auto": principal,
            "fixed": comparison,
            "cancelled": a["roots"]["1"],
            "method": "Measured from actual project session receipts. Role changes count adjacent distinct roles in started,turn_id order. The step span includes waiting for approvals. The cancelled requirement is itemized outside both arms. Missing prices are never imputed.",
        },
    )


if __name__ == "__main__":
    assert __debug__
    os.umask(0o077)
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("arm", choices=("intake", "auto", "fixed", "compare"))
    args = p.parse_args()
    compare(read("auto"), read("fixed")) if args.arm == "compare" else read(args.arm)
