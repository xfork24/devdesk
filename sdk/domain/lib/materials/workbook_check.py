"""Compare a downloaded workbook with what was signed, cell by cell.

A signed file may be stated as {"$workbook": {"sheets": [{"name", "columns",
"rows", "start"?}]}}. The writer's own declaration only shows that the platform
wrote what the service asked for; it cannot show that this was right."""

import datetime
import json

from inputs import digest, require, workbook
from openpyxl.utils.cell import coordinate_to_tuple


def verify_headers(data, name, headers):
    """Compare downloaded cells against the original area declarations."""
    book = workbook(data, name)
    try:
        for entry in headers:
            sheet = entry["sheet"]
            require(sheet in book.sheetnames, "下载文件缺少约定工作表", sheet)
            row, col = coordinate_to_tuple(entry["start"])
            cells = [book[sheet].cell(row, col + i) for i in range(entry["width"])]
            require(all(cell.data_type == "s" for cell in cells), "表头必须为文本", sheet)
            raw = json.dumps(
                [cell.value for cell in cells], ensure_ascii=False, separators=(",", ":")
            )
            require(
                digest(raw.encode()) == entry["sha256"],
                "下载文件与声明的表头或列顺序不同",
                sheet,
            )
        return sum(entry["width"] for entry in headers)
    finally:
        book.close()


def workbook_rows(data, name):
    """How many rows, the header included, each sheet of a downloaded workbook has."""
    book = workbook(data, name)
    try:
        return {title: book[title].max_row for title in book.sheetnames}
    finally:
        book.close()


def _read(cell):
    """The value as it can be signed. A formula is never a value."""
    if cell.data_type == "f":
        return {"formula": str(cell.value)}
    if isinstance(cell.value, (datetime.date, datetime.time)):
        return {"date": cell.value.isoformat()}
    return cell.value


def _kind(value):
    if isinstance(value, bool):
        return "布尔"
    if isinstance(value, (int, float)):
        return "数值"
    if isinstance(value, str):
        return "文本"
    if value is None:
        return "空"
    return "日期" if "date" in value else "公式"


def _signed(value):
    """An empty text cell is stored as an empty cell."""
    if isinstance(value, dict) and set(value) == {"date"}:
        moment = datetime.datetime.fromisoformat(value["date"])
        return {"date": moment.isoformat()}
    return None if value == "" else value


def _shown(value):
    return f"{_kind(value)} {json.dumps(value, ensure_ascii=False)[:120]}"


def verify_signed(data, name, signed, *, reveal=True):
    """Header, order, row count, values and types of each signed sheet. Every
    wrong cell is named at once, so one correction can cover them all; only a
    public case shows the values."""
    sheets = signed.get("sheets") if isinstance(signed, dict) else None
    require(isinstance(sheets, list) and sheets, "签署的工作簿须列出 sheets")
    book = workbook(data, name)
    checked = 0
    wrong = []
    try:
        for spec in sheets:
            title, columns = spec["name"], spec["columns"]
            require(title in book.sheetnames, "下载的工作簿缺少已签工作表", title)
            sheet = book[title]
            top, left = coordinate_to_tuple(spec.get("start", "A1"))
            width = len(columns)

            def line(number, count=width):
                return [_read(sheet.cell(number, left + i)) for i in range(count)]

            header = line(top)
            require(
                header == columns,
                "下载的工作簿表头或列顺序与签署不同"
                + (f"：签署 {columns}，实际 {header}" if reveal else ""),
                title,
            )
            require(
                line(top, width + 1)[-1] is None, "下载的工作簿多出未签署的列", title
            )
            for index, row in enumerate(spec["rows"]):
                require(len(row) == width, "签署的行与列数不一致", title)
                for offset, (value, actual) in enumerate(
                    zip(row, line(top + 1 + index), strict=True)
                ):
                    want = _signed(value)
                    place = sheet.cell(top + 1 + index, left + offset).coordinate
                    if _kind(want) != _kind(actual) or want != actual:
                        values = f" 签署 {_shown(want)}，实际 {_shown(actual)}" if reveal else ""
                        wrong.append((f"{title}!{place}", values))
                    checked += 1
            after = range(top + 1 + len(spec["rows"]), sheet.max_row + 1)
            extra = sum(any(v is not None for v in line(number)) for number in after)
            require(
                not extra,
                f"下载的工作簿比签署多 {extra} 行，签署 {len(spec['rows'])} 行",
                title,
            )
            checked += width
        if wrong:
            listed = "；".join(place + text for place, text in wrong[:50])
            require(False, f"下载的工作簿有 {len(wrong)} 格与签署不同：{listed}", wrong[0][0])
        return checked
    finally:
        book.close()


def follows_table(data, name, rows, labels):
    """Whether the delivered sheet repeats the signed result table under the
    column names the service shows for it. None when no sheet carries them.
    This informs the reviewer; only a signed workbook decides."""
    fields = {
        name_: field
        for field in (rows[0] if rows and isinstance(rows[0], dict) else {})
        for name_ in (field, labels.get(field))
        if name_
    }
    book = workbook(data, name)
    try:
        for sheet in book.worksheets:
            for number in range(1, min(sheet.max_row, 50) + 1):
                found = {
                    cell.column: fields[cell.value]
                    for cell in sheet[number]
                    if isinstance(cell.value, str) and cell.value in fields
                }
                if len(found) < 2 and len(found) < len(set(fields.values())):
                    continue
                delivered = [
                    {field: _read(sheet.cell(line, column)) for column, field in found.items()}
                    for line in range(number + 1, sheet.max_row + 1)
                ]
                while delivered and not any(
                    v is not None for v in delivered[-1].values()
                ):
                    delivered.pop()
                signed = [
                    {field: _signed(row.get(field)) for field in found.values()}
                    for row in rows
                ]
                return {"columns": sorted(found.values()), "same": delivered == signed}
        return None
    finally:
        book.close()
