"""L1 receiving-slip fixture. No report-specific names, rules or services."""

import base64
import io
import shutil
import sys
import unittest
from pathlib import Path
from zipfile import ZipFile

from openpyxl import Workbook, load_workbook
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from inputs import Invalid, digest
from run import process


def material(name, content):
    return {
        "name": name,
        "content_base64": base64.b64encode(content).decode(),
        "sha256": digest(content),
    }


def call(operation, *materials, **opts):
    return process({"operation": operation, "materials": materials, "document": opts})


def output(result, name):
    data = base64.b64decode(result["output_base64"])
    assert result["verified"] and digest(data) == result["sha256"]
    return material(name, data)


def saved(image, fmt, **options):
    buf = io.BytesIO()
    image.save(buf, format=fmt, **options)
    return buf.getvalue()


class Receiving(unittest.TestCase):
    def test_photos(self):
        im = Image.new("RGB", (420, 200), "white")
        ImageDraw.Draw(im).rectangle([100, 45, 300, 140], fill="red")
        for fmt in ("TIFF", "PNG", "JPEG", "WEBP", "BMP"):
            with self.subTest(fmt=fmt):
                options = (
                    {"save_all": True, "append_images": [im]} if fmt == "TIFF" else {}
                )
                source = material("source." + fmt, saved(im, fmt, **options))
                info = call("image_info", source)
                self.assertEqual(info["frames"], 2 if fmt == "TIFF" else 1)
                result = call(
                    "image_transform",
                    source,
                    quad=[[0.1, 0.1], [0.9, 0.2], [0.8, 0.76], [0.15, 0.95]],
                    degrees=10,
                    long_edge=256,
                    frame=info["frames"],
                )
                photo = Image.open(
                    io.BytesIO(
                        base64.b64decode(output(result, "a.png")["content_base64"])
                    )
                )
                self.assertEqual(max(photo.size), 256)
                a, b, c, d, e, f, g, h = result["to_oriented_pixels"]
                x, y = photo.width / 2, photo.height / 2
                z = g * x + h * y + 1
                self.assertTrue(
                    100 < (a * x + b * y + c) / z < 300
                    and 45 < (d * x + e * y + f) / z < 140
                )
                self.assertGreater(photo.getpixel((round(x), round(y)))[0], 200)
        exif = Image.Exif()
        exif[274] = 6
        src = material("phone.jpg", saved(im, "JPEG", exif=exif))
        self.assertEqual(call("image_info", src)["size"], (200, 420))
        with self.assertRaises(Invalid):
            call("image_transform", src, rect=[0.3, 0.5, 0.8, 0.2])

    @unittest.skipUnless(shutil.which("pdfunite"), "Poppler not installed")
    def test_pdf(self):
        im = Image.new("RGB", (480, 150), "white")
        ImageDraw.Draw(im).text((20, 50), "Goods in 726", fill="black", font_size=38)
        src = material(
            "in.pdf", saved(im, "PDF", save_all=True, append_images=[im] * 11)
        )
        last = material("out.pdf", saved(im, "PDF"))
        merged = output(call("pdf_merge", src, last), "receipt.pdf")
        self.assertEqual(call("pdf_read", merged)["next_page"], 13)
        page = call("pdf_read", merged, page=13, ocr="empty")
        self.assertEqual(page["page_count"], 13)
        self.assertTrue(page["pages"][0]["scan"]["words"])
        self.assertIsNone(page["next_page"])
        crop = call("pdf_render", merged, page=13, resolution=480, rect=[0, 0, 0.5, 1])
        self.assertEqual(crop["output_size"][0], 240)
        with self.assertRaises(Invalid):
            call("pdf_read", merged, page=14)

    def test_docx(self):
        result = call(
            "word_write",
            blocks=["Receipt {{id}}", {"rows": [["Name", "Count"], ["Goods", "0"]]}],
        )
        data = base64.b64decode(result["output_base64"])
        split = io.BytesIO()
        with ZipFile(io.BytesIO(data)) as original, ZipFile(split, "w") as edited:
            for key in original.namelist():
                edited.writestr(
                    key,
                    original.read(key).replace(
                        b"{{id}}", b"{{i</w:t></w:r><w:r><w:t>d}}"
                    ),
                )
        template = material("goods.docx", split.getvalue())
        record = output(
            call("word_write", template, replace={"id": "B & C"}), "value.docx"
        )
        self.assertEqual(call("word_read", record, limit=1)["next_offset"], 1)
        blocks = call("word_read", record)["blocks"]
        self.assertEqual(blocks[0]["text"], "Receipt B & C")
        self.assertEqual(blocks[1]["rows"][1][1]["text"], "0")
        with self.assertRaises(Invalid):
            call("word_write", template, replace={"missing": "bad"})

    def test_sheet_columns_are_written_as_text_and_checked_against_actual_bytes(self):
        spec = {"name": "Items", "columns": ["Description", "=Code"], "rows": [["A", "001"]]}
        result = call("sheet_write", sheets=[spec])
        data = base64.b64decode(output(result, "items.xlsx")["content_base64"])
        book = load_workbook(io.BytesIO(data), data_only=False)
        sheet = book["Items"]
        self.assertEqual(list(sheet.values), [("Description", "=Code"), ("A", "001")])
        self.assertEqual(sheet["B1"].data_type, "s")
        self.assertEqual(spec["rows"], [["A", "001"]])
        for change in [{"columns": ["X"]}, {"columns": [1, "B"]}, {"columns": []},
                       {"ranges": [{"rows": [[1]]}]}]:
            with self.subTest(change=change), self.assertRaises(Invalid):
                call("sheet_write", sheets=[{**spec, **change}])

    def test_long_corrections_are_written_whole_and_repeated_short(self):
        # 33 corrected cells of the longest text a cell may hold: the echo alone was over 4 MiB.
        long = "\U00020000" * 32_767
        result = call("sheet_write", sheets=[{"name": "S", "columns": ["A"], "rows": [[long]] * 33}])
        self.assertIn("共 32767 字", result["changes"][1]["after"]["value"])
        book = load_workbook(io.BytesIO(base64.b64decode(result["output_base64"])))
        self.assertEqual({book["S"].cell(n, 1).value for n in range(2, 35)}, {long})

    def test_sheet(self):
        book = Workbook()
        sheet = book.active
        sheet.merge_cells("A1:B1")
        sheet["A1"] = "Receipt"
        sheet["D2"] = "=SUM(A2:B2)"
        sheet["A2"].number_format = "0.00"
        buf = io.BytesIO()
        book.save(buf)
        src = material("receipt.xlsx", buf.getvalue())
        items = [
            {"name": "Sheet", "start": "A2", "rows": [[0, None, "=text"], [3.5]]},
            {"name": "Arrival", "rows": [[{"date": "2026-12-15"}]]},
        ]
        result = call("sheet_write", src, sheets=items)
        out = output(result, "new.xlsx")
        first = call("sheet_read", out, range="A1:D3", limit=1)
        self.assertEqual(first["merges"], ["A1:B1"])
        second = call("sheet_read", out, row=first["next_row"])
        self.assertEqual(second["sheets"], ["Sheet", "Arrival"])
        a, b, c, d = second["rows"][0]
        self.assertEqual(
            (a["data"]["value"], a["number_format"], b["data"], c["data"]["type"]),
            (0, "0.00", None, "s"),
        )
        self.assertEqual((d["data"]["type"], d["cached"]), ("f", None))
        self.assertEqual(
            load_workbook(io.BytesIO(base64.b64decode(result["output_base64"])))[
                "Arrival"
            ]["A1"].value.day,
            15,
        )
        for address in ["B1", "D2"]:
            with self.assertRaises(Invalid):
                call(
                    "sheet_write",
                    src,
                    sheets=[{"name": "Sheet", "start": address, "rows": [[2]]}],
                )

    def test_limits(self):
        self.assertIn("docx", call("document_capabilities")["office"])
        for op, file in [
            ("word_read", "a.doc"),
            ("sheet_read", "a.xls"),
            ("image_info", "a.exe"),
            ("pdf_read", "a.pdf"),
        ]:
            with self.assertRaises(Invalid):
                call(op, material(file, b"missing"))


if __name__ == "__main__":
    unittest.main()
