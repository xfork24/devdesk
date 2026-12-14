"""One deterministic projection shared by preview, rendering and read-back."""

import datetime as dt
import io
import json
import re
import zipfile
from decimal import ROUND_DOWN, ROUND_HALF_EVEN, ROUND_HALF_UP, Decimal
from pathlib import Path

from inputs import MAX_CELLS, Invalid, digest, require, workbook
from jsonschema import Draft202012Validator
from openpyxl import Workbook, load_workbook
from openpyxl.cell.cell import MergedCell
from openpyxl.styles import Font, PatternFill
from openpyxl.utils import column_index_from_string, get_column_letter

SCHEMA = json.loads(Path(__file__).with_name("plan.schema.json").read_text())
ROUNDING = {"half_up": ROUND_HALF_UP, "half_even": ROUND_HALF_EVEN, "down": ROUND_DOWN}


def compile_plan(plan):
    problem = next(Draft202012Validator(SCHEMA).iter_errors(plan), None)
    if problem:
        raise Invalid(
            problem.message[:512],
            "/".join(str(i) for i in problem.path),
            "invalid_plan",
        )
    integers = [
        plan["version"],
        plan["domain"]["revision"],
        plan["compute"]["scale"],
        plan["output"]["header"],
        plan["output"].get("capacity", 1),
        *(v.get("header", 1) for v in plan["sources"]),
    ]
    require(
        all(type(i) is int for i in integers),
        "版本、行号与精度必须是整数",
        code="invalid_plan",
    )
    for i, source in enumerate(plan["sources"]):
        labels = [*source["keys"], source["date"], source["value"]]
        if "unit_column" in source:
            labels.append(source["unit_column"])
        require(
            len(set(labels)) == len(labels),
            "分组键、日期、计量和单位列需互不相同",
            f"sources/{i}",
            "invalid_plan",
        )
    left, right = plan["sources"]
    require(
        len(left["keys"]) == len(right["keys"]),
        "关联键数量不同",
        "sources",
        "invalid_plan",
    )
    if plan["compute"]["op"] in ("add", "subtract"):
        require(
            left["unit"] == right["unit"],
            "不能跨单位加减",
            "compute/op",
            "invalid_plan",
        )
    output = plan["output"]
    require(
        len(output["columns"]) == len(left["keys"]) + 3,
        "输出列须为分组、左表合计、右表合计、计算值",
        "output/columns",
        "invalid_plan",
    )
    require(
        output.get("capacity", 0) * len(output["columns"]) <= MAX_CELLS,
        "预留区域过大",
        "output/capacity",
        "invalid_plan",
    )
    if "date_cell" in output:
        require(
            int(re.search(r"[0-9]+", output["date_cell"])[0]) < output["header"]
            and column_index_from_string(re.match(r"[A-Z]+", output["date_cell"])[0])
            <= len(output["columns"]),
            "日期须位于表头之前且在已声明列内",
            "output/date_cell",
            "invalid_plan",
        )
    return digest(
        json.dumps(
            plan,
            sort_keys=True,
            separators=(",", ":"),
            ensure_ascii=False,
            allow_nan=False,
        ).encode()
    )


def read_value(cell, where):
    require(
        cell.data_type not in ("f", "e"),
        "存在公式或错误值，需要独立复算后确认",
        where,
        "needs_input",
    )
    require(
        cell.value is not None and str(cell.value).strip(),
        "必需值为空",
        where,
        "needs_input",
    )
    return cell.value


def summarize(material, source, day):
    name, data = material
    wb = workbook(data, name)
    title = source["sheet"]
    place = name + " / " + title
    require(title in wb.sheetnames, "找不到工作表", place)
    ws = wb[title]
    require(ws.sheet_state == "visible", "工作表不可见", place)
    header = source.get("header", 1)
    labels = [c.value for c in ws[header]]
    columns = {}
    for label in [
        *source["keys"],
        source["value"],
        source["date"],
        source.get("unit_column"),
    ]:
        if label is None:
            continue
        require(
            labels.count(label) == 1, "表头列缺失或重名", f"{place}!{header} {label}"
        )
        columns[label] = labels.index(label) + 1
    totals = {}
    facts = {"included": 0, "excluded": 0, "excluded_rows": []}
    for r in range(header + 1, ws.max_row + 1):

        def at(label, row=r):
            cell = ws.cell(row, columns[label])
            return read_value(cell, place + "!" + cell.coordinate)

        coordinate = ws.cell(r, columns[source["value"]]).coordinate
        where = place + "!" + coordinate
        if all(ws.cell(r, k).value is None for k in columns.values()):
            continue
        hidden = ws.row_dimensions[r].hidden
        policy = source.get("hidden", "reject")
        require(
            not hidden or policy != "reject",
            "发现隐藏行，需指定处理口径",
            where,
            "needs_input",
        )
        subtotal = any(
            ws.cell(r, columns[label]).value in source.get("subtotal_labels", [])
            for label in source["keys"]
        )
        if (hidden and policy == "skip") or subtotal:
            facts["excluded"] += 1
            if len(facts["excluded_rows"]) < 50:
                facts["excluded_rows"].append(
                    {"row": r, "reason": "subtotal" if subtotal else "hidden"}
                )
            continue
        raw = at(source["date"])
        parsed = raw.date().isoformat() if isinstance(raw, dt.datetime) else str(raw)
        require(
            parsed == day,
            "业务日期与报表日不一致",
            place + "!" + ws.cell(r, columns[source["date"]]).coordinate,
            "needs_input",
        )
        if "unit_column" in source:
            require(
                at(source["unit_column"]) == source["unit"],
                "计量单位不符",
                place + "!" + ws.cell(r, columns[source["unit_column"]]).coordinate,
            )
        key = tuple(str(at(k)).strip() for k in source["keys"])
        require(all(len(k) <= 256 for k in key), "分组字段过长", where)
        value = at(source["value"])
        require(
            type(value) in (int, float) and abs(value) < 10**14,
            "计量值须为有效数字",
            where,
        )
        number = Decimal(str(value))
        require(
            number >= 0 or source.get("allow_negative", False), "未允许负值冲销", where
        )
        group = totals.setdefault(key, {"sum": Decimal(0), "cells": []})
        group["sum"] += number
        group["cells"].append(coordinate)
        facts["included"] += 1
    require(totals, "无可汇总的明细", place)
    facts["groups"] = len(totals)
    facts["total"] = str(sum(g["sum"] for g in totals.values()))
    return totals, facts


def calculate(a, b, compute, where):
    op = compute["op"]
    if op == "divide":
        require(b != 0, "分母为零，请确认业务口径", where, "needs_input")
        value = a / b
    elif op == "multiply":
        value = a * b
    elif op == "add":
        value = a + b
    else:
        value = a - b
    return value.quantize(
        Decimal(1).scaleb(-compute["scale"]),
        rounding=ROUNDING[compute.get("rounding", "half_up")],
    )


def serialize(wb):
    raw, output = io.BytesIO(), io.BytesIO()
    wb.properties.created = dt.datetime(2000, 1, 1, tzinfo=dt.timezone.utc)
    wb.save(raw)
    # openpyxl stamps modified and ZIP timestamps on every save.
    with zipfile.ZipFile(raw) as package, zipfile.ZipFile(output, "w") as final:
        for path in sorted(package.namelist()):
            content = package.read(path)
            if path == "docProps/core.xml":
                content = re.sub(
                    rb"(<dcterms:modified\b[^>]*>)[^<]*",
                    rb"\g<1>2000-01-01T00:00:00Z",
                    content,
                )
            final.writestr(
                zipfile.ZipInfo(path, (2000, 1, 1, 0, 0, 0)),
                content,
                compress_type=zipfile.ZIP_DEFLATED,
            )
    return output.getvalue()


def render(rows, day, output, template, scale):
    title, header, columns = output["sheet"], output["header"], output["columns"]
    width = len(columns)
    if template:
        wb = workbook(template[1], template[0])
        require(title in wb.sheetnames, "模板缺少输出页", title)
        ws = wb[title]
        require(
            [ws.cell(header, c).value for c in range(1, width + 1)] == columns,
            "模板表头与已确认规则不符",
            title,
        )
        for sheet in wb.worksheets:
            for row in sheet.iter_rows():
                for cell in row:
                    require(
                        cell.data_type != "f",
                        "含公式的模板需先提供受支持的复算引擎",
                        sheet.title + "!" + cell.coordinate,
                        "needs_input",
                    )
    else:
        wb = Workbook()
        ws = wb.active
        ws.title = title
        ws.freeze_panes = f"A{header + 1}"
        for i, label in enumerate(columns, 1):
            c = ws.cell(header, i, label)
            c.font = Font(name="Arial", bold=True, color="FFFFFF")
            c.fill = PatternFill("solid", fgColor="125861")
            ws.column_dimensions[get_column_letter(i)].width = max(
                17, min(42, len(label) * 2 + 5)
            )
    if "date_cell" in output:
        ws[output["date_cell"]] = day
    if template and output.get("capacity"):
        for row in ws.iter_rows(
            min_row=header + 1, max_row=header + output["capacity"], max_col=width
        ):
            for cell in row:
                require(
                    not isinstance(cell, MergedCell),
                    "数据区含合并单元格",
                    cell.coordinate,
                )
                cell.value = None
    for r, values in enumerate(rows, header + 1):
        for c, value in enumerate(values, 1):
            cell = ws.cell(r, c)
            require(
                not isinstance(cell, MergedCell) and cell.value is None,
                "模板数据区非空或含合并单元格",
                title + "!" + cell.coordinate,
            )
            cell.value = value
            if isinstance(value, str):
                cell.data_type = "s"
            if c == width:
                cell.number_format = "0" + ("." + "0" * scale if scale else "")
    data = serialize(wb)
    restored = load_workbook(io.BytesIO(data), read_only=True, data_only=False)
    dest = restored[title]
    actual = dest.iter_rows(min_row=header, max_row=header + len(rows), max_col=width)
    require([c.value for c in next(actual)] == columns, "表头回读失败", title)
    for expected, cells in zip(rows, actual, strict=True):
        for value, cell in zip(expected, cells, strict=True):
            observed = cell.value
            require(
                cell.data_type != "f"
                and (
                    observed == value
                    if isinstance(value, str)
                    else type(observed) in (float, int)
                    and Decimal(str(observed)) == value
                ),
                "回读结果不一致或超出 Excel 精度",
                title + "!" + cell.coordinate,
            )
    if "date_cell" in output:
        require(dest[output["date_cell"]].value == day, "日期回读失败", title)
    restored.close()
    return data


def execute(plan, day, materials, make_file):
    fingerprint = compile_plan(plan)
    require(
        isinstance(day, str) and dt.date.fromisoformat(day).isoformat() == day,
        "请指定 YYYY-MM-DD 格式业务日",
    )
    target = plan["output"]
    template_digest = target.get("template_sha256")
    require(
        len(materials) == (3 if template_digest else 2),
        "请按约定提供两份输入及指定模板",
    )
    template = materials[2] if template_digest else None
    if template:
        require(digest(template[1]) == template_digest, "模板版本不符", template[0])
    (a, left), (b, right) = [
        summarize(m, s, day)
        for m, s in zip(materials[:2], plan["sources"], strict=True)
    ]
    mismatch = a.keys() ^ b.keys()
    require(
        not mismatch,
        "关联键在另一张表中缺失",
        str(min(mismatch, default=())),
        "needs_input",
    )
    require(
        len(a) <= target.get("capacity", 50000)
        and (len(a) + target["header"]) * len(target["columns"]) <= MAX_CELLS,
        "汇总结果超出模板容量",
        target["sheet"],
        "needs_input",
    )
    rows, samples = [], []
    for key in sorted(a):
        x, y = a[key]["sum"], b[key]["sum"]
        number = calculate(x, y, plan["compute"], str(key))
        rows.append([*key, x, y, number])
        if len(samples) < 12:
            samples.append(
                {
                    "row": target["header"] + len(rows),
                    "values": [*key, str(x), str(y), str(number)],
                    "cells": [a[key]["cells"][:12], b[key]["cells"][:12]],
                    "counts": [len(a[key]["cells"]), len(b[key]["cells"])],
                }
            )
    result = {
        "plan_digest": fingerprint,
        "row_count": len(rows),
        "sources": [left, right],
        "day": day,
        "samples": samples,
        "partial": len(rows) > len(samples)
        or any(max(r["counts"]) > 12 for r in samples)
        or any(s["excluded"] > len(s["excluded_rows"]) for s in [left, right]),
    }
    # Receipts cross delivery and entity boundaries; never silently drop proof.
    while samples and len(json.dumps(result, ensure_ascii=False).encode()) > 10240:
        samples.pop()
        result["partial"] = True
    if make_file:
        data = render(rows, day, target, template, plan["compute"]["scale"])
        result.update(sha256=digest(data), verified=True)
        return result, data
    return result, None
