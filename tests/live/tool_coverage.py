#!/usr/bin/env python3
"""Which built-in tools have a real receipt in the given data sets, and which still have none.

Reads the project databases only. A tool counts as called when a call reached a final status there;
native tools count through the sessions of their Harness, whose own events carry the calls.

    python3 tests/live/tool_coverage.py DATA [DATA ...] [--json FILE]"""
import argparse
import json
import sqlite3
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CATALOGS = ("kernel", "plugins/software-development/catalog", "plugins/domain-onboarding/catalog")
NATIVE = {"claude_code.native": "claude_code", "dsh.native": "dsh", "mcode.native": "mcode",
          "opencode.native": "opencode", "pi.native": "pi", "zcode.native": "zcode", "harness.native": "codex"}
CALLS = {"controller_tool_call": "method", "platform_call": "handler", "tool_call": "handler", "agent_context_call": "method"}


def shipped():
    names = {}
    for folder in CATALOGS:
        for path in (ROOT / folder).rglob("*.json"):
            record = json.loads(path.read_text())
            if isinstance(record, dict) and record.get("type") == "tool":
                names.setdefault(record["data"]["qualified_name"], []).append(f"{record['identity']}:{record['revision']}")
    return names


def calls(data):
    """(tool, status) counts of one data set."""
    counted = Counter()
    for path in Path(data).expanduser().rglob("project.sqlite3"):
        db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
        marks = ",".join("?" * len(CALLS))
        for kind, text in db.execute(f"SELECT type,data FROM governance_records WHERE type IN ({marks})", tuple(CALLS)):
            row = json.loads(text)
            name = row.get(CALLS[kind]) or row.get("qualified_name") or row.get("method") or row.get("tool")
            counted[(name, row.get("status"))] += 1
        for harness, count in db.execute("SELECT json_extract(s.runtime_binding,'$.adapter_version'),count(*) FROM conversation_events e JOIN sessions s"
                                         " ON s.id=e.session_id WHERE e.kind='tool' GROUP BY 1"):
            counted[(f"native:{(harness or '').split('-')[0]}", "succeeded")] += count
        db.close()
    return counted


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("data", nargs="+")
    parser.add_argument("--json", type=Path)
    args = parser.parse_args()
    seen = defaultdict(Counter)
    for folder in args.data:
        for (name, status), count in calls(folder).items():
            seen[name][status] += count
    rows = [{"tool": name, "revisions": sorted(refs),
             "calls": dict(seen.get(name, {}) or seen.get(f"native:{NATIVE.get(name)}", {}))}
            for name, refs in sorted(shipped().items())]
    missing = [r["tool"] for r in rows if not r["calls"].get("succeeded")]
    unknown = {str(k): dict(v) for k, v in seen.items() if k not in {r["tool"] for r in rows} and not str(k).startswith("native:")}
    if args.json:
        args.json.write_text(json.dumps({"tools": rows, "without_success": missing, "other_calls": unknown}, ensure_ascii=False, indent=2) + "\n")
    for row in rows:
        if row["calls"]:
            print(f"{row['tool']:40} " + " ".join(f"{k}={v}" for k, v in sorted(row["calls"].items(), key=str)))
    print(f"工具 {len(rows)}，有成功回执 {len(rows) - len(missing)}，没有 {len(missing)}：{' '.join(missing)}")
    if unknown:
        print("目录外的调用：", unknown)


if __name__ == "__main__":
    sys.exit(main())
