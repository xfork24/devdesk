"""Independent report audit. Never use the producer's grouping or calculation code."""

import datetime as dt
import json
import os
import sys
from collections import defaultdict
from decimal import Decimal
from fractions import Fraction

os.environ["OPENPYXL_LXML"] = "False"
sys.dont_write_bytecode = True
from inputs import Invalid, digest, get_input, require, workbook
from openpyxl.utils import column_index_from_string


def groups(material, spec, business_day):
    name, data = get_input(material)
    source = workbook(data, name)[spec["sheet"]]
    require(source.sheet_state == "visible", "输入工作表不可见", source.title)
    first = spec.get("header", 1)
    require(
        not source.sheet_format.zeroHeight and not source.row_dimensions[first].hidden,
        "输入表头或默认行已隐藏",
        f"{name}/{source.title}!A{first}",
    )
    labels = [cell.value for cell in source[first]]
    fields = [*spec["keys"], spec["date"], spec["value"]]
    if "unit_column" in spec:
        fields.append(spec["unit_column"])
    require(
        len(set(fields)) == len(fields)
        and all(labels.count(key) == 1 for key in fields),
        "表头不完整或列名冲突",
        name,
    )
    indexes = [labels.index(k) for k in fields]
    for column in indexes:
        for key, dimension in source.column_dimensions.items():
            if dimension.hidden:
                left = dimension.min or column_index_from_string(key)
                right = dimension.max or left
                require(
                    column + 1 < left or column + 1 > right,
                    "输入字段属于隐藏列",
                    f"{name}/{source.title}!{source[first][column].coordinate}",
                )
    totals = defaultdict(Fraction)
    rows = 0
    for index, row in enumerate(source.iter_rows(min_row=first + 1), first + 1):
        cells = [row[i] for i in indexes]
        if all(c.value is None for c in cells):
            continue
        location = f"{name}/{source.title}!{index}"
        if source.row_dimensions[index].hidden:
            require(spec.get("hidden") in ("skip", "include"), "隐藏行待确认", location)
            if spec["hidden"] == "skip":
                continue
        raw = [cell.value for cell in cells]
        identity = raw[: len(spec["keys"])]
        if any(
            value in spec.get("subtotal_labels", [])
            and ("subtotal_key" not in spec or spec["subtotal_key"] == key_name)
            for key_name, value in zip(spec["keys"], identity, strict=True)
        ):
            continue
        require(
            all(
                c.data_type not in ("f", "e")
                and c.value is not None
                and str(c.value).strip()
                for c in cells
            ),
            "有公式、错误或空值",
            location,
        )
        date, number, *unit = raw[len(identity) :]
        if isinstance(date, dt.datetime):
            date = date.date()
        require(str(date) == business_day, "日期不正确", location)
        require(not unit or unit == [spec["unit"]], "单位不正确", location)
        require(
            type(number) in (int, float)
            and (number >= 0 or spec.get("allow_negative")),
            "无法独立核算计量值",
            location,
        )
        key = tuple(str(v).strip() for v in identity)
        totals[key] += Fraction(str(number))
        rows += 1
    require(rows, "未找到可核对的明细", name)
    return totals, rows


def calculate(x, y, spec):
    action = spec["op"]
    if action == "divide":
        require(y != 0, "分母为零")
        value = x / y
    elif action == "multiply":
        value = x * y
    elif action == "add":
        value = x + y
    else:
        require(action == "subtract", "计算类型无效")
        value = x - y
    # Round in integer arithmetic so production Decimal rounding cannot mask a defect.
    factor = 10 ** spec["scale"]
    full, tail = divmod(abs(value.numerator) * factor, value.denominator)
    rounding = spec.get("rounding", "half_up")
    if rounding != "down" and (
        2 * tail > value.denominator
        or (2 * tail == value.denominator and (rounding == "half_up" or full % 2))
    ):
        full += 1
    return Fraction(full if value >= 0 else -full, factor)


def audit_template(template, book, definition, count):
    file, content = get_input(template)
    require(digest(content) == definition["template_sha256"], "模板版本不符", file)
    original = workbook(content, file)
    require(original.sheetnames == book.sheetnames, "模板工作表被变更", file)
    first = definition["header"] + 1
    end = first + definition.get("capacity", count)
    for sheet in original:
        current = book[sheet.title]
        require(
            sheet.sheet_state == current.sheet_state
            and sheet.print_area == current.print_area
            and sheet.merged_cells == current.merged_cells
            and sheet.freeze_panes == current.freeze_panes,
            "模板可见性、打印区域、合并或冻结设置已变化",
            sheet.title,
        )
        for row in current.iter_rows(
            max_row=max(sheet.max_row, current.max_row),
            max_col=max(sheet.max_column, current.max_column),
        ):
            for cell in row:
                is_target = sheet.title == definition["sheet"]
                if is_target and (
                    cell.coordinate == definition.get("date_cell")
                    or (
                        first <= cell.row < end
                        and cell.column <= len(definition["columns"])
                    )
                ):
                    continue
                before = sheet[cell.coordinate]
                require(
                    cell.value == before.value
                    and cell.data_type != "f"
                    and cell.number_format == before.number_format,
                    "保留区内容或格式发生变化",
                    sheet.title + "!" + cell.coordinate,
                )


def compare_expected(expected, output):
    """Compare an independently supplied workbook without revealing answer values."""
    name, reference = get_input(expected)
    wanted = workbook(reference, name)
    received = workbook(output, "report.xlsx")
    require(
        wanted.sheetnames == received.sheetnames,
        "留验工作表不一致",
        code="holdout_difference",
    )
    checked = 0
    for number, (left, right) in enumerate(zip(wanted, received, strict=True), 1):
        # Locations are structural only. Never echo an answer, formula,
        # filename or even a sheet name into the public discrepancy report.
        location = f"工作表 {number}"
        require(
            left.sheet_state == right.sheet_state
            and left.max_row == right.max_row
            and left.max_column == right.max_column
            and left.merged_cells == right.merged_cells
            and left.freeze_panes == right.freeze_panes
            and left.print_area == right.print_area,
            "留验范围或布局不一致",
            location,
            "holdout_difference",
        )
        for i in range(1, left.max_row + 1):
            require(
                left.row_dimensions[i].hidden == right.row_dimensions[i].hidden,
                "留验行可见性不同",
                location,
                "holdout_difference",
            )
        require(
            {k for k, v in left.column_dimensions.items() if v.hidden}
            == {k for k, v in right.column_dimensions.items() if v.hidden},
            "留验列可见性不同",
            location,
            "holdout_difference",
        )
        for items, actual in zip(left.rows, right.rows, strict=True):
            for a, b in zip(items, actual, strict=True):
                require(
                    a.data_type not in ("f", "e")
                    and a.data_type == b.data_type
                    and a.value == b.value
                    and (a.value is None or a.number_format == b.number_format),
                    "留验单元格、数据类型或格式不一致",
                    location + "!" + a.coordinate,
                    "holdout_difference",
                )
                if a.value is not None:
                    checked += 1
    require(checked > 0, "留验预期内容为空", code="holdout_difference")
    return {
        "verified": True,
        "expected_sha256": digest(reference),
        "actual_sha256": digest(output),
        "checked_cells": checked,
    }


def settled_pair(left, right, policy):
    """Independent exact oracle over totals. Never supplies production cell values."""
    if not policy:
        return left, right
    values = []
    for value, rule in ((left, policy["left"]), (right, policy["right"])):
        increment = Fraction(rule["increment"])
        sign = 1 if rule["mode"] == "floor" else -1
        values.append((sign * value // increment) * sign * increment)
    return tuple(values)


def verify(request):
    plan, day = request["plan"], request["day"]
    require(
        dt.date.fromisoformat(day).isoformat() == day and plan["version"] == 1,
        "日期或规则版本不支持",
    )
    fingerprint = digest(
        json.dumps(
            plan,
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=False,
            allow_nan=False,
        ).encode()
    )
    files = request["materials"]
    config = plan["output"]
    template = config.get("template_sha256")
    require(len(files) == (3 if template else 2), "原件数量不匹配")
    (a, count_a), (b, count_b) = [
        groups(f, s, day) for f, s in zip(files[:2], plan["sources"], strict=True)
    ]
    require(set(a) == set(b), "输入分组不完整")
    name, blob = get_input(request["output"])
    book = workbook(blob, name)
    report = book[config["sheet"]]
    require(report.sheet_state == "visible", "成品不可见", report.title)
    header = config["header"]
    require(
        not report.sheet_format.zeroHeight and not report.row_dimensions[header].hidden,
        "成品表头被隐藏",
        f"{report.title}!A{header}",
    )
    start = header + 1
    width = len(config["columns"])
    if template:
        audit_template(files[2], book, config, len(a))
    else:
        require(
            len(book.sheetnames) == 1
            and report.max_column == width
            and report.max_row == header + len(a)
            and not report.print_area
            and not report.merged_cells.ranges
            and report.freeze_panes == f"A{start}",
            "工作表结构、行数或打印范围不符",
            report.title,
        )
        for row in report.iter_rows(max_row=header - 1) if header > 1 else ():
            for cell in row:
                if cell.coordinate != config.get("date_cell"):
                    require(cell.value is None, "表头外有多余内容", cell.coordinate)
    require(
        not any(d.hidden for d in report.column_dimensions.values()),
        "存在隐藏列",
        report.title,
    )
    require(
        [c.value for c in report[header][:width]] == config["columns"], "成品表头不符"
    )
    if "date_cell" in config:
        date_cell = report[config["date_cell"]]
        require(
            not report.row_dimensions[date_cell.row].hidden,
            "成品日期被隐藏",
            report.title + "!" + date_cell.coordinate,
        )
        require(date_cell.value == day, "成品日期不符")
    scale = plan["compute"]["scale"]
    for index, key in enumerate(sorted(a), start):
        row = report[index][:width]
        require(
            not report.row_dimensions[index].hidden,
            "成品含隐藏数据",
            f"{report.title}!{index}",
        )
        x, y = settled_pair(a[key], b[key], plan["compute"].get("settlement"))
        expected = [*key, x, y, calculate(x, y, plan["compute"])]
        for cell, value in zip(row, expected, strict=True):
            valid = cell.data_type != "f" and (
                cell.value == value
                if isinstance(value, str)
                else type(cell.value) in (int, float)
                and Fraction(str(cell.value)) == value
            )
            require(
                valid,
                "成品值与按原始明细独立复算不符",
                report.title + "!" + cell.coordinate,
                "report_difference",
            )
        require(
            row[-1].number_format == "0" + ("." + "0" * scale if scale else ""),
            "成品精度格式不符",
            row[-1].coordinate,
        )
    if template and config.get("capacity", len(a)) > len(a):
        for row in report.iter_rows(
            min_row=start + len(a), max_row=header + config["capacity"], max_col=width
        ):
            require(
                all(c.value is None for c in row),
                "成品尾部存在额外数据",
                row[0].coordinate,
            )
    return {
        "verified": True,
        "day": day,
        "plan_digest": fingerprint,
        "row_count": len(a),
        "sha256": digest(blob),
        "inputs": [m["sha256"] for m in files],
        "included": [count_a, count_b],
        "totals": [
            str(Decimal(t.numerator) / Decimal(t.denominator))
            for t in (sum(a.values()), sum(b.values()))
        ],
    }


if __name__ == "__main__":
    try:
        print(
            json.dumps(
                {"ok": True, "result": verify(json.load(sys.stdin))}, ensure_ascii=False
            )
        )
    except Invalid as error:
        print(json.dumps({"ok": False, "error": error.details}, ensure_ascii=False))
    except Exception as error:  # noqa: BLE001 - JSON boundary must not echo uploaded content.
        print(
            json.dumps(
                {
                    "ok": False,
                    "error": {
                        "code": "report_audit_failed",
                        "message": "无法完成独立核算",
                        "location": type(error).__name__,
                    },
                },
                ensure_ascii=False,
            )
        )
