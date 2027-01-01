"""The platform scenarios of a service trial on a real isolated Host: a service that reads an image,
numbers its requests per day and delivers a workbook, then the same service made wrong in one way
at a time. Synthetic images; the OCR engine is a stand-in script on PATH.

    python tests/entrypoints/service_scenarios_host.py --host <devdesk-host> [--only NAME] [--keep FILE]

Needs Node and Docker (set DOCKER_HOST to the local unix socket when it is not the default)."""

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from service_trial_host import ENGINE, SDK, image
from domain_trial import run
from service_scenarios import SCENARIOS

DOMAIN, SERVICE, KIND = "slip-desk", "slip-desk.daily", "slip-desk.sequence:1"

# recognize -> ask about unclear values (interactive only) -> read the number -> workbook -> take the number.
HANDLER = """
const refuse = (message) => { throw Object.assign(new Error(message), { code: "refused" }); };
const REGIONS = [{ key: "name", rect: [0, 0, 1, 1] }];
const load = (state) => ({ state: { ...state, step: "sheet" }, effect: { kind: "business", operation: "load", key: state.day } });
const sheet = (state) => ({ state: { ...state, step: "save" }, effect: { kind: "material", operation: "sheet_write", materials: [],
  filename: `slips-${state.day}-${state.number}.xlsx`, document: { sheets: [{ name: "Slips", columns: ["Name"], rows: state.names.map((n) => [n]) }] } } });
const save = (state) => ({ state, effect: { kind: "business", operation: "save", key: state.day,
  expected_revision: state.revision, data: { last: state.number } } });
function process({ input, files, mode, state, receipt }) {
  if (!state) {
    if (input.day === "2026-02-30") refuse("日期无效");
    if (files.some((f) => f.media_type !== "image/png")) refuse("仅支持 PNG");
    return { state: { step: "read", day: input.day }, effect: { kind: "material", operation: "recognize",
      materials: files.map((f) => f.file_id), regions: REGIONS } };
  }
  if (state.step === "read") {
    const names = receipt.materials.map((page) => page.regions[0].text);
    const unclear = receipt.materials.some((page) => page.regions[0].confidence < 0.6);
    const next = { ...state, names, step: "load" };
    if (!unclear || mode !== "interactive") return load(next);
    return { state: next, effect: { kind: "interaction", role: "requester", actions: ["confirm"], data: { rows: names.map((name) => ({ name })) },
      schema: { type: "object", properties: { values: { type: "object", additionalProperties: { type: "string" } } } } } };
  }
  if (state.step === "load") return load(state);
  if (state.step === "sheet") return sheet({ ...state, number: (receipt.data?.last ?? 0) + 1, revision: receipt.revision });
  if (state.step === "save") return save({ ...state, step: "done", file: receipt.output.file_id });
  return { state: null, effect: { kind: "complete", files: [state.file],
    result: { sequence: state.number, rows: state.names.map((name) => ({ name })), report: state.file } } };
}
export const handlers = { "slip-desk.daily.process": process };
"""

# The same service, but the number is taken with the completion itself.
TOGETHER = [
    ('return save({ ...state, step: "done", file: receipt.output.file_id });',
     'return finish({ ...state, step: "taken", file: receipt.output.file_id });\n'
     '  if (state.step === "taken" && receipt.conflict) return load(state);'),
    ('function process(', """const finish = (state) => ({ state, effect: { kind: "complete", files: [state.file],
  result: { sequence: state.number, rows: state.names.map((name) => ({ name })), report: state.file }, on_conflict: "receipt",
  state: [{ operation: "save", key: state.day, expected_revision: state.revision, data: { last: state.number } }] } });
function process("""),
]

# What is wrong with the package, the change that makes it so, and the scenario that must find it.
WRONG = {
    "takes the number before the workbook exists": ([
        ('return sheet({ ...state, number', 'return save({ ...state, step: "book", number'),
        ('if (state.step === "save") return save({ ...state, step: "done", file: receipt.output.file_id });',
         'if (state.step === "book") return sheet(state);\n  if (state.step === "save") state = { ...state, file: receipt.output.file_id };'),
    ], "file_not_stored"),
    "takes every kind of file": ([('if (files.some((f) => f.media_type !== "image/png")) refuse("仅支持 PNG");', "")], "unaccepted_type"),
    "overwrites the number without its revision": ([("expected_revision: state.revision", "expected_revision: 0")], "repeat"),
    "takes the number before it has read anything": ([
        ('return { state: { step: "read", day: input.day }, effect: { kind: "material"',
         'return { state: { step: "first", day: input.day, revision: 0, files: files.map((f) => f.file_id) }, effect: { kind: "business", operation: "load", key: input.day } };\n'
         '  }\n  if (state.step === "first") return save({ ...state, step: "scan", revision: receipt.revision, number: (receipt.data?.last ?? 0) + 1 });\n'
         '  if (state.step === "scan") {\n    return { state: { ...state, step: "read" }, effect: { kind: "material"'),
        ("materials: files.map((f) => f.file_id), regions", "materials: state.files, regions"),
        ('if (!unclear || mode !== "interactive") return load(next);', 'if (!unclear || mode !== "interactive") return sheet(next);'),
        ('if (state.step === "load") return load(state);', 'if (state.step === "load") return sheet(state);'),
        ('return save({ ...state, step: "done", file: receipt.output.file_id });', 'state = { ...state, file: receipt.output.file_id };'),
    ], "recognition_unavailable"),
}


def package(work, handler):
    text = {"type": "string"}
    row = {"type": "object", "properties": {"name": text}, "required": ["name"]}
    state = {"fixed": {"type_ref": KIND}}
    files = {
        "domain.json": {
            "id": DOMAIN, "version": "0.1.0", "title": "单据登记", "entity_types": "configurations/entity-types/sequence.json",
            "businesses": [{"id": "daily", "title": "每日登记", "services": [{"id": SERVICE, "version": 1}]}],
            "requires": {"rpc": ["query.domain.entity", "domain.entity.put"]},
            "runtime": {"entry": "runtime/worker.mjs", "handlers": {SERVICE + ".process": {"entry": "services/daily/handler.mjs"}}}},
        "configurations/entity-types/sequence.json": {KIND: {"name": "sequence", "schema": {
            "type": "object", "properties": {"last": {"type": "integer"}}, "required": ["last"]}}},
        "services/daily/service.json": {
            "id": SERVICE, "version": 1, "title": "每日登记", "handler": SERVICE + ".process", "modes": ["interactive", "none"],
            "input_schema": {"type": "object", "additionalProperties": False, "required": ["day"], "properties": {"day": text}},
            "output_schema": {"type": "object", "required": ["sequence", "rows", "report"], "properties": {
                "sequence": {"type": "integer"}, "rows": {"type": "array", "items": row}, "report": text}},
            "interactions": [{"role": "requester", "actions": ["confirm"], "answer_schema": {"type": "object", "properties": {
                "values": {"type": "object", "additionalProperties": text}}}}],
            "operations": {"load": {"kind": "query", "target": "query.domain.entity", "effect": "state_get", **state},
                           "save": {"kind": "command", "target": "domain.entity.put", "effect": "state_put", **state}},
            "materials": ["recognize", "sheet_write"], "ocr": ["apple_vision", "tesseract"], "min_files": 1, "max_files": 5,
            "ui": {"files": {"accept": ["image/png"]}, "result": {"table": "rows"}}},
        "services/daily/CHANGELOG.md": "首版\n",
        "services/daily/src/handler.mjs": handler,
    }
    root = work / "source"
    for name, body in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body if isinstance(body, str) else json.dumps(body, ensure_ascii=False))
    archive = work / "slips.zip"
    built = subprocess.run(["node", SDK / "cli/devdesk-domain.mjs", "build", root, "--out", archive],
                           env={**os.environ, "DEVDESK_PYTHON": sys.executable}, capture_output=True, text=True)
    assert built.returncode == 0, built.stdout + built.stderr
    return archive


def changed(edits):
    text = HANDLER
    for old, new in edits:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    return text


def signed():
    """No case repeats a day, so a second request of one is for the scenarios to try."""
    unclear, clear = image("slip.png", 40, width=20), image("clear.png", 60)

    def case(kind, file, name, sequence, day="2026-12-21", **more):
        rows = {"name": "Slips", "columns": ["Name"], "rows": [[name]]}
        return {"kind": kind, "input": {"day": day}, "files": [file], "expected": {
            "sequence": sequence, "rows": [{"name": name}], "report": {"$workbook": {"sheets": [rows]}}}, **more}

    confirm = [{"role": "requester", "action": "confirm", "answer": {"values": {}}}]
    return {"kind": "service", "service": SERVICE, "version": 1, "business_id": "daily", "cases": [
        {"kind": "negative", "input": {"day": "2026-02-30"}, "files": [clear], "expected": {}, "reason": "日期无效"},
        case("positive", unclear, "H40", 1, responses=confirm), case("regression", clear, "H60", 1, day="2026-12-22")]}


def trial(host, handler, tools):
    with tempfile.TemporaryDirectory(prefix="scenarios-") as folder, \
            patch.dict(os.environ, {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}"}):
        archive = package(Path(folder), handler)
        result = run({"archive": archive, "domain": DOMAIN, "host": host, "verification": signed()})["trial"]
    assert result["passed"] and [r["id"] for r in result["scenarios"]] == list(SCENARIOS)
    return {row["id"]: row for row in result["scenarios"]}


def sound(rows, gap=True):
    """`gap`: the number is written in a step of its own, so a request cancelled after it keeps it."""
    assert {r["status"] for r in rows.values()} == {"passed"}, {n: r["reason"] for n, r in rows.items() if r["status"] != "passed"}
    values = lambda name, moment: [e["data"]["last"] for e in rows[name]["state"][moment]]
    numbers = lambda name: [(r["role"], r["status"], r["result"].get("sequence")) for r in rows[name]["requests"]]
    assert numbers("repeat") == [("first", "completed", 1), ("second", "completed", 2)], numbers("repeat")
    assert numbers("cancel_before_write") == [("cancelled", "cancelled", None), ("next", "completed", 1)]
    assert (values("cancel_before_write", "after"), values("cancel_before_write", "after_next")) == ([], [1])
    assert numbers("cancel_before_delivery") == [("cancelled", "cancelled", None), ("next", "completed", 2 if gap else 1)]
    assert values("cancel_before_delivery", "after") == ([1] if gap else []), "the number stays taken only once written"
    assert values("cancel_before_delivery", "after_next") == [2 if gap else 1]
    assert any("不能下载" in c["check"] for c in rows["cancel_before_delivery"]["checks"]), "a workbook had been made"
    away = rows["file_not_stored"]["requests"]
    assert (away[0]["error"]["code"], away[1]["status"], away[2]["result"]["sequence"]) == ("storage", "cancelled", 1), away
    engine = rows["recognition_unavailable"]["requests"]
    assert (engine[0]["error"]["code"], engine[1]["status"]) == ("dependency_unavailable", "completed"), engine
    assert engine[0]["request_id"] == engine[1]["request_id"]
    assert "待确认 service.respond" in rows["other_subject"]["checks"][1]["observed"]
    assert rows["unaccepted_type"]["requests"][0]["error"]["message"] == "仅支持 PNG"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--only", help="part of the name of one wrong package, `sound` or `together`")
    parser.add_argument("--keep", type=Path, help="write the record of the sound package to this file")
    args = parser.parse_args()
    host = args.host.resolve()
    with tempfile.TemporaryDirectory(prefix="scenarios-tools-") as folder:
        tools = Path(folder)
        engine = tools / "swift"
        engine.write_text(ENGINE)
        engine.chmod(0o755)
        if args.only in (None, "sound"):
            rows = trial(host, HANDLER, tools)
            if args.keep:
                args.keep.write_text(json.dumps(list(rows.values()), ensure_ascii=False, indent=2))
            sound(rows)
            print("PASS 正确的包：", "、".join(rows), flush=True)
        if args.only in (None, "together"):
            sound(trial(host, changed(TOGETHER), tools), gap=False)
            print("PASS 编号随办结一起写入的包：任何时候取消都不留空号", flush=True)
        for name, (edits, found) in WRONG.items():
            if args.only and args.only not in name:
                continue
            rows = trial(host, changed(edits), tools)
            failed = {n: r for n, r in rows.items() if r["status"] == "failed"}
            assert found in failed and failed[found]["owner"] == "delivery", {n: r["reason"] for n, r in failed.items()}
            assert all(r["owner"] == "delivery" for r in failed.values()), {n: r["reason"] for n, r in failed.items()}
            print(f"PASS 写错的包（{name}）未通过 {'、'.join(failed)}：{failed[found]['reason'][:300]}", flush=True)


if __name__ == "__main__":
    main()
