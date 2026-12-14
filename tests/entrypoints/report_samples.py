"""Independent arithmetic fixtures and verifier false-positive regression tests."""

import base64
import io
import json
import shutil
import subprocess
import tempfile
import unittest
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path

from openpyxl import load_workbook
from PIL import Image
from report_materials import ROOT, Invalid, material, process
from verify import compare_expected, verify

MODULE = spec_from_file_location(
    "sample_generator", ROOT / "scripts/dev/report_samples.py"
)
generator = module_from_spec(MODULE)
MODULE.loader.exec_module(generator)


class Samples(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.root = Path(cls.folder.name)
        cls.inventory = generator.prepare(cls.root)

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def load(self, group):
        path = self.root / group
        spec = json.loads((path / "expected.json").read_text())
        plan = json.loads(
            (ROOT / "tests/fixtures/domain-models/report-plan.json").read_text()
        )
        files = [
            material(m["name"], (path / m["name"]).read_bytes()) for m in spec["inputs"]
        ]
        self.assertEqual(
            [m["sha256"] for m in spec["inputs"]], [m["sha256"] for m in files]
        )
        return {
            "operation": "render",
            "plan": plan,
            "materials": files,
            "day": spec["day"],
        }, spec["expected"]

    def render(self, req):
        result = process(req)
        req["output"] = material(
            "download.xlsx", base64.b64decode(result["output_base64"])
        )
        return verify(req)

    def test_samples_and_oracle(self):
        self.assertEqual(generator.prepare(self.root), self.inventory)
        self.assertEqual(len(self.inventory), 6)
        for group in self.inventory:
            req, spec = self.load(group)
            with self.subTest(group=group):
                if spec["status"] == "blocked":
                    with self.assertRaises(Invalid):
                        process(req)
                    continue
                audit = self.render(req)
                self.assertEqual(audit["totals"], list(map(str, spec["totals"])))
                self.assertEqual(audit["row_count"], len(spec["rows"]))
                output = base64.b64decode(req["output"]["content_base64"])
                rendered = load_workbook(io.BytesIO(output))
                values = list(rendered["日报"].values)
                expected = load_workbook(self.root / group / spec["workbook"]["name"])
                self.assertEqual(values, list(expected["日报"].values))
                self.assertEqual([list(r) for r in values[2:]], spec["rows"])

    def test_holdout_comparison(self):
        req, spec = self.load("holdout")
        self.render(req)
        data = base64.b64decode(req["output"]["content_base64"])
        answer = (self.root / "holdout" / spec["workbook"]["name"]).read_bytes()
        evidence = compare_expected(material("answer.xlsx", answer), data)
        self.assertEqual(evidence["checked_cells"], 21)
        self.assertTrue(evidence["verified"])
        for change in ["value", "format", "hidden", "formula", "extra"]:
            book = load_workbook(io.BytesIO(answer))
            sheet = book.active
            if change == "value":
                sheet["E3"] = 8765432
            if change == "format":
                sheet["E3"].number_format = "0.000"
            if change == "hidden":
                sheet.row_dimensions[2].hidden = True
            if change == "formula":
                sheet["E3"] = "=8765432"
            if change == "extra":
                book.create_sheet("secret")
            out = io.BytesIO()
            book.save(out)
            with self.subTest(change=change), self.assertRaises(Invalid) as error:
                compare_expected(material("secret.xlsx", out.getvalue()), data)
            self.assertEqual(error.exception.details["code"], "holdout_difference")
            self.assertNotIn("8765432", str(error.exception.details))
            self.assertNotIn("secret", str(error.exception.details))

    def test_independent_errors(self):
        req, _ = self.load("public")
        self.render(req)
        data = base64.b64decode(req["output"]["content_base64"])
        for edit in [
            {"C3": 60, "D3": 24},
            {"E3": "=C3/D3"},
            {"E4": 0},
            {"A1": "2026-12-01"},
            {},
        ]:
            book = load_workbook(io.BytesIO(data))
            for key, value in edit.items():
                book.active[key] = value
            if not edit:
                book.active.print_area = "A1:C2"
            out = io.BytesIO()
            book.save(out)
            req["output"] = material("changed.xlsx", out.getvalue())
            with self.subTest(edit=edit), self.assertRaises(Invalid):
                verify(req)

    def test_pinned_blank_template(self):
        req, _ = self.load("pilot")
        template = material(
            "空模板.xlsx", (self.root / "public/空模板.xlsx").read_bytes()
        )
        req["plan"]["output"].update(capacity=12, template_sha256=template["sha256"])
        req["materials"].append(template)
        self.assertTrue(self.render(req)["verified"])

    @unittest.skipUnless(shutil.which("tesseract"), "Tesseract is optional")
    def test_screenshot(self):
        png = (self.root / "public/口径示例.png").read_bytes()
        result = process(
            {"operation": "inspect", "materials": [material("example.png", png)]}
        )["materials"][0]
        self.assertTrue(result["needs_review"])
        self.assertTrue(any("2.50" in word["text"] for word in result["words"]), result)

    @unittest.skipUnless(
        all(
            shutil.which(name)
            for name in ("pdfinfo", "pdftoppm", "pdftotext", "tesseract")
        ),
        "Poppler and Tesseract are optional",
    )
    def test_text_pdf_has_bounded_numbered_pages(self):
        if not (ROOT / "web/node_modules/playwright").is_dir():
            self.skipTest("text PDF fixture requires the optional browser environment")
        data = subprocess.check_output(
            [
                "node",
                "-e",
                """
const {chromium} = require('playwright');
(async () => {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    await page.setContent(Array.from({length:13}, (_,i) =>
      '<section style="break-after:page">Log page ' + (i+1) + '</section>').join(''));
    process.stdout.write(await page.pdf());
  } finally { await browser.close(); }
})();
""",
            ],
            cwd=ROOT / "web",
        )
        [pdf] = process(
            {"operation": "inspect", "materials": [material("text.pdf", data)]}
        )["materials"]
        self.assertTrue(pdf["partial"])
        self.assertEqual(pdf["page_count"], 13)
        self.assertEqual(
            [(p["page"], p["text"]) for p in pdf["pages"]],
            [(i, f"Log page {i}") for i in range(1, 13)],
        )

    @unittest.skipUnless(
        all(
            shutil.which(name)
            for name in ("pdfinfo", "pdftoppm", "pdftotext", "tesseract")
        ),
        "Poppler and Tesseract are optional",
    )
    def test_scanned_pdf(self):
        data = io.BytesIO()
        with Image.open(self.root / "public/口径示例.png") as image:
            image.save(data, format="PDF", save_all=True, append_images=[image.copy()])
        result = process(
            {
                "operation": "inspect",
                "materials": [material("sheet.pdf", data.getvalue())],
            }
        )["materials"][0]
        self.assertEqual(result["page_count"], 2)
        self.assertEqual([p["page"] for p in result["pages"]], [1, 2])
        for page in result["pages"]:
            self.assertTrue(page["needs_review"])
            self.assertTrue(any("2.50" in word["text"] for word in page["words"]), page)
            for word in page["words"]:
                self.assertLessEqual(word["confidence"], 100)
                x, y, w, h = word["box"]
                self.assertTrue(0 <= x < x + w <= page["width"])
                self.assertTrue(0 <= y < y + h <= page["height"])


if __name__ == "__main__":
    unittest.main()
