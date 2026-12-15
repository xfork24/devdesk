"""Synthetic fixed forms, receipt ledger, offline calibration and reconciliation."""

import base64
import io
import sys
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import patch

from openpyxl import load_workbook
from PIL import Image, ImageDraw
from report_materials import Invalid, digest, excel, material
from report_materials import process as legacy

sys.path.insert(
    0, str(Path(__file__).resolve().parents[2] / "sdk/domain/lib/materials")
)

from calibration import apply_scores, evaluate, prepare
from run_v4 import process

DAY = "2026-12-15"


def reconciliation():
    sources = []
    files = []
    for name, values in (
        ("order", [100]),
        ("delivery", [50, 30]),
        ("receipt", [40, 37]),
    ):
        sources.append(
            {
                "id": name,
                "sheet": name,
                "name": name + ".xlsx",
                "date": "Date",
                "keys": ["Vendor", "SKU"],
                "value": "Qty",
                "unit": "kg",
                "unit_column": "Unit",
            }
        )
        files.append(
            excel(
                name,
                [
                    ["Date", "Vendor", "SKU", "Qty", "Unit"],
                    *[[DAY, "A", "03", v, "kg"] for v in values],
                ],
            )
        )
    plan = {
        "version": 2,
        "domain": {
            "id": "stock-test",
            "name": "收货核对",
            "revision": 1,
            "version": "1.0.0",
        },
        "sources": sources,
        "metrics": [
            *({"op": "sum", "source": s["id"]} for s in sources),
            {"op": "subtract", "source": "order", "right": "delivery", "scale": 0},
            {"op": "subtract", "source": "delivery", "right": "receipt", "scale": 0},
            {"op": "count", "source": "receipt"},
            {"op": "divide", "source": "receipt", "right": "order", "scale": 3},
        ],
        "output": {
            "sheet": "Check",
            "header": 2,
            "date_cell": "A1",
            "columns": [
                "Vendor",
                "SKU",
                "Orders",
                "Delivered",
                "Received",
                "Due",
                "Diff",
                "Lines",
                "Rate",
            ],
        },
    }
    return {"plan": plan, "materials": files, "day": DAY, "operation": "render"}


def scores():
    base = {
        "engine": "ocr_model",
        "provider": "synthetic",
        "model": "fixed-2",
        "revision": "v2",
        "language": "en",
        "script": "printed",
        "field_type": "code",
        "confidence_source": "engine",
        "key": "code",
    }
    return [
        {
            **base,
            "split": "train" if i < 3 else "test",
            "original_sha256": digest(str(i).encode()),
            "confidence": c,
            "correct": i == 1,
        }
        for i, c in enumerate([0.4, 0.45, 1, 1, None])
    ]


def picture(index=0, rotate=False, blank=False):
    image = Image.new("RGB", (400, 520), "white")
    draw = ImageDraw.Draw(image)
    if not blank:
        draw.line(
            [
                (28 + index % 8, 20),
                (380, 39),
                (365, 500),
                (20, 480),
                (28 + index % 8, 20),
            ],
            fill="black",
            width=3,
        )
    draw.text((54, 80), str(index), fill="black", font_size=24)
    out = io.BytesIO()
    if rotate:
        image = image.transpose(Image.Transpose.ROTATE_270)
    image.save(out, "PNG")
    return material("page.png", out.getvalue())


def form(pin, text="Delivery", rotation=0):
    regions = [
        {"key": f"line{j}", "rect": [0.1, 0.1 + j * 0.1, 0.2, 0.06]} for j in range(7)
    ]
    templates = [
        {
            "id": "standard",
            "anchors": ["Record"],
            "exclude": ["Date"],
            "regions": regions,
        },
        {"id": "dated", "anchors": ["Record", "Date"], "regions": regions},
        {"id": "delivery", "anchors": ["Delivery"], "regions": regions[:2]},
    ]
    return {
        "operation": "layout",
        "materials": [pin],
        "document": {"ocr_command": "a", "templates": templates, "rotation": rotation},
        "_evidence": {
            "ocr": {
                "sha256": pin["sha256"],
                "regions": [{"rect": [0, 0, 1, 1], "text": text}],
            }
        },
    }


def fields(pin, layout):
    regions = [
        {
            "key": r["key"],
            "rect": r["rect"],
            "confidence": 1,
            "text": str(j),
            "request_id": str(j),
            "candidates": [{"request_id": str(j), "model": "example", "revision": "1"}],
        }
        for j, r in enumerate(layout["regions"])
    ]
    return {
        "operation": "extract",
        "materials": [pin],
        "document": {
            "ocr_command": "b",
            "layout_command": "layout",
            "fields": [{"key": r["key"], "type": "integer"} for r in regions],
        },
        "_evidence": {
            "layout": layout,
            "ocr": {"sha256": pin["sha256"], "regions": regions},
        },
    }


def table(pin, **options):
    columns = [{"key": "SKU"}, {"key": "Qty", "type": "number"}]
    return process(
        {
            "operation": "extract",
            "materials": [pin],
            "document": {"table": {"columns": columns}, **options},
        }
    )


class Enhanced(unittest.TestCase):
    def test_layout(self):
        for title, angle, count in (
            ("Record", 0, 7),
            ("Record Date", 90, 7),
            ("Delivery", 0, 2),
        ):
            pin = picture(1, angle)
            result = process(form(pin, title, angle))
            self.assertTrue(result["matched"], result)
            self.assertEqual(len(result["regions"]), count)
            req = fields(pin, result)
            data = process(req)
            self.assertFalse(data["needs_review"])
            for i, f in enumerate(data["fields"].values()):
                self.assertEqual(f["value"], i)
                self.assertEqual(f["source"]["quad"], result["regions"][i]["quad"])
            r = req["_evidence"]["ocr"]["regions"][0]
            for attr in (
                {"disagreement": True},
                {"text": "3!"},
                {"calibration_status": "unavailable"},
                {"confidence": None},
            ):
                with patch.dict(r, attr):
                    self.assertTrue(process(req)["needs_review"])
            r["rect"] = [0, 0, 1, 1]
            with self.assertRaises(Invalid):
                process(req)

    def test_manual_and_failures(self):
        pin = picture(blank=True)
        for text, issue in (
            ("Record Delivery", "ambiguous_layout"),
            ("Unknown", "unknown_layout"),
            ("Record", "missing_border"),
        ):
            self.assertEqual(process(form(pin, text))["issue"], issue)
        req = form(pin)
        req["document"]["quad"] = [[0, 0], [1, 0], [1, 1], [0, 1]]
        self.assertEqual(process(req)["mode"], "manual")
        req["document"]["quad"].reverse()
        with self.assertRaises(Invalid):
            process(req)

    def test_calibration(self):
        samples = scores()
        stats = evaluate({"samples": samples, "min_samples": 2})
        table = stats["table"]
        row = stats["blind"][0]
        self.assertEqual(
            (row["missing"], row["full_score_errors"], row["raw"]["wrong"]), (1, 1, 1)
        )
        self.assertIsNone(row["calibrated"]["false_accept_rate"])
        select = {
            "version": table["version"],
            "language": "en",
            "script": "printed",
            "fields": {"code": "code"},
        }
        tables = prepare(table, select, [{"key": "code"}])
        for revision, value in (("v2", 0.5), ("v3", None)):
            c = {**samples[0], "revision": revision, "request_id": "c"}
            region = {"key": "code", "candidates": [c], "request_id": "c"}
            apply_scores({"materials": [{"regions": [region]}]}, select, tables)
            self.assertEqual(region["calibrated_confidence"], value)
            self.assertEqual(c["confidence"], 0.4)
        with self.assertRaises(Invalid):
            prepare({**table, "min_samples": 3}, select, [{"key": "code"}])
        samples[-1]["original_sha256"] = samples[0]["original_sha256"]
        with self.assertRaises(Invalid):
            evaluate({"samples": samples, "min_samples": 2})

    def test_nominal_and_shuffle(self):
        req = reconciliation()
        result = process(req)
        self.assertTrue(result["verified"])
        self.assertEqual(result["samples"][0]["counts"], [1, 2, 2])
        self.assertEqual(result["samples"][0]["cells"][-1], ["D2", "D3"])
        data = base64.b64decode(result["output_base64"])
        ws = load_workbook(io.BytesIO(data))["Check"]
        self.assertEqual(
            [c.value for c in ws[3]], ["A", "03", 100, 80, 77, 20, 3, 2, 0.77]
        )
        req["materials"].reverse()
        self.assertEqual(result, process(req))
        self.assertEqual(
            process({**req, "operation": "preview"})["projection_digest"],
            result["projection_digest"],
        )

    def test_projection_and_template(self):
        req = reconciliation()
        target = req["plan"]["output"]
        template = excel("Check", [[None], target["columns"]])
        req["materials"].insert(1, template)
        target.update(template_sha256=template["sha256"], capacity=5)
        req["expected_projection"] = process({**req, "operation": "preview"})[
            "projection_digest"
        ]
        self.assertTrue(process(req)["verified"])
        req["plan"]["metrics"][3]["scale"] = 1
        with self.assertRaises(Invalid):
            process(req)
        del req["expected_projection"]
        req["materials"][1] = excel("Check", [["changed"], target["columns"]])
        with self.assertRaises(Invalid):
            process(req)

    def test_single_source_and_unsafe_rows(self):
        req = reconciliation()
        req["materials"] = req["materials"][:1]
        plan = req["plan"]
        plan["sources"] = plan["sources"][:1]
        plan["metrics"] = plan["metrics"][:1]
        plan["output"]["columns"] = plan["output"]["columns"][:3]
        self.assertEqual(process(req)["samples"][0]["values"], ["A", "03", "100"])
        self.assertTrue(
            table(material("incomplete.csv", b"Lost,11\nSKU,Qty\nB,0"))["partial"]
        )
        self.assertTrue(
            table(excel("Stock", [["SKU", "Qty"], ["A", "=55"], ["B", 4]]))["partial"]
        )

    def test_rejections(self):
        req = reconciliation()

        def bad(change):
            clone = deepcopy(req)
            change(clone)
            with self.assertRaises(Invalid):
                process(clone)

        bad(lambda x: x["plan"]["sources"][0].update(unit="L"))
        bad(lambda x: x["plan"]["sources"][0].update(id="delivery"))
        bad(lambda x: x["plan"]["metrics"][-1].update(op="eval"))
        bad(lambda x: x["materials"][0].update(name="another.xlsx"))
        bad(lambda x: x.update(day="2026-12-16"))
        bad(lambda x: x["plan"]["output"].update(template_sha256="a" * 64))
        for sku, qty in (("03", 0), ("03", "=2"), ("04", 20)):
            req["materials"][0] = excel(
                "order",
                [["Date", "Vendor", "SKU", "Qty", "Unit"], [DAY, "A", sku, qty, "kg"]],
            )
            with self.assertRaises(Invalid):
                process(req)
        req["plan"]["missing"] = "zero"
        req["plan"]["metrics"][-1].update(op="add")
        result = process(req)
        self.assertEqual(result["row_count"], 2)
        self.assertEqual(result["sources"][0]["missing_count"], 1)

    def test_dual_outputs_and_paging(self):
        raw = material("goods.csv", b"SKU,Qty\nA,0\nSKU,Qty\nB,21.5\n")
        data = table(raw, size=1)
        self.assertTrue(data["partial"])
        self.assertEqual(data["next_offset"], 1)
        self.assertEqual(table(raw, offset=1)["rows"][0]["id"], 2)
        data = table(raw)
        self.assertFalse(data["partial"] or data["needs_review"])
        rows = [
            ["SKU", "Qty"],
            *[[c["value"] for c in r["cells"].values()] for r in data["rows"]],
        ]
        self.assertEqual(rows[1:], [["A", 0], ["B", 21.5]])
        for op, doc, name in [
            (
                "word_write",
                {"blocks": [{"rows": [list(map(str, r)) for r in rows]}]},
                "receipt.docx",
            ),
            (
                "sheet_write",
                {"sheets": [{"name": "Stock", "start": "A1", "rows": rows}]},
                "ledger.xlsx",
            ),
        ]:
            output = legacy(
                {"operation": op, "materials": [], "document": doc, "filename": name}
            )
            res = table(material(name, base64.b64decode(output["output_base64"])))
            self.assertEqual(
                [r["cells"]["Qty"]["value"] for r in res["rows"]], [0, 21.5]
            )
            self.assertIn(
                "part" if op == "word_write" else "cell",
                res["rows"][0]["cells"]["Qty"]["source"],
            )
        for text in (
            "SKU,Qty,Qty\nA,0,0",
            "SKU,Qty\nA",
            "SKU,Qty\nA,4x",
            "SKU,Qty\nA,999999999999999.99",
        ):
            self.assertTrue(table(material("bad.csv", text.encode()))["needs_review"])

    def test_native_and_scanned(self):
        req = {
            "operation": "extract",
            "materials": [material("goods.pdf", b"pdf")],
            "document": {
                "delimiter": "|",
                "table": {
                    "continue_rows": True,
                    "columns": [{"key": "SKU"}, {"key": "Qty", "type": "number"}],
                },
            },
        }
        pages = {
            "page_count": 2,
            "next_page": None,
            "pages": [
                {"page": 1, "text": "SKU|Qty\nA|", "partial": False},
                {"page": 2, "text": "", "partial": False},
            ],
        }
        with patch("extract.pdf_job", return_value=(pages, None)):
            self.assertTrue(process(req)["partial"])
            req["_evidence"] = {
                "scans": {
                    "2": {
                        "ocr": {
                            "regions": [
                                {
                                    "text": "SKU|Qty\n|12\nB|6",
                                    "rect": [0, 0, 1, 1],
                                    "confidence": 0.9,
                                    "candidates": [],
                                }
                            ]
                        },
                        "render": {"sha256": "b" * 64, "to_oriented_pixels": []},
                        "commands": {"page": 2},
                    }
                }
            }
            data = process(req)
            self.assertEqual(data["row_count"], 2)
            self.assertFalse(data["needs_review"])
            cells = data["rows"][0]["cells"]
            self.assertEqual([cells[k]["source"]["page"] for k in cells], [1, 2])


if __name__ == "__main__":
    unittest.main()
