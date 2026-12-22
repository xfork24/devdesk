"""Isolated service trials on a real Host: several files and rows, a signed workbook, a restart
while a request waits, hold-out quality, more images and regions than one engine call takes, and
an OCR engine that is down. Synthetic images; the OCR engine is a stand-in script on PATH.

    python tests/entrypoints/service_trial_host.py --host <devdesk-host>

Needs Node and Docker (set DOCKER_HOST to the local unix socket when it is not the default)."""

import argparse
import base64
import copy
import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
SDK = ROOT / "sdk/domain"
sys.path.insert(0, str(SDK / "lib/materials"))
from domain_trial import run
from inputs import Invalid, digest
from PIL import Image

DOMAIN, SERVICE = "plant-labels", "plant-labels.read"
REGIONS = 15

# Every image yields one plant; "blank.png" yields none. A narrow image is hard to read.
HANDLER = """
const REGIONS = Array.from({ length: %d }, (_, i) => ({ key: "part" + i, rect: [0, 0, 1, 1] }));
const refuse = (message) => { throw Object.assign(new Error(message), { code: "refused" }); };
const box = { x: 0.1, y: 0.1, w: 0.5, h: 0.5 };
function process({ input, files, state, receipt }) {
  if (!state) {
    if (input.season === "winter") refuse("冬季不登记");
    return { state: { step: "read" }, effect: { kind: "material", operation: "recognize",
      materials: files.map((f) => f.file_id), regions: REGIONS } };
  }
  if (state.step === "read") {
    const plants = [], marks = [];
    receipt.materials.forEach((page, file) => {
      if (page.regions.length !== REGIONS.length || page.regions.some((r, i) => r.key !== "part" + i)) refuse("区域顺序不对");
      const name = page.regions[0].text;
      if (page.name === "blank.png") return;
      plants.push({ plant: name, photo: page.name });
      marks.push({ row: plants.length, field: "plant", confidence: page.regions.at(-1).confidence, file, box });
    });
    const doubts = marks.filter((m) => m.confidence < 0.6).map((m) => ({ key: m.row + ":plant", current: plants[m.row - 1].plant,
      confidence: m.confidence, file: m.file, box }));
    const next = { step: "write", plants, marks, doubts };
    if (!doubts.length) return { state: next, effect: { kind: "continue" } };
    return { state: next, effect: { kind: "interaction", role: "requester", actions: ["confirm"], data: { list: plants, doubts },
      schema: { type: "object", properties: { fixes: { type: "object", additionalProperties: { type: "string" } } } } } };
  }
  if (state.step === "write") {
    const fixes = receipt?.answer?.fixes ?? {};
    const plants = state.plants.map((p, i) => ({ ...p, plant: fixes[i + 1 + ":plant"] ?? p.plant }));
    return { state: { ...state, step: "done", plants }, effect: { kind: "material", operation: "sheet_write", materials: [],
      filename: "plants.xlsx", document: { sheets: [{ name: "植物", columns: ["植物", "照片"], rows: plants.map((p) => [p.plant, p.photo]) }] } } };
  }
  return { state: null, effect: { kind: "complete", files: [receipt.output.file_id],
    result: { list: state.plants, scores: state.marks, sheet: receipt.output.file_id } } };
}
export const handlers = { "plant-labels.read.process": process };
""" % REGIONS

# Stands in for the Vision runner: the reading is the image height, the score its width.
ENGINE = """#!%s
import json, sys
from PIL import Image
if "--probe" in sys.argv:
    print(json.dumps({"languages": ["en"], "revision": 1})); raise SystemExit
out = []
for path in sys.argv[2:]:
    width, height = Image.open(path).size
    out.append({"text": "H%%d" %% ((height - 24) // 2), "confidence": 0.4 if width < 80 else 0.95, "error": False})
print(json.dumps(out))
""" % sys.executable


def image(name, height, width=60):
    out = io.BytesIO()
    Image.new("RGB", (width, height), "white").save(out, "PNG")
    data = out.getvalue()
    return {"name": name, "sha256": digest(data), "content_base64": base64.b64encode(data).decode()}


def package(work):
    text = {"type": "string"}
    row = {"type": "object", "properties": {"plant": text, "photo": text}, "required": ["plant", "photo"]}
    mark = {"type": "object", "properties": {"row": {"type": "integer"}, "field": text, "confidence": {"type": ["number", "null"]},
                                             "file": {"type": "integer", "minimum": 0}, "box": {"type": "object"}}}
    files = {
        "domain.json": {"id": DOMAIN, "version": "0.1.0", "title": "植物标签",
                        "businesses": [{"id": "read", "title": "登记植物", "services": [{"id": SERVICE, "version": 1}]}],
                        "requires": {"rpc": []},
                        "runtime": {"entry": "runtime/worker.mjs",
                                    "handlers": {SERVICE + ".process": {"entry": "services/read/handler.mjs"}}}},
        "services/read/service.json": {
            "id": SERVICE, "version": 1, "title": "登记植物", "handler": SERVICE + ".process", "modes": ["interactive"],
            "input_schema": {"type": "object", "additionalProperties": False, "properties": {
                "season": {"type": "string", "enum": ["winter", "spring"]}}},
            "output_schema": {"type": "object", "required": ["list", "scores", "sheet"], "properties": {
                "list": {"type": "array", "items": row}, "scores": {"type": "array", "items": mark}, "sheet": text}},
            "materials": ["recognize", "sheet_write"], "ocr": ["apple_vision", "tesseract"], "min_files": 1, "max_files": 40,
            "ui": {"result": {"table": "list", "confidence": "scores", "threshold": 0.6,
                              "labels": {"plant": "植物", "photo": "照片"}},
                   "interaction": {"rows": "list", "cells": "doubts"}}},
        "services/read/CHANGELOG.md": "首版\n",
    }
    root = work / "source"
    for name, body in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body if isinstance(body, str) else json.dumps(body, ensure_ascii=False))
    source = root / "services/read/src/handler.mjs"
    source.parent.mkdir()
    source.write_text(HANDLER)
    archive = work / "labels.zip"
    built = subprocess.run(["node", SDK / "cli/devdesk-domain.mjs", "build", root, "--out", archive],
                           env={**os.environ, "DEVDESK_PYTHON": sys.executable}, capture_output=True, text=True)
    assert built.returncode == 0, built.stderr
    return archive


def case(kind, files, plants, fixes=None, given=None, sign=True):
    expected = {"list": [{"plant": p, "photo": n} for p, n in plants]}
    if sign:
        expected["sheet"] = {"$workbook": {"sheets": [{
            "name": "植物", "columns": ["植物", "照片"], "rows": [list(p) for p in plants]}]}}
    responses = [] if fixes is None else [{"role": "requester", "action": "confirm", "answer": {"fixes": fixes}}]
    return {"kind": kind, "input": given or {}, "files": files, "responses": responses, "expected": expected,
            **({"interaction_mode": "interactive"} if fixes is None else {})}


def signed(cases, **extra):
    return {"kind": "service", "service": SERVICE, "version": 1, "business_id": "read", "page": "platform",
            "cases": cases, **extra}


def refused(request, code, text):
    try:
        run(request)
    except Invalid as error:
        assert error.details["code"] == code and text in error.details["message"], error.details
        return
    raise AssertionError("expected a refusal: " + text)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    host = parser.parse_args().host.resolve()
    with tempfile.TemporaryDirectory(prefix="trial-host-") as directory:
        work = Path(directory)
        archive = package(work)
        tools = work / "tools"
        tools.mkdir()
        engine = tools / "swift"
        engine.write_text(ENGINE)
        engine.chmod(0o755)

        def request(plan):
            return {"archive": archive, "domain": DOMAIN, "host": host, "verification": plan}

        doubtful, clear = image("a.png", 40, width=20), image("c.png", 60)
        three = [doubtful, image("blank.png", 50), clear]
        many = [image(f"{i}.png", 30 + i) for i in range(19)]
        refusal = {"kind": "negative", "input": {"season": "winter"}, "files": [clear], "expected": {},
                   "reason": "冬季不登记", "interaction_mode": "interactive"}
        public = [case("positive", three, [("Fern", "a.png"), ("H60", "c.png")], {"1:plant": "Fern"}),
                  case("positive", many, [(f"H{30 + i}", f"{i}.png") for i in range(19)]), refusal]
        with patch.dict(os.environ, {"PATH": f"{tools}{os.pathsep}{os.environ['PATH']}"}):
            trial = run(request(signed(public)))["trial"]
            first, batch, _ = trial["cases"]
            assert first["resumed_after_restart"] and "resumed_after_restart" not in batch
            assert [w["verified_cells"] for w in first["workbooks"] if w.get("basis") == "signed"] == [6]
            assert first["workbooks"][0]["signed_table"] == {"columns": ["photo", "plant"], "same": True}, first["workbooks"]
            browser = bool(os.environ.get("DEVDESK_TRIAL_BROWSER_BIN"))
            assert trial["page"]["status"] == ("verified" if browser else "not_verified"), trial["page"]
            if browser:
                board = first["interactions"][0]["workbench"]
                assert (board["rows"], board["files_without_rows"], board["pending"]) == (2, 1, 1), board
                assert first["page_form"]["unset_choices"] == ["season"]
            print("PASS 多图多行、空页、签署工作簿、等待中重启和", trial["page"]["status"])

            wrong = copy.deepcopy(public[:1])
            wrong[0]["expected"]["sheet"]["$workbook"]["sheets"][0]["rows"][1][0] = "H61"
            refused(request(signed(wrong)), "invalid_material", "植物!A3")

            # One reading is wrong in each hold-out: pointed out in the first, silent in the second.
            policy = {"min_samples": 2, "min_field_accuracy": 0.5, "max_unflagged_errors": 1}
            private = [case("holdout", [doubtful, clear], [("Oak", "a.png"), ("H60", "c.png")], {}, sign=False),
                       case("holdout", [clear, image("d.png", 70)], [("H60", "c.png"), ("Elm", "d.png")], sign=False)]
            quality = run(request(signed(private, quality_policy=policy)))["trial"]["quality"]
            assert quality == {"policy": policy, "samples": 2, "fields": 4, "matched": 2, "accuracy": 0.5,
                               "unflagged_errors": 1, "passed": True}, quality
            strict = run(request(signed(private, quality_policy={**policy, "max_unflagged_errors": 0})))["trial"]
            assert strict["passed"] is False and strict["quality"]["passed"] is False
            refused(request(signed(private)), "invalid_material", "list")
            print("PASS 留验按已签政策汇总，没有政策时逐字比较")

            # The engine and its fallback stop. The refusal case must not pass on it either.
            for name in ("swift", "tesseract"):
                (tools / name).write_text("#!/bin/sh\nexit 1\n")
                (tools / name).chmod(0o755)
            refused(request(signed(public[:1])), "dependency_unavailable", "识别引擎没有返回结果")
            print("PASS 识别引擎停止时按技术失败结束")


if __name__ == "__main__":
    main()
