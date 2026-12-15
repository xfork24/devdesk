"""Bounded field and table extraction with stable, source-relative locations."""

import csv
import datetime as dt
import json
import re
import unicodedata
from decimal import Decimal

from documents import MAX_PAGES, integer, pdf_job
from inputs import digest, external, require, workbook
from office_documents import blocks, parts

KINDS = ("text", "integer", "number", "date")


def names(fields):
    require(isinstance(fields, list) and 1 <= len(fields) <= 64, "需提供 1–64 个字段")
    result = []
    for f in fields:
        require(
            isinstance(f, dict)
            and set(f) <= {"key", "type", "label"}
            and f.get("type", "text") in KINDS,
            "字段类型无效",
        )
        k = f.get("key")
        label = f.get("label", k)
        require(
            all(
                isinstance(v, str) and v.isprintable() and v.strip() and len(v) <= 128
                for v in (k, label)
            )
            and k not in result,
            "字段标识无效或重复",
        )
        result.append(k)
    return result


def cell(field, raw, source):
    kind = field.get("type", "text")
    value = "" if raw is None else str(raw).strip()
    out = {"raw": raw, "value": None, "type": kind, "source": source}
    if not value:
        return {**out, "issue": "missing"}
    try:
        if kind != "text":
            value = unicodedata.normalize("NFKC", value)
        if kind in ("integer", "number"):
            if not re.fullmatch(
                r"[+-]?\d{1,15}(\.\d{1,12})?" if kind == "number" else r"[+-]?\d{1,15}",
                value,
                re.ASCII,
            ):
                raise ValueError()
            original = Decimal(value)
            value = float(value) if "." in value else int(value)
            if Decimal(str(value)) != original:
                raise ValueError()
        elif kind == "date":
            value = dt.date.fromisoformat(value).isoformat()
    except ValueError:
        return {**out, "issue": "invalid_type"}
    return {**out, "value": value}


def fixed(spec, evidence):
    page = evidence["ocr"]
    layout = evidence.get("layout")
    require(
        layout
        and layout["matched"]
        and layout["image"]["frame"] == 1
        and layout["sha256"] == page["sha256"],
        "缺少同一原件的已定位版式",
    )
    fields = spec["fields"]
    keys = names(fields)
    template = {r["key"]: r for r in layout["regions"]}
    actual = {r["key"]: r for r in page["regions"]}
    require(set(keys) == set(template) == set(actual), "识别字段不匹配")
    result = {}
    for f in fields:
        k = f["key"]
        r = actual[k]
        t = template[k]
        require(
            all(abs(x - y) < 1e-9 for x, y in zip(r["rect"], t["rect"], strict=True)),
            "识别区域与版式不匹配",
            k,
        )
        source = {
            "frame": layout["image"]["frame"],
            "rect": r["rect"],
            "quad": t["quad"],
            "template": layout["template"],
            "layout_command": spec["layout_command"],
            "ocr_command": spec["ocr_command"],
            "request_id": r.get("request_id"),
        }
        out = cell(f, r["text"], source)
        for key in (
            "confidence",
            "confidence_source",
            "engine",
            "calibrated_confidence",
            "calibration_status",
            "disagreement",
        ):
            if key in r:
                out[key] = r[key]
        chosen = next(
            (c for c in r["candidates"] if c["request_id"] == r.get("request_id")), None
        )
        if chosen:
            source.update(
                {key: chosen.get(key) for key in ("provider", "model", "revision")}
            )
        reason = None
        if r.get("disagreement"):
            reason = "disagreement"
        elif chosen and chosen.get("partial"):
            reason = "partial"
        elif (
            r.get("calibration_status") == "unavailable" or r.get("confidence") is None
        ):
            reason = "missing_score"
        if reason:
            out.setdefault("issue", reason)
        result[k] = out
    return result


def read_lines(text, locator, delimiter):
    for i, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        if delimiter == "spaces":
            row = re.split(r"\s{2,}", line.strip())
        else:
            row = next(csv.reader([line], delimiter=delimiter, strict=True))
        require(len(row) <= 256, "每行最多 256 列")
        yield [s.strip() for s in row], {**locator, "line": i}, None


def word_rows(words):
    """Tesseract returns a flat string. Recover clear lines and wide gutters only."""
    rows = []
    for item in sorted(words, key=lambda w: w["box"][1] + w["box"][3] / 2):
        _, y, _, h = item["box"]
        if not rows or abs(rows[-1][0] - (y + h / 2)) > h * 0.55:
            rows.append((y + h / 2, []))
        rows[-1][1].append(item)
    text = []
    for _, line in rows:
        end = None
        parts = []
        for item in sorted(line, key=lambda w: w["box"][0]):
            x, _, width, height = item["box"]
            if end is not None:
                parts.append("  " if x - end >= height else " ")
            parts.append(item["text"])
            end = x + width
        text.append("".join(parts))
    return "\n".join(text)


def scan(page):
    require(
        len(page["regions"]) == 1 and page["regions"][0]["rect"] == [0, 0, 1, 1],
        "明细需要整页识别回执",
    )
    r = page["regions"][0]
    selected = next(
        (c for c in r["candidates"] if c["request_id"] == r.get("request_id")), {}
    )
    words = selected.get("words", [])
    text = r["text"]
    if r.get("engine") == "tesseract" and words and all(w.get("box") for w in words):
        text = word_rows(words)
    suspect = (
        r.get("calibration_status") == "unavailable"
        or r.get("disagreement")
        or not r.get("text")
        or any(c.get("partial") for c in r["candidates"])
    )
    return (
        text,
        {
            k: r.get(k)
            for k in (
                "confidence",
                "confidence_source",
                "calibrated_confidence",
                "engine",
                "request_id",
                "rect",
            )
        },
        suspect,
    )


def rows_from(material, spec, evidence, issues, route):
    name, data = material
    suffix = name.split(".")[-1].lower()
    require("sheet" not in spec or suffix == "xlsx", "工作表参数仅适用于 XLSX")
    require(
        not ({"page", "limit", "scans"} & spec.keys()) or suffix == "pdf",
        "分页及扫描回执仅适用于 PDF",
    )
    require(
        "ocr_command" not in spec
        or suffix not in {"pdf", "xlsx", "docx", "csv", "md", "txt"},
        "此格式不可使用整图回执",
    )
    delimiter = spec.get("delimiter", "spaces")
    require(delimiter in ("spaces", ",", "\t", "|", ";"), "不支持的列分隔符")
    if suffix == "xlsx":
        book = workbook(data, name)
        try:
            title = spec.get("sheet", book.sheetnames[0])
            require(title in book.sheetnames, "工作表不存在")
            ws = book[title]
            require(
                ws.sheet_state == "visible"
                and not ws.sheet_format.zeroHeight
                and not any(c.hidden for c in ws.column_dimensions.values()),
                "工作表或列被隐藏",
            )
            if ws.merged_cells.ranges:
                issues.append({"reason": "merged_cells", "sheet": title})
            for line in ws.iter_rows():
                if all(c.value is None for c in line):
                    continue
                where = {"sheet": title, "row": line[0].row}
                if ws.row_dimensions[line[0].row].hidden or any(
                    c.data_type in ("f", "e") for c in line
                ):
                    issues.append({**where, "reason": "hidden_or_formula"})
                    continue
                yield (
                    [
                        c.value.date().isoformat()
                        if isinstance(c.value, dt.datetime)
                        else str(c.value)
                        if isinstance(c.value, (dt.date, dt.time))
                        else c.value
                        for c in line
                    ],
                    where,
                    [c.coordinate for c in line],
                )
        finally:
            book.close()
    elif suffix == "docx":
        for item in blocks(parts([material])):
            loc = {"part": item["part"], "node": item["node"]}
            if item["type"] == "p":
                yield from read_lines(item["text"], loc, delimiter)
            else:
                for i, row in enumerate(item["rows"], 1):
                    if any(
                        c["span"] != 1 or c["vertical_merge"] is not None for c in row
                    ):
                        issues.append({**loc, "row": i, "reason": "merged_cells"})
                    yield [c["text"] for c in row], {**loc, "row": i}, None
    elif suffix == "pdf":
        pages, _ = pdf_job(
            "pdf_read",
            [material],
            {"page": spec.get("page", 1), "limit": spec.get("limit", MAX_PAGES)},
        )
        route.update(
            page_count=pages["page_count"], next_page=pages["next_page"], pages=[]
        )
        supplied = set(evidence.get("scans", {}))
        for p in pages["pages"]:
            i = p["page"]
            src = {"page": i}
            if str(i) in supplied:
                supplied.remove(str(i))
                src_scan = evidence["scans"][str(i)]
                text, details, suspect = scan(src_scan["ocr"])
                src.update(
                    **details,
                    render_sha256=src_scan["render"]["sha256"],
                    to_oriented_pixels=src_scan["render"]["to_oriented_pixels"],
                    **src_scan["commands"],
                )
                mode = "ocr"
                if p["text"].strip():
                    issues.append({**src, "reason": "text_layer_overridden"})
                if suspect or details["confidence"] is None:
                    issues.append({"page": i, "reason": "uncertain_scan"})
            elif p["text"].strip():
                mode = "text"
                text = p["text"]
                if p["partial"]:
                    # pdf_read is a bounded preview. Fetch the complete native
                    # page independently so rows beyond the preview survive.
                    full = external(
                        ["pdftotext", "-f", str(i), "-l", str(i), "-layout", "-", "-"],
                        data,
                    )
                    require(
                        len(full) <= 4 * 1024 * 1024, "PDF 单页文字过大，请拆分原件"
                    )
                    text = full.decode().strip()
                    require(text.startswith(p["text"]), "PDF 文本层与预览不一致")
            else:
                mode = "needs_ocr"
                text = ""
                issues.append({**src, "reason": "needs_ocr"})
            route["pages"].append({"page": i, "mode": mode})
            yield from read_lines(text, src, delimiter)
        require(not supplied, "提供的扫描页超出所选页码")
    elif suffix in ("txt", "csv", "md"):
        require(len(data) <= 4 * 1024 * 1024, "文本过大，请分批提取")
        yield from read_lines(
            data.decode("utf-8-sig"),
            {},
            spec.get("delimiter", "," if suffix == "csv" else delimiter),
        )
    else:
        require("ocr" in evidence, "图片表格需要整页识别")
        text, details, suspect = scan(evidence["ocr"])
        if suspect or details["confidence"] is None:
            issues.append({"reason": "uncertain_scan"})
        yield from read_lines(
            text, {**details, "ocr_command": spec["ocr_command"], "frame": 1}, delimiter
        )


def extract(material, spec, evidence):
    require(
        set(spec)
        <= {
            "fields",
            "table",
            "layout_command",
            "ocr_command",
            "scans",
            "sheet",
            "page",
            "limit",
            "offset",
            "size",
            "delimiter",
        },
        "未知提取参数",
    )
    result = {"sha256": digest(material[1]), "issues": []}
    if "layout_command" in spec:
        require("ocr" in evidence and "layout" in evidence, "需要版式和字段识别回执")
        require(
            set(spec) == {"fields", "layout_command", "ocr_command"},
            "固定字段提取参数不匹配",
        )
        result["fields"] = fixed(spec, evidence)
        result["issues"] = [
            {"key": k, "reason": f["issue"]}
            for k, f in result["fields"].items()
            if "issue" in f
        ]
        result["partial"] = False
        result["needs_review"] = bool(result["issues"])
        return result
    fields = spec.get("fields", [])
    if fields:
        names(fields)
    table = spec.get("table")
    require(fields or table, "需要字段或表格定义")
    offset = integer(spec.get("offset", 0), 0, 100000)
    size = integer(spec.get("size", 50), 1, 200)
    issues = result["issues"]
    result.update(rows=[], fields={})
    matched = 0
    labels = None
    if table:
        require(
            set(table) <= {"columns", "continue_rows"}
            and type(table.get("continue_rows", False)) is bool,
            "表格参数无效",
        )
        columns = table["columns"]
        keys = names(columns)
        header = [f.get("label", f["key"]) for f in columns]
        require(len(set(header)) == len(header), "表头重复")
    pending = None

    def append(row):
        nonlocal matched
        require(matched < 100000, "明细过多，请按页拆分")
        if any("issue" in c for c in row.values()):
            issues.append({"row": matched + 1, "reason": "invalid_row"})
        if offset <= matched < offset + size:
            result["rows"].append({"id": matched + 1, "cells": row})
        matched += 1

    for cells, loc, addresses in rows_from(material, spec, evidence, issues, result):
        require(len(issues) <= 1024, "疑点过多，请拆分材料", code="needs_input")
        values = [str(v).strip() if v is not None else "" for v in cells]
        if not any(values):
            continue

        def read(f, index, raw, where=loc, coords=addresses):
            source = {**where, "column": index + 1}
            if coords:
                source["cell"] = coords[index]
            return cell(f, raw, source)

        if table and all(s in values for s in header):
            if any(values.count(s) != 1 for s in header):
                labels = None
                issues.append({**loc, "reason": "ambiguous_header"})
                continue
            labels = [values.index(s) for s in header]
            width = len(values)
            continue
        if labels is None:
            found = False
            for f in fields:
                tag = f.get("label", f["key"])
                for j, v in enumerate(values):
                    if v == tag and j + 1 < len(values):
                        item = read(f, j + 1, cells[j + 1])
                    elif v.startswith((tag + ":", tag + "：")):
                        item = read(f, j, v[len(tag) + 1 :])
                    else:
                        continue
                    found = True
                    if f["key"] in result["fields"]:
                        issues.append(
                            {**loc, "key": f["key"], "reason": "ambiguous_field"}
                        )
                    else:
                        result["fields"][f["key"]] = item
            if table and not found and len([v for v in values if v]) >= len(header):
                issues.append({**loc, "reason": "before_header"})
            continue
        if len(values) != width:
            issues.append({**loc, "reason": "row_width"})
            continue
        row = {
            k: read(f, j, cells[j])
            for k, f, j in zip(keys, columns, labels, strict=True)
        }
        if pending is not None:
            last = next(iter(pending.values()))["source"]
            if (
                table.get("continue_rows")
                and loc.get("page")
                and loc["page"] == last.get("page", -1) + 1
                and all(
                    (pending[k].get("issue") == "missing")
                    != (row[k].get("issue") == "missing")
                    for k in keys
                )
                and pending[keys[0]].get("value") is not None
                and row[keys[0]].get("issue") == "missing"
            ):
                row = {
                    k: row[k] if pending[k].get("issue") == "missing" else pending[k]
                    for k in keys
                }
            else:
                append(pending)
        pending = row
    if pending is not None:
        append(pending)
    if table and not matched:
        issues.append({"reason": "no_rows"})
    for f in fields:
        item = result["fields"].setdefault(f["key"], cell(f, None, {}))
        if item.get("issue"):
            issues.append({"key": f["key"], "reason": item["issue"]})
    require(offset <= matched, "明细偏移超出范围")
    more = offset + len(result["rows"]) < matched
    result.update(
        row_count=matched,
        next_offset=offset + len(result["rows"]) if more else None,
        partial=bool(
            offset
            or more
            or result.get("next_page")
            or spec.get("page", 1) > 1
            or any(
                i["reason"]
                in (
                    "uncertain_scan",
                    "needs_ocr",
                    "row_width",
                    "hidden_or_formula",
                    "ambiguous_header",
                    "merged_cells",
                    "before_header",
                )
                for i in issues
            )
        ),
        needs_review=bool(issues),
    )
    require(
        len(json.dumps(result, ensure_ascii=False).encode()) < 950000,
        "提取回执过大，请减少 size 或拆分文档",
    )
    return result
