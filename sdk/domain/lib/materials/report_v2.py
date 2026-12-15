"""Named XLSX sources, independent grouping, bounded arithmetic and read-back."""

import datetime as dt
import json
from collections import defaultdict
from decimal import Decimal, localcontext
from fractions import Fraction
from pathlib import Path

import report
import verify
from calibration import checksum
from inputs import MAX_CELLS, Invalid, digest, require, workbook
from jsonschema import Draft202012Validator
from openpyxl.utils.cell import coordinate_to_tuple

SCHEMA = json.loads(Path(__file__).with_name("plan-v2.schema.json").read_text())
UNARY = ("sum", "count")


def compile_plan(plan):
    problem = next(Draft202012Validator(SCHEMA).iter_errors(plan), None)
    if problem:
        raise Invalid(
            problem.message[:512], "/".join(map(str, problem.path)), "invalid_plan"
        )

    def check(ok, message):
        require(ok, message, code="invalid_plan")

    sources = plan["sources"]
    output = plan["output"]
    width = len(output["columns"])
    keys = len(sources[0]["keys"])
    targets = {s["id"]: s for s in sources}
    check(
        len(targets) == len({s["name"].casefold() for s in sources}) == len(sources),
        "源名称和编号须唯一",
    )
    check(len(sources) + int("template_sha256" in output) <= 8, "含模板最多八份材料")
    check(width == keys + len(plan["metrics"]), "输出列须与分组和指标一一对应")
    integers = [
        plan["version"],
        plan["domain"]["revision"],
        output["header"],
        output.get("capacity", 1),
    ]
    for s in sources:
        integers.append(s.get("header", 1))
        check(len(s["keys"]) == keys, "每张表需按相同顺序给出同样数量的分组键")
        labels = [*s["keys"], s["date"], s["value"]]
        if "unit_column" in s:
            labels.append(s["unit_column"])
        check(len(set(labels)) == len(labels), "源列名不能重复")
        if "subtotal_key" in s:
            check(
                s["subtotal_key"] in s["keys"] and s.get("subtotal_labels"),
                "小计列和标记无效",
            )
    used = set()
    for m in plan["metrics"]:
        integers.append(m.get("scale", 0))
        left, right = m["source"], m.get("right")
        check((right is None) == (m["op"] in UNARY), "指标参数数量不符")
        check(
            left in targets and (right is None or right in targets),
            "指标引用未知数据源",
        )
        used.add(left)
        if right:
            used.add(right)
            if m["op"] in ("add", "subtract"):
                check(targets[left]["unit"] == targets[right]["unit"], "不能跨单位加减")
        elif m["op"] == "count":
            check(not m.get("scale"), "行数必须为整数")
    check(used == targets.keys(), "存在未使用的数据源")
    check(all(type(i) is int for i in integers), "版本、行号和精度必须是整数")
    check(output.get("capacity", 0) * width <= MAX_CELLS, "预留区域过大")
    if "date_cell" in output:
        row, col = coordinate_to_tuple(output["date_cell"])
        check(row < output["header"] and col <= width, "日期须在表头前的已声明列内")
    return checksum(plan)


def bind(materials, plan):
    specs = plan["sources"]
    sha = plan["output"].get("template_sha256")
    require(
        len(materials) == len(specs) + int(bool(sha)), "请提供全部命名数据源及指定模板"
    )
    files = {item[0]: item for item in materials}
    require(
        len(files) == len(materials) and all(s["name"] in files for s in specs),
        "文件名重复或与规则不符",
    )
    ordered = [files.pop(s["name"]) for s in specs]
    template = next(iter(files.values()), None)
    if sha:
        require(digest(template[1]) == sha, "模板版本不符")
    return ordered, template


def metric(m, groups, key):
    a = groups[m["source"]].get(key, {"sum": Decimal(0), "cells": []})
    if m["op"] == "count":
        return Decimal(len(a["cells"]))
    if m["op"] == "sum":
        return (
            a["sum"]
            if "scale" not in m
            else report.calculate(a["sum"], Decimal(0), {**m, "op": "add"}, str(key))
        )
    b = groups[m["right"]].get(key, {"sum": Decimal(0)})
    return report.calculate(a["sum"], b["sum"], {"scale": 2, **m}, str(key))


def audit(plan, files, day, rows):
    """Re-read the original rows. Recompute counts and totals with rational arithmetic."""
    sources = {}
    for spec, (name, data) in zip(plan["sources"], files, strict=True):
        book = workbook(data, name)
        try:
            ws = book[spec["sheet"]]
            header = spec.get("header", 1)
            labels = [c.value for c in ws[header]]
            indexes = [labels.index(label) for label in spec["keys"]]
            date, value = labels.index(spec["date"]), labels.index(spec["value"])
            sums = defaultdict(Fraction)
            counts = defaultdict(int)
            for r, cells in enumerate(ws.iter_rows(min_row=header + 1), header + 1):
                if spec.get("hidden") == "skip" and ws.row_dimensions[r].hidden:
                    continue
                if all(cells[i].value is None for i in [*indexes, date, value]):
                    continue
                identity = [cells[i].value for i in indexes]
                if any(
                    v in spec.get("subtotal_labels", [])
                    and spec.get("subtotal_key", k) == k
                    for v, k in zip(identity, spec["keys"], strict=True)
                ):
                    continue
                d = cells[date].value
                require(
                    str(d.date() if isinstance(d, dt.datetime) else d) == day,
                    "复算日期不一致",
                )
                key = tuple(str(v).strip() for v in identity)
                counts[key] += 1
                sums[key] += Fraction(str(cells[value].value))
            sources[spec["id"]] = (sums, counts)
        finally:
            book.close()
    keys = sorted(set().union(*(s for s, _ in sources.values())))
    require(len(keys) == len(rows), "复算分组数不符")
    for key, row in zip(keys, rows, strict=True):
        require(tuple(row[: len(key)]) == key, "复算分组不符")
        for m, actual in zip(plan["metrics"], row[len(key) :], strict=True):
            totals, counts = sources[m["source"]]
            x = totals[key]
            if m["op"] == "count":
                expected = counts[key]
            elif m["op"] == "sum":
                expected = (
                    x
                    if "scale" not in m
                    else verify.calculate(x, Fraction(0), {**m, "op": "add"})
                )
            else:
                expected = verify.calculate(
                    x, sources[m["right"]][0][key], {"scale": 2, **m}
                )
            require(Fraction(actual) == expected, "指标独立复算失败", str(key))


def execute(plan, day, materials, make_file, expected_projection=None):
    fingerprint = compile_plan(plan)
    require(
        isinstance(day, str) and dt.date.fromisoformat(day).isoformat() == day,
        "业务日期格式须为 YYYY-MM-DD",
    )
    files, template = bind(materials, plan)
    target = plan["output"]
    groups = {}
    facts = []
    for spec, item in zip(plan["sources"], files, strict=True):
        group, stats = report.summarize(item, spec, day)
        groups[spec["id"]] = group
        facts.append(
            {**stats, "id": spec["id"], "name": spec["name"], "sha256": digest(item[1])}
        )
    keys = sorted(set().union(*groups.values()))
    for stat in facts:
        missing = sorted(set(keys) - groups[stat["id"]].keys())
        require(
            not missing or plan.get("missing") == "zero",
            "数据源缺少关联键",
            f"{stat['name']} {missing[:1]}",
            "needs_input",
        )
        stat.update(missing_count=len(missing), missing_keys=missing[:3])
    require(
        len(keys) <= target.get("capacity", 50000)
        and (len(keys) + target["header"]) * len(target["columns"]) <= MAX_CELLS,
        "结果超出模板容量",
        code="needs_input",
    )
    rows = []
    samples = []
    with localcontext() as ctx:
        ctx.prec = 64
        for key in keys:
            values = [*key, *(metric(m, groups, key) for m in plan["metrics"])]
            rows.append(values)
            if len(samples) < 12:
                cells = [g.get(key, {}).get("cells", []) for g in groups.values()]
                samples.append(
                    {
                        "row": target["header"] + len(rows),
                        "values": list(map(str, values)),
                        "cells": [a[:12] for a in cells],
                        "counts": list(map(len, cells)),
                    }
                )
    result = {
        "plan_digest": fingerprint,
        "day": day,
        "sources": facts,
        "row_count": len(rows),
        "samples": samples,
        "projection_digest": checksum(
            [
                fingerprint,
                day,
                [s["sha256"] for s in facts],
                [list(map(str, row)) for row in rows],
            ]
        ),
        "partial": len(rows) > len(samples)
        or any(max(r["counts"]) > 12 for r in samples)
        or any(
            s["excluded"] > len(s["excluded_rows"]) or s["missing_count"] > 3
            for s in facts
        ),
    }
    # Keep the workflow receipt bounded even for wide keys or many exclusions.
    for items in [
        samples,
        *(s[k] for s in facts for k in ("missing_keys", "excluded_rows")),
    ]:
        while items and len(json.dumps(result, ensure_ascii=False).encode()) > 10240:
            items.pop()
            result["partial"] = True
    require(
        len(json.dumps(result, ensure_ascii=False).encode()) <= 12288,
        "分组摘要超过交付限额",
    )
    if expected_projection is not None:
        require(
            make_file and result["projection_digest"] == expected_projection,
            "规则、模板、业务日或原件已变更，请重新试算",
            code="needs_input",
        )
    if not make_file:
        return result, None
    audit(plan, files, day, rows)
    last = plan["metrics"][-1]
    scale = last.get("scale", 0 if last["op"] == "count" else 2)
    if last["op"] == "sum" and "scale" not in last:
        scale = max(0, max(-row[-1].as_tuple().exponent for row in rows))
        require(scale <= 15, "合计超过 Excel 显示精度，请指定精度")
    data = report.render(rows, day, target, template, scale)
    result.update(verified=True, sha256=digest(data))
    return result, data
