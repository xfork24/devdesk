"""Focused, offline file and calculation contracts. No live credentials."""

import base64
import io
import json
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

from openpyxl import Workbook, load_workbook

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from inputs import Invalid, digest
from run import process


def material(name, data):
    return {
        "name": name,
        "sha256": digest(data),
        "content_base64": base64.b64encode(data).decode(),
    }


def excel(title, rows, hide=False):
    wb = Workbook()
    ws = wb.active
    ws.title = title
    for row in rows:
        ws.append(row)
    if hide:
        ws.row_dimensions[2].hidden = True
    output = io.BytesIO()
    wb.save(output)
    return material(title + ".xlsx", output.getvalue())


class Reports(unittest.TestCase):
    def setUp(self):
        self.plan = json.loads(
            (ROOT / "tests/fixtures/domain-models/report-plan.json").read_text()
        )
        self.day = "2026-12-14"
        self.rows = [
            ["项目", "工区", "工程量", "日期", "单位"],
            ["一", "A", 12, self.day, "m3"],
            ["一", "A", 18, self.day, "m3"],
            ["一", "小计", 30, self.day, "m3"],
        ]
        self.hours = [
            ["项目", "工区", "工时", "日期"],
            ["一", "A", 3, self.day],
            ["一", "A", 9, self.day],
        ]
        self.request = {
            "day": self.day,
            "plan": self.plan,
            "operation": "preview",
            "materials": [excel("工程量", self.rows), excel("人工", self.hours)],
        }

    def test_separate_aggregation_then_read_back(self):
        result = process(self.request)
        self.assertEqual(
            result["samples"][0]["values"], ["一", "A", "30", "12", "2.50"]
        )
        self.assertEqual(result["samples"][0]["cells"], [["C2", "C3"], ["C2", "C3"]])
        self.assertEqual(result["sources"][0]["excluded"], 1)
        self.request["operation"] = "render"
        built = process(self.request)
        self.assertEqual(built["plan_digest"], result["plan_digest"])
        self.assertEqual(built["sha256"], process(self.request)["sha256"])
        self.assertEqual(result["samples"], built["samples"])
        ws = load_workbook(io.BytesIO(base64.b64decode(built["output_base64"])))["日报"]
        self.assertEqual(ws["A1"].value, self.day)
        self.assertEqual([c.value for c in ws[3]], ["一", "A", 30, 12, 2.5])

    def test_reject_wrong_date_hidden_untrusted_formula_units_and_key(self):
        for index, item in enumerate(["另一项目", "B", "=1+1", "2026-12-13", "cm3"]):
            rows = [row[:] for row in self.rows]
            rows[1][index] = item
            self.request["materials"][0] = excel("工程量", rows)
            with self.subTest(index=index), self.assertRaises(Invalid) as raised:
                process(self.request)
            if index >= 2:
                location = raised.exception.details["location"]
                self.assertEqual(
                    location, "工程量.xlsx / 工程量!" + "ABCDE"[index] + "2"
                )
        self.request["materials"][0] = excel("工程量", self.rows, True)
        with self.assertRaisesRegex(Invalid, "隐藏"):
            process(self.request)

    def test_zero_no_unit_mix_and_declared_operations_only(self):
        self.request["materials"][1] = excel(
            "人工", [self.hours[0], ["一", "A", 0, self.day]]
        )
        for operation in ["divide", "add", "subtract", "eval"]:
            self.plan["compute"]["op"] = operation
            with self.subTest(operation=operation), self.assertRaises(Invalid):
                process(self.request)

    def test_compile_requires_closed_sources_operations_and_output(self):
        def compile_report(plan):
            return process({"operation": "compile", "plan": plan})["plan_digest"]

        self.assertEqual(
            compile_report(self.plan), compile_report(dict(reversed(self.plan.items())))
        )
        for location, adjust in (
            ("sources/0", lambda p: p["sources"][0].update(value="项目")),
            ("sources", lambda p: p["sources"][1].update(keys=["项目"])),
            ("compute/op", lambda p: p["compute"].update(op="subtract")),
            ("compute/op", lambda p: p["compute"].update(op="经项目负责人决定")),
            ("compute", lambda p: p["compute"].update(unresolved="班次待定")),
            ("output/date_cell", lambda p: p["output"].update(date_cell="A2")),
            ("output/columns", lambda p: p["output"]["columns"].pop()),
            ("output", lambda p: p["output"].update(formula="=C3/D3")),
        ):
            plan = json.loads(json.dumps(self.plan))
            adjust(plan)
            with (
                self.subTest(location=location),
                self.assertRaises(Invalid) as rejected,
            ):
                compile_report(plan)
            self.assertEqual(rejected.exception.details["code"], "invalid_plan")
            self.assertEqual(rejected.exception.details["location"], location)

    def test_template_and_integrity(self):
        template = excel("日报", [[self.day], self.plan["output"]["columns"]])
        self.plan["output"].update(template_sha256=template["sha256"], capacity=1)
        self.request.update(operation="render")
        with self.assertRaises(Invalid):
            process(self.request)
        self.request["materials"].append(template)
        self.assertTrue(process(self.request)["verified"])
        template["sha256"] = "0" * 64
        with self.assertRaisesRegex(Invalid, "封存"):
            process(self.request)

    def test_preview_boundaries(self):
        payload = io.BytesIO()
        with zipfile.ZipFile(payload, "w") as archive:
            archive.writestr(
                "word/document.xml",
                '<w:body xmlns:w="urn:word"><w:p><w:t>hello</w:t></w:p></w:body>',
            )
        items = process(
            {
                "operation": "inspect",
                "materials": [
                    self.request["materials"][0],
                    material("notes.md", b"A" * 9000),
                    material("notes.csv", b"x,y\n1,2\n"),
                    material("note.docx", payload.getvalue()),
                    material("evidence.json", b'{"stage":"proposal"}'),
                ],
            }
        )["materials"]
        amount = items[0]["sheets"][0]["rows"][1][2]
        self.assertEqual(amount["cell"], "C2")
        self.assertEqual(amount["data_type"], "n")
        self.assertEqual(amount["number_format"], "General")
        self.assertTrue(items[1]["partial"])
        self.assertEqual(items[2]["rows"][1]["values"], ["1", "2"])
        self.assertEqual(items[3]["paragraphs"][0]["text"], "hello")
        self.assertEqual(items[4]["text"], '{"stage":"proposal"}')

    def test_formula_cache_is_evidence_only_and_hidden_rows_are_located(self):
        rows = [row[:] for row in self.rows]
        rows[1][2] = "=6+6"
        source = base64.b64decode(excel("工程量", rows, True)["content_base64"])
        payload = io.BytesIO()
        with (
            zipfile.ZipFile(io.BytesIO(source)) as src,
            zipfile.ZipFile(payload, "w") as dst,
        ):
            for key in src.namelist():
                data = src.read(key)
                if key == "xl/worksheets/sheet1.xml":
                    sheet = ET.fromstring(data)
                    cache = sheet.find(".//{*}c[@r='C2']/{*}v")
                    cache.text = "12"
                    data = ET.tostring(sheet)
                dst.writestr(key, data)
        book = material("工程量.xlsx", payload.getvalue())
        [item] = process({"operation": "inspect", "materials": [book]})["materials"]
        sheet = item["sheets"][0]
        self.assertEqual(sheet["hidden_rows"], [2])
        formula = sheet["rows"][1][2]
        self.assertEqual(
            (formula["cell"], formula["value"], formula["cached"]), ("C2", "=6+6", "12")
        )
        self.assertTrue(formula["requires_recalculation"])
        self.request["plan"]["sources"][0]["hidden"] = "include"
        self.request["materials"][0] = book
        with self.assertRaises(Invalid) as rejected:
            process(self.request)
        self.assertIn("C2", rejected.exception.details["location"])

    def test_truncated_inputs_are_explicit_and_same_names_keep_distinct_bytes(self):
        items = process(
            {
                "operation": "inspect",
                "materials": [
                    material("说明.txt", b"Approved scope"),
                    material("说明.txt", b"Revised scope"),
                    material("rows.csv", b"id,val\n" + b"A,12\n" * 25),
                ],
            }
        )["materials"]
        self.assertNotEqual(items[0]["sha256"], items[1]["sha256"])
        self.assertEqual(items[1]["text"], "Revised scope")
        self.assertTrue(items[2]["partial"])
        self.assertEqual((items[2]["row_count"], items[2]["rows"][-1]["row"]), (26, 20))
        with self.assertRaisesRegex(Invalid, "CSV 超出范围"):
            process(
                {
                    "operation": "inspect",
                    "materials": [material("wide.csv", b"1," * 256 + b"1")],
                }
            )

    def test_damaged_materials_fail_without_a_partial_success_or_echo(self):
        for name in ("book.xlsx", "scan.pdf", "screenshot.png", "draft.docx"):
            with self.subTest(name=name):
                body = {
                    "operation": "inspect",
                    "materials": [
                        material("notes.txt", b"valid"),
                        material(name, b"private-sample-invalid"),
                    ],
                }
                data = subprocess.check_output(
                    [sys.executable, "-B", ROOT / "sdk/domain/lib/materials/run.py"],
                    input=json.dumps(body).encode(),
                )
                self.assertNotIn(b"private-sample-invalid", data)
                result = json.loads(data)
                self.assertFalse(result["ok"])
                self.assertEqual(result["error"]["code"], "invalid_material")
                self.assertNotIn("result", result)

    def test_no_paths_in_managed_mode(self):
        with self.assertRaisesRegex(Invalid, "仅接受封存"):
            process(
                {
                    "operation": "inspect",
                    "materials": [{"path": "nope", "name": "a.txt"}],
                }
            )


if __name__ == "__main__":
    unittest.main()
