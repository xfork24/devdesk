"""Produce synthetic briefing material and independent, precomputed check cases.

The generator deliberately imports no compiler or report engine. The expected
rows below were worked out separately, before the candidate is called.
"""

import argparse
import datetime
import hashlib
import io
import json
import re
import zipfile
from pathlib import Path

from openpyxl import Workbook
from openpyxl.styles import Font, PatternFill
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "target/domain-onboarding/samples"
COLUMNS = ["项目", "工区", "工程量", "工时", "工效"]
QUANTITY = ["项目", "工区", "工程量", "日期", "单位"]
HOURS = ["项目", "工区", "工时", "日期"]

# Input groups are intentionally shuffled and have different cardinalities.
CASES = {
    "public": (
        "2026-12-14",
        [("一", "A", 12), ("一", "A", 18), ("一", "小计", 30)],
        [("一", "A", 3), ("一", "A", 9)],
        [["一", "A", 30, 12, 2.50]],
        [30, 12],
    ),
    "holdout": (
        "2026-12-15",
        [
            ("二", "A", 5),
            ("一", "B", 8),
            ("一", "A", 7),
            ("一", "B", 2),
            ("二", "A", 4),
            ("一", "小计", 17),
        ],
        [
            ("二", "A", 4),
            ("一", "A", 2),
            ("一", "A", 1),
            ("一", "B", 16),
            ("二", "A", 3),
        ],
        [["一", "A", 7, 3, 2.33], ["一", "B", 10, 16, 0.63], ["二", "A", 9, 7, 1.29]],
        [26, 26],
    ),
    "pilot": (
        "2026-12-16",
        [("一", "B", 11), ("一", "A", 25), ("一", "A", 5), ("一", "总计", 41)],
        [("一", "A", 5), ("一", "B", 4), ("一", "A", 10)],
        [["一", "A", 30, 15, 2.00], ["一", "B", 11, 4, 2.75]],
        [41, 19],
    ),
}


def save(path, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        if path.read_bytes() != content:
            raise ValueError(f"{path} 已存在且不同，请选择新的输出目录保留原有样例。")
    else:
        with path.open("xb") as destination:
            destination.write(content)
    return {
        "name": path.name,
        "size": len(content),
        "sha256": hashlib.sha256(content).hexdigest(),
    }


def put(path, value):
    return save(path, (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode())


def workbook(path, title, rows, header=1):
    book = Workbook()
    book.properties.creator = "DevDesk synthetic fixtures"
    book.properties.created = datetime.datetime(
        2000, 1, 1, tzinfo=datetime.timezone.utc
    )
    sheet = book.active
    sheet.title = title
    for row in rows:
        sheet.append(row)
    for cell in sheet[header]:
        cell.font = Font(bold=True, color="FFFFFF")
        cell.fill = PatternFill("solid", fgColor="125861")
        sheet.column_dimensions[cell.column_letter].width = 18
    sheet.freeze_panes = f"A{header + 1}"
    if title == "日报":
        for r in range(header + 1, len(rows) + 1):
            sheet.cell(r, len(COLUMNS)).number_format = "0.00"
    raw = io.BytesIO()
    book.save(raw)
    out = io.BytesIO()
    with zipfile.ZipFile(raw) as zipped, zipfile.ZipFile(out, "w") as stable:
        for name in sorted(zipped.namelist()):
            data = zipped.read(name)
            if name == "docProps/core.xml":
                data = re.sub(
                    rb"(<dcterms:modified\b[^>]*>)[^<]*",
                    rb"\g<1>2000-01-01T00:00:00Z",
                    data,
                )
            stable.writestr(
                zipfile.ZipInfo(name, (2000, 1, 1, 0, 0, 0)),
                data,
                compress_type=zipfile.ZIP_DEFLATED,
            )
    return save(path, out.getvalue())


def illustration(path):
    image = Image.new("RGB", (840, 210), "white")
    draw = ImageDraw.Draw(image)
    for i, line in enumerate(
        [
            "A      12 + 18 = 30 m3",
            "B      3 + 9 = 12 h",
            "A / B      30 / 12 = 2.50 m3/h",
        ]
    ):
        draw.text(
            (24, 10 + i * 64),
            line,
            fill="#174452",
            font=ImageFont.load_default(size=36),
        )
    data = io.BytesIO()
    image.save(data, format="PNG")
    return save(path, data.getvalue())


def create_case(root, group, example, invalid=None):
    day, left, right, rows, totals = example
    inputs = [QUANTITY] + [[*row, day, "m3"] for row in left]
    hours = [HOURS] + [[*row, day] for row in right]
    if invalid == "combined":
        inputs[1][4] = "cm3"
        hours[1][3] = "2026-12-13"
        hours[2][1] = "Z"
    if invalid == "zero":
        for row in hours[1:]:
            row[2] = 0
    if invalid == "formula":
        inputs[1][2] = "=6+6"
    path = root / group
    files = [
        workbook(path / "工程量.xlsx", "工程量", inputs),
        workbook(path / "人工.xlsx", "人工", hours),
    ]
    if invalid:
        expected = {
            "status": "blocked",
            "errors": {
                "combined": ["单位不符", "日期不符", "两表键不一致"],
                "formula": ["公式未经复算"],
                "zero": ["分母为零"],
            }[invalid],
        }
    else:
        product = workbook(
            path / "预期日报.xlsx", "日报", [[day], COLUMNS, *rows], header=2
        )
        expected = {
            "status": "available",
            "sheet": "日报",
            "columns": COLUMNS,
            "scale": 2,
            "rounding": "half_up",
            "tolerance": 0,
            "rows": rows,
            "totals": totals,
            "workbook": product,
        }
    if group == "public":
        workbook(path / "空模板.xlsx", "日报", [[None], COLUMNS], header=2)
        illustration(path / "口径示例.png")
        save(
            path / "说明.txt",
            (
                "我每天收到工程量和人工两份工作簿，按项目和工区出日报。"
                "工程量单位为 m3，工时单位为 h。明细可重复，工程量里的小计和总计不再参与计算。"
                "两边各自求和后相除，工效保留两位小数，五入。成品用数值，不用公式。"
                "日期、单位、关联键异常或分母为零请退回，不能给出错误日报。\n"
            ).encode(),
        )
    return put(
        path / "expected.json",
        {
            "version": 1,
            "case": group,
            "day": day,
            "inputs": files,
            "provenance": "synthetic / fixed independent arithmetic / v1",
            "reviewed_by": None,
            "expected": expected,
        },
    )


def prepare(output):
    cases = {name: create_case(output, name, item) for name, item in CASES.items()}
    for name in ["zero", "formula", "combined"]:
        group = "exceptions/" + name
        sample = CASES["holdout" if name == "combined" else "public"]
        cases[group] = create_case(output, group, sample, name)
    put(output / "inventory.json", {"synthetic": True, "cases": cases})
    return cases


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", type=Path, default=OUTPUT)
    folder = parser.parse_args().out.resolve()
    print(f"Prepared {len(prepare(folder))} synthetic cases in {folder}")
