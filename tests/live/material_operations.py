#!/usr/bin/env python3
"""Every operation of `material.process` once with a valid and once with an invalid request, through a real Host.

A disposable Host is started on loopback. Files are read back with libraries that the platform does not
share with the operation under test. No model is called; recognition uses Tesseract.

    python tests/live/material_operations.py --host target/debug/devdesk-host [--out REPORT.json]"""
import argparse
import base64
import io
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

from openpyxl import load_workbook
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tests/entrypoints"), str(ROOT / "tests/support"), str(ROOT / "tests/fixtures/domain-services/site"),
                str(ROOT / "tests/performance"), str(ROOT / "sdk/domain/lib/materials")]
from document_materials import material, saved  # noqa: E402
from domain_services import start  # noqa: E402
from material_v4 import DAY, reconciliation  # noqa: E402
from ocr_local_models import upload  # noqa: E402
from report_materials import excel  # noqa: E402
from workbench_release import Client, stop  # noqa: E402


def words(*lines):
    image = Image.new("RGB", (900, 120 * len(lines)), "white")
    for index, line in enumerate(lines):
        ImageDraw.Draw(image).text((40, 25 + 120 * index), line, fill="black", font_size=56)
    return image


def book(data):
    return load_workbook(io.BytesIO(data))


def pages(data):
    """Counted by Poppler, which only the reader of the platform uses for text."""
    with tempfile.NamedTemporaryFile(suffix=".pdf") as file:
        file.write(data)
        file.flush()
        return int(re.search(r"Pages:\s+(\d+)", subprocess.run(["pdfinfo", file.name], capture_output=True, text=True, check=True).stdout)[1])


def paragraphs(data):
    """Straight from the archive, so the check shares nothing with the writer."""
    body = ZipFile(io.BytesIO(data)).read("word/document.xml").decode()
    return ["".join(re.findall(r"<w:t[^>]*>([^<]*)</w:t>", part)) for part in re.findall(r"<w:p[ >].*?</w:p>", body, re.S)]


FILES = {"render": "xlsx", "workbook": "xlsx", "sheet_write": "xlsx", "word_write": "docx", "pdf_merge": "pdf", "pdf_render": "png",
         "image_transform": "png"}


class Trial:
    def __init__(self, client):
        self.client, self.rows = client, []
        self.scope = {"project_id": client.call("project.create", command_id=uuid4().hex, payload={"title": "材料能力"})["id"]}

    def pin(self, item):
        return upload(self.client, self.scope, item)

    def call(self, operation, pins=(), **options):
        if operation in FILES:
            options.setdefault("filename", f"{operation}.{FILES[operation]}")
        return self.client.call("material.process", **self.scope, operation=operation, materials=list(pins),
                                command_id=uuid4().hex, **options)

    def content(self, result):
        """The bytes of a produced file, however the Host hands it over."""
        if result.get("output_base64"):
            return base64.b64decode(result["output_base64"])
        with self.client.request("/materials/content", {**self.scope, "reference": result["output"]}) as reply:
            return reply.read()

    def check(self, operation, good, bad, proof):
        row = {"operation": operation, "accepted": False, "refused": False}
        try:
            result = good()
            proof(result)
            row["accepted"] = True
        except Exception as error:
            row["problem"] = f"{type(error).__name__}: {str(error)[:600]}"
        try:
            bad()
            row["refusal"] = "没有拒绝"
        except Exception as error:
            row["refusal"] = str(error)[:300]
            row["refused"] = "HTTP" not in type(error).__name__
        self.rows.append(row)
        print("通过" if row["accepted"] and row["refused"] else "失败", operation, row.get("problem", ""), "｜拒绝：", row["refusal"], flush=True)


def expect(condition, value):
    if not condition:
        raise AssertionError(f"结果不符：{json.dumps(value, ensure_ascii=False, default=str)[:500]}")


def run(client):
    t = Trial(client)
    photo = t.pin(material("slip.png", saved(words("Goods in 726", "Pump 45 bar"), "PNG")))
    pdf = t.pin(material("slip.pdf", saved(words("Goods in 726"), "PDF", save_all=True, append_images=[words("Second page")])))
    report = reconciliation()
    sources = [t.pin(item) for item in report["materials"]]
    sheet = t.pin(excel("Stock", [["Item", "Count"], ["Bolt", 12], ["Nut", 30]]))
    word = t.pin(material("receipt.docx", t.content(t.call("word_write", document={
        "blocks": ["Receipt {{id}}", {"rows": [["Name", "Count"], ["Goods", "0"]]}]}))))
    paper = Image.new("RGB", (800, 1040), "white")
    ImageDraw.Draw(paper).line([(56, 40), (760, 78), (730, 1000), (40, 960), (56, 40)], fill="black", width=6)
    ImageDraw.Draw(paper).text((150, 160), "Record 726", fill="black", font_size=64)
    form = t.pin(material("form.png", saved(paper, "PNG")))
    region = [{"key": "line", "rect": [0, 0, 1, 0.5]}]

    def elsewhere(operation):
        """These two take no arguments, so the refusal is that of a project which does not exist."""
        return client.call("material.process", project_id=uuid4().hex, operation=operation, materials=[], command_id=uuid4().hex)

    t.check("material.begin", lambda: t.pin(material("slip-2.png", saved(words("A"), "PNG"))), lambda: t.pin(material("broken.pdf", b"not a pdf")),
            lambda r: expect(r["material_id"], r))
    t.check("inspect", lambda: t.call("inspect", sources), lambda: t.call("inspect", [{**sheet, "sha256": "0" * 64}]),
            lambda r: expect("order" in json.dumps(r), r))
    t.check("preview", lambda: t.call("preview", sources, plan=report["plan"], day=DAY),
            lambda: t.call("preview", sources, plan=report["plan"], day="2026-02-30"),
            lambda r: expect(r["samples"][0]["values"][:5] == ["A", "03", "100", "80", "77"], r))
    t.check("render", lambda: t.call("render", sources, plan=report["plan"], day=DAY), lambda: t.call("render", sources[:2], plan=report["plan"], day=DAY),
            lambda r: expect([c.value for c in book(t.content(r))["Check"][3]][2:7] == [100, 80, 77, 20, 3], r))
    t.check("workbook", lambda: t.call("workbook", workbook={"sheets": [{"name": "Stock", "columns": ["Item", "Count"], "rows": [["=A1", 5]]}]}),
            lambda: t.call("workbook", workbook={"sheets": []}),
            lambda r: expect([c.value for c in book(t.content(r))["Stock"][2]] == ["=A1", 5], r))
    t.check("workbook_read", lambda: t.call("workbook_read", [sheet], range={"sheet": "Stock", "first_row": 2, "rows": 2, "columns": 2}),
            lambda: t.call("workbook_read", [sheet], range={"sheet": "Missing", "first_row": 1, "rows": 1, "columns": 1}),
            lambda r: expect([row[1]["value"] for row in r["rows"]] == [12, 30], r))
    t.check("ocr_options", lambda: t.call("ocr_options"), lambda: elsewhere("ocr_options"),
            lambda r: expect(any(p["id"] == "tesseract" for p in r["profiles"]), r))
    chosen = {"profile": "tesseract", "policy_revision": t.call("ocr_options")["policy_revision"]}
    t.check("recognize", lambda: t.call("recognize", [photo], regions=region, ocr=chosen),
            lambda: t.call("recognize", [photo], regions=[{**region[0], "rect": [0.5, 0, 0.9, 1]}], ocr=chosen),
            lambda r: expect("726" in r["materials"][0]["regions"][0]["text"], r))
    t.check("document_capabilities", lambda: t.call("document_capabilities"), lambda: elsewhere("document_capabilities"),
            lambda r: expect("docx" in r["office"], r))
    t.check("image_info", lambda: t.call("image_info", [photo]), lambda: t.call("image_info", [pdf]),
            lambda r: expect(list(r["size"]) == [900, 240], r))
    t.check("image_transform", lambda: t.call("image_transform", [photo], document={"rect": [0, 0, 0.5, 0.5], "long_edge": 300}),
            lambda: t.call("image_transform", [photo], document={"rect": [0.3, 0.5, 0.8, 0.2]}),
            lambda r: expect(max(Image.open(io.BytesIO(t.content(r))).size) == 300, r))
    t.check("pdf_read", lambda: t.call("pdf_read", [pdf]), lambda: t.call("pdf_read", [photo]), lambda r: expect(r["page_count"] == 2, r))
    t.check("pdf_merge", lambda: t.call("pdf_merge", [pdf, pdf]), lambda: t.call("pdf_merge", [pdf, photo]),
            lambda r: expect(pages(t.content(r)) == 4, r))
    t.check("pdf_render", lambda: t.call("pdf_render", [pdf], document={"page": 2, "resolution": 480}),
            lambda: t.call("pdf_render", [pdf], document={"page": 9, "resolution": 480}),
            lambda r: expect(Image.open(io.BytesIO(t.content(r))).size[0] == 480, r))
    t.check("word_read", lambda: t.call("word_read", [word]), lambda: t.call("word_read", [photo]),
            lambda r: expect(r["blocks"][0]["text"] == "Receipt {{id}}", r))
    t.check("word_write", lambda: t.call("word_write", [word], document={"replace": {"id": "B & C"}}),
            lambda: t.call("word_write", [word], document={"replace": {"missing": "x"}}),
            lambda r: expect(paragraphs(t.content(r))[0] == "Receipt B &amp; C", r))
    t.check("sheet_read", lambda: t.call("sheet_read", [sheet], document={"range": "A1:B3"}), lambda: t.call("sheet_read", [photo]),
            lambda r: expect(r["rows"][1][1]["data"]["value"] == 12, r))
    t.check("sheet_write", lambda: t.call("sheet_write", document={"sheets": [{"name": "Items", "columns": ["Name", "=Code"], "rows": [["A", "001"]]}]}),
            lambda: t.call("sheet_write", document={"sheets": [{"name": "Items", "columns": ["Name"], "rows": [["A", "001"]]}]}),
            lambda r: expect([c.value for c in book(t.content(r))["Items"][2]] == ["A", "001"], r))
    read = uuid4().hex
    t.client.call("material.process", **t.scope, operation="recognize", materials=[form], command_id=read,
                  regions=[{"key": "page", "rect": [0, 0, 1, 1]}], ocr=chosen)
    templates = [{"id": "standard", "anchors": ["Record"], "regions": [{"key": "line", "rect": [0.1, 0.1, 0.4, 0.1]}]}]
    t.check("layout", lambda: t.call("layout", [form], document={"templates": templates, "ocr_command": read}),
            lambda: t.call("layout", [form], document={"templates": templates, "ocr_command": "missing"}),
            lambda r: expect("standard" in json.dumps(r) and "line" in json.dumps(r), r))
    t.check("extract", lambda: t.call("extract", [sheet], document={"table": {"columns": [{"key": "Item"}, {"key": "Count", "type": "number"}]}}),
            lambda: t.call("extract", [sheet], document={"table": {"columns": []}}),
            lambda r: expect("30" in json.dumps(r) and "Bolt" in json.dumps(r), r))
    return t.rows


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="material-operations-") as folder:
        process, origin = start(args.host.resolve(), Path(folder) / "data", None, Path(folder))
        try:
            rows = run(Client(origin, timeout=120))
        finally:
            stop(process)
    if args.out:
        args.out.write_text(json.dumps(rows, ensure_ascii=False, indent=2) + "\n")
    offered = set(json.loads((ROOT / "kernel/core/tools/builtin-tool-material-process-v6.json").read_text())["data"]["input_schema"]
                  ["properties"]["operation"]["enum"])
    left = offered - {row["operation"] for row in rows}
    failed = [row["operation"] for row in rows if not (row["accepted"] and row["refused"])]
    print(f"操作 {len(offered)}，已试 {len(rows)}，未通过 {len(failed)}，未覆盖 {len(left)} {' '.join(sorted(left))}")
    return bool(failed or left)


if __name__ == "__main__":
    sys.exit(main())
