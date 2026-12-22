"""Bounded, domain-neutral image transcription and workbook generation."""

import datetime
import io
import math
import re
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from inputs import digest, require
from inputs import workbook as open_input_workbook
from limits import RECOGNIZE
from openpyxl import Workbook, load_workbook
from openpyxl.styles.numbers import is_date_format
from openpyxl.utils import get_column_letter
from recognition import transcribe


def location(rect):
    require(
        isinstance(rect, list)
        and len(rect) == 4
        and all(type(v) in (float, int) and math.isfinite(v) for v in rect),
        "识别区域需要四个有限坐标",
    )
    x, y, width, height = rect
    require(
        x >= 0
        and y >= 0
        and width > 0
        and height > 0
        and x + width <= 1
        and y + height <= 1,
        "识别区域须在图片范围内",
    )
    return rect


def recognize(images, regions, form_frame=None, batch=None):
    """Check the whole region list, then read the part this call is given."""
    if form_frame is not None:
        location(form_frame)
    if regions is None:
        regions = [{"key": "image", "rect": [0, 0, 1, 1]}]
    require(
        isinstance(regions, list) and len(regions) >= 1,
        "每张图片需指定至少一个区域",
    )
    names = set()
    for region in regions:
        require(
            isinstance(region, dict) and set(region) == {"key", "rect"},
            "识别区域字段无效",
        )
        key = region["key"]
        require(
            isinstance(key, str)
            and 1 <= len(key) <= 48
            and bool(key.strip())
            and key.isprintable()
            and key not in names,
            "识别区域标识无效或重复",
        )
        names.add(key)
        location(region["rect"])
    if batch is not None:
        first = batch["first_region"]
        regions = regions[first : first + batch["regions"]]
    require(
        1 <= len(images) <= RECOGNIZE["images_per_call"]
        and 1 <= len(regions) <= RECOGNIZE["regions_per_call"],
        "单次引擎调用的图片或区域过多，应由平台分批",
    )
    return transcribe(images, regions, form_frame=form_frame, batch=batch)


def read_workbook(name, data, selection):
    require(
        isinstance(selection, dict)
        and set(selection) <= {"sheet", "first_row", "first_column", "rows", "columns"},
        "工作簿读取范围无效",
    )
    sheet = selection.get("sheet")
    require(sheet is None or isinstance(sheet, str), "需要有效的工作表名称")
    row = selection.get("first_row", 1)
    column = selection.get("first_column", 1)
    height = selection.get("rows", 20)
    width = selection.get("columns", 24)
    require(
        type(row) is int
        and 1 <= row <= 50512
        and type(column) is int
        and 1 <= column <= 256
        and type(height) is int
        and 1 <= height <= 200
        and type(width) is int
        and 1 <= width <= 64
        and height * width <= 4096,
        "读取范围超过限制，请分页读取工作表",
    )
    book = open_input_workbook(data, name)
    try:
        names = [ws.title for ws in book.worksheets]
        selected = names[0] if sheet is None else sheet
        require(selected in names, "工作表不存在", name)
        ws = book[selected]
        last_row = min(ws.max_row, row + height - 1)
        last_column = min(ws.max_column, column + width - 1)
        rows = []
        if row <= last_row and column <= last_column:
            rows = [
                [read_cell(cell) for cell in cells]
                for cells in ws.iter_rows(
                    min_row=row, max_row=last_row, min_col=column, max_col=last_column
                )
            ]
        return {
            "name": name,
            "sha256": digest(data),
            "sheets": names,
            "sheet": selected,
            "first_row": row,
            "first_column": column,
            "used_rows": ws.max_row,
            "used_columns": ws.max_column,
            "rows": rows,
        }
    finally:
        book.close()


def read_cell(cell):
    value = cell.value
    kind = cell.data_type
    if value is None:
        return None
    if isinstance(value, (datetime.date, datetime.time)):
        value = value.isoformat()
    elif isinstance(value, datetime.timedelta):
        return {"type": "duration_seconds", "value": value.total_seconds()}
    elif kind == "f" and not isinstance(value, str):
        value = getattr(value, "text", None)
    return {"type": kind, "value": value}


def workbook(spec):
    require(isinstance(spec, dict) and set(spec) == {"sheets"}, "工作簿需要工作表定义")
    sheets = spec["sheets"]
    require(
        isinstance(sheets, list) and len(sheets) >= 1, "工作簿至少需要一张工作表"
    )
    book = Workbook()
    book.remove(book.active)
    expected = {}
    formats_by_sheet = {}
    total = 0
    for sheet in sheets:
        require(
            isinstance(sheet, dict)
            and {"name", "columns", "rows"} <= set(sheet)
            and set(sheet) <= {"name", "columns", "rows", "number_formats"},
            "工作表字段无效",
        )
        name = sheet["name"]
        require(
            isinstance(name, str)
            and 1 <= len(name) <= 31
            and not re.search(r"[\[\]:*?/\\\x00-\x1f]", name)
            and name.casefold() not in {key.casefold() for key in expected},
            "工作表名称无效或重复",
        )
        columns, rows = sheet["columns"], sheet["rows"]
        require(
            isinstance(columns, list)
            and 1 <= len(columns) <= 64
            and all(isinstance(col, str) and 1 <= len(col) <= 160 for col in columns)
            and len(set(columns)) == len(columns),
            "列名无效或重复",
        )
        require(isinstance(rows, list) and len(rows) <= 5000, "工作表行数超限")
        formats = sheet.get("number_formats", [None] * len(columns))
        require(
            isinstance(formats, list)
            and len(formats) == len(columns)
            and all(
                fmt is None
                or (
                    isinstance(fmt, str)
                    and 1 <= len(fmt) <= 128
                    and not any(ord(char) < 32 for char in fmt)
                    and not is_date_format(fmt)
                )
                for fmt in formats
            ),
            "数值格式必须逐列对应，且保持数值类型",
        )
        total += (len(rows) + 1) * len(columns)
        require(total <= 50000, "工作簿单元格数量超限")
        out = book.create_sheet(name)
        for row_idx, row in enumerate([columns, *rows], start=1):
            require(isinstance(row, list) and len(row) == len(columns), "行列数不一致")
            if all(value is None or value == "" for value in row):
                out.cell(row_idx, 1, "").data_type = "s"
                continue
            for col_idx, value in enumerate(row, start=1):
                if isinstance(value, str):
                    require(
                        len(value) <= 2048
                        and not re.search(r"[\x00-\x08\x0b-\x0c\x0e-\x1f]", value),
                        "文本单元格无效",
                    )
                elif type(value) in (int, float):
                    require(
                        math.isfinite(value) and abs(value) <= 10**15,
                        "数值单元格超出范围",
                    )
                else:
                    require(value is None or type(value) is bool, "不支持的单元格类型")
                cell = out.cell(row_idx, col_idx, None if value == "" else value)
                if isinstance(value, str) and value:
                    cell.data_type = "s"
                if row_idx > 1 and type(value) in (int, float) and formats[col_idx - 1]:
                    cell.number_format = formats[col_idx - 1]
        out.freeze_panes = "A2"
        out.auto_filter.ref = out.dimensions
        for index, col in enumerate(columns, start=1):
            out.column_dimensions[get_column_letter(index)].width = max(
                15, min(38, len(col) + 4)
            )
        expected[name] = [columns, *[[None if v == "" else v for v in r] for r in rows]]
        formats_by_sheet[name] = formats
    content = workbook_bytes(book)
    verified = load_workbook(io.BytesIO(content), read_only=True, data_only=False)
    try:
        require(
            verified.sheetnames == list(expected)
            and all(
                [list(row) for row in verified[name].values] == rows
                for name, rows in expected.items()
            ),
            "工作簿回读校验失败",
        )
        for name, formats in formats_by_sheet.items():
            if any(formats):
                for row in verified[name].iter_rows(min_row=2):
                    require(
                        all(
                            fmt is None
                            or type(cell.value) not in (int, float)
                            or cell.number_format == fmt
                            for cell, fmt in zip(row, formats, strict=True)
                        ),
                        "工作簿数值格式回读校验失败",
                    )
    finally:
        verified.close()
    return {
        "sha256": digest(content),
        "sheets": [
            {"name": name, "rows": len(rows) - 1} for name, rows in expected.items()
        ],
        "verified": True,
    }, content


def workbook_bytes(book):
    # Stable archive bytes ensure an interrupted sealing call can be repeated
    # with the same material identity.
    timestamp = datetime.datetime(1980, 1, 1, tzinfo=datetime.UTC)
    book.properties.created = timestamp
    buffer = io.BytesIO()
    book.save(buffer)
    output = io.BytesIO()
    with ZipFile(buffer) as source, ZipFile(output, "w") as target:
        for name in source.namelist():
            content = source.read(name)
            if name == "docProps/core.xml":
                content = re.sub(
                    rb"(<dcterms:modified[^>]*>)[^<]+",
                    rb"\g<1>1980-01-01T00:00:00Z",
                    content,
                )
            target.writestr(ZipInfo(name), content, compress_type=ZIP_DEFLATED)
    return output.getvalue()
