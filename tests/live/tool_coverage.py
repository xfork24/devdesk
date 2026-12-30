#!/usr/bin/env python3
"""Which built-in tools have a real successful and a real refused call in the data of the given runs.

    tool_coverage.py DATA... [--out FILE]

Each DATA is the data directory of a Host. Only calls that an Agent or a workflow step made are counted;
reading them does not open the data set for writing."""
import argparse
import collections
import contextlib
import json
import sqlite3
from pathlib import Path

from export_evidence import feature_database

ROOT = Path(__file__).resolve().parents[2]
CALLS = "SELECT data FROM governance_records WHERE type IN ('platform_call','controller_tool_call','tool_call','external_tool_call','agent_context_call')"


def catalogue():
    for path in [*ROOT.glob("kernel/*/tools/*.json"), *ROOT.glob("plugins/*/catalog/tools/*.json")]:
        record = json.loads(path.read_text())
        implementation = record["data"]["implementation"]
        yield record["identity"], implementation if isinstance(implementation, str) else implementation["kind"], record["data"]["qualified_name"]


def databases(roots, stack):
    """Every project and the finished work it has packed away."""
    for root in roots:
        for path in [*root.rglob("project.sqlite3"), *root.rglob("global.sqlite3")]:
            live = stack.enter_context(contextlib.closing(sqlite3.connect(f"file:{path}?mode=ro", uri=True)))
            yield live
            if live.execute("SELECT 1 FROM sqlite_schema WHERE name='feature_cuts'").fetchone():
                for feature, in live.execute("SELECT feature_id FROM feature_cuts").fetchall():
                    yield stack.enter_context(feature_database(live, path.parent, feature, require_pack=True))


def calls(roots):
    with contextlib.ExitStack() as stack:
        for db in databases(roots, stack):
            try:
                rows = [json.loads(data) for (data,) in db.execute(CALLS)]
            except sqlite3.OperationalError:
                continue
            for row in rows:
                error = row.get("error") or (row.get("receipt") or {}).get("error") or {}
                name = row.get("handler") or row.get("method") or row.get("name") or (row.get("definition") or {}).get("name")
                yield name, row.get("status"), error.get("code") if isinstance(error, dict) else None


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("data", nargs="+", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    seen = collections.defaultdict(collections.Counter)
    for name, status, code in calls(args.data):
        seen[name][status if not code else f"{status}:{code}"] += 1
    rows = [{"tool": identity, "kind": kind, "name": name, "calls": dict(seen[name])} for identity, kind, name in sorted(catalogue())]
    known = {row["name"] for row in rows}
    report = {"tools": rows, "without_success": [r["name"] for r in rows if r["kind"] == "platform" and not any(k.startswith("succeeded") for k in r["calls"])],
              "other_calls": {str(k): dict(v) for k, v in seen.items() if k not in known}}
    if args.out:
        args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(len(rows), "个工具", dict(collections.Counter(row["kind"] for row in rows)))
    print(len(report["without_success"]), "个平台工具没有成功记录：", ", ".join(report["without_success"]))
    print("不在目录中的调用：", report["other_calls"])


if __name__ == "__main__":
    main()
