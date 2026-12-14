"""One deterministic projection shared by preview, rendering and read-back."""

import datetime as dt
import io
import json
import re
import zipfile
from decimal import ROUND_DOWN, ROUND_HALF_EVEN, ROUND_HALF_UP, Decimal
from fractions import Fraction
from pathlib import Path

from inputs import MAX_CELLS, Invalid, digest, require, workbook
from jsonschema import Draft202012Validator
from openpyxl import Workbook, load_workbook
from openpyxl.cell.cell import MergedCell
from openpyxl.styles import Font, PatternFill
from openpyxl.utils import column_index_from_string, get_column_letter
from verify import settled_pair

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
        if "subtotal_key" in source:
            require(
                source["subtotal_key"] in source["keys"] and source.get("subtotal_labels"),
                "小计列必须属于分组键，并指定小计标记",
                f"sources/{i}/subtotal_key",
                "invalid_plan",
            )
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
    subtotal_keys = [source["subtotal_key"]] if "subtotal_key" in source else source["keys"]
    place = name + " / " + title
    require(title in wb.sheetnames, "找不到工作表", place)
    ws = wb[title]
    require(ws.sheet_state == "visible", "工作表不可见", place)
    header = source.get("header", 1)
    # The row policy only applies to records. A header or a required field
    # cannot be skipped without changing the meaning of every record.
    require(
        not ws.row_dimensions[header].hidden and not ws.sheet_format.zeroHeight,
        "发现隐藏表头或默认隐藏行",
        f"{place}!A{header}",
        "needs_input",
    )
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
    # Excel represents B:D as a single dimension keyed by B. Looking up
    # column_dimensions["C"] both misses the range and creates a new entry.
    for dimension in ws.column_dimensions.values():
        if not dimension.hidden:
            continue
        start = dimension.min or column_index_from_string(dimension.index)
        end = dimension.max or start
        for index in columns.values():
            require(
                not start <= index <= end,
                "必需字段位于隐藏列",
                f"{place}!{get_column_letter(index)}{header}",
                "needs_input",
            )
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
            for label in subtotal_keys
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
    require(ws.sheet_state == "visible", "成品不可见", title)
    require(
        not ws.sheet_format.zeroHeight
        and not getattr(ws.row_dimensions.get(header), "hidden", False),
        "成品表头被隐藏",
        f"{title}!A{header}",
    )
    require(
        not any(dim.hidden for dim in ws.column_dimensions.values()),
        "成品存在隐藏列",
        title,
    )
    if "date_cell" in output:
        date_cell = ws[output["date_cell"]]
        require(
            not getattr(ws.row_dimensions.get(date_cell.row), "hidden", False),
            "成品日期被隐藏",
            title + "!" + date_cell.coordinate,
        )
        date_cell.value = day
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
        require(
            not getattr(ws.row_dimensions.get(r), "hidden", False),
            "成品含隐藏数据",
            f"{title}!A{r}",
        )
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


def checked_settlement(row, key, totals, policy):
    """Validate the signed worker's values by interval and divisibility, never replace them."""
    require(
        isinstance(row, dict)
        and set(row) == {"key", "left", "right"}
        and row["key"] == list(key),
        "结算结果缺少分组或顺序不符",
        str(key),
        "invalid_settlement",
    )
    values = []
    for field, total in zip(("left", "right"), totals, strict=True):
        rule = policy[field]
        step = Decimal(rule["increment"])
        raw = row[field]
        require(
            isinstance(raw, str)
            and re.fullmatch(r"-?(?:0|[1-9]\d{0,20})(?:\.[05])?", raw, re.ASCII),
            "结算结果须为十进制整单位或半单位字符串",
            str(key),
            "invalid_settlement",
        )
        value = Decimal(raw)
        distance = total - value if rule["mode"] == "floor" else value - total
        require(
            value % step == 0 and 0 <= distance < step,
            "结算值不满足已确认的取整方向和步长",
            str(key),
            "invalid_settlement",
        )
        values.append(value)
    return values


def execute(plan, day, materials, make_file):
    raw, settled = False, None
    if isinstance(plan, dict) and "spec" in plan:
        raw = not make_file and set(plan) == {"spec", "raw"} and plan["raw"] is True
        require(
            raw or (make_file and set(plan) == {"spec", "settled"}),
            "包内结算请求格式错误",
            code="invalid_settlement",
        )
        settled, plan = plan.get("settled"), plan["spec"]
        require(
            isinstance(plan, dict)
            and isinstance(plan.get("compute"), dict)
            and "settlement" in plan["compute"],
            "需要已确认的结算口径",
            code="invalid_settlement",
        )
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
    policy = plan["compute"].get("settlement")
    if raw:
        # This is a complete internal delivery, independent of the sampled preview.
        payload = {
            "raw_groups": [
                {
                    "key": list(key),
                    "left": format(a[key]["sum"], "f"),
                    "right": format(b[key]["sum"], "f"),
                }
                for key in sorted(a)
            ]
        }
        require(
            len(json.dumps(payload, ensure_ascii=False).encode()) <= 16384,
            "分组结算数据超过单次交付 16 KiB 限额，请调整业务批次",
            code="needs_input",
        )
        return payload, None
    if make_file and policy:
        require(
            isinstance(settled, list) and len(settled) == len(a),
            "需由领域包完成全部分组的结算才能出表",
            code="invalid_settlement",
        )
    rows, samples = [], []
    for key in sorted(a):
        x, y = a[key]["sum"], b[key]["sum"]
        if policy:
            if make_file:
                x, y = checked_settlement(settled[len(rows)], key, (x, y), policy)
            else:
                x, y = (
                    Decimal(n.numerator) / n.denominator
                    for n in settled_pair(Fraction(x), Fraction(y), policy)
                )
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
