"""Read OOXML parts and edit a fresh copy. Original sealed bytes never change."""

import datetime
import io
import math
import posixpath
import re
from xml.dom import Node
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

from defusedxml import ElementTree, minidom
from documents import integer
from inputs import (
    MAX_CELLS,
    MAX_COLUMNS,
    MAX_ROWS,
    check_archive,
    digest,
    require,
    workbook,
)
from office import read_cell, workbook_bytes
from openpyxl import Workbook, load_workbook
from openpyxl.cell.cell import MergedCell
from openpyxl.utils.cell import coordinate_to_tuple, range_boundaries

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
MAIN = "word/document.xml"
ECHO = 200


def text(value):
    require(
        isinstance(value, str)
        and len(value) <= 32767
        and not re.search(r"[\x00-\x08\x0b-\x0c\x0e-\x1f]", value),
        "文本内容无效或过长",
    )
    return value


def parts(materials):
    if not materials:
        return {
            "[Content_Types].xml": b'<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
            "_rels/.rels": f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>'.encode(),
            MAIN: f'<w:document xmlns:w="{W}"><w:body/></w:document>'.encode(),
        }
    name, data = materials[0]
    require(name.lower().endswith(".docx"), "仅支持 DOCX")
    check_archive(data, name)
    with ZipFile(io.BytesIO(data)) as z:
        require(
            MAIN in z.namelist()
            and "[Content_Types].xml" in z.namelist()
            and b"wordprocessingml.document.main+xml" in z.read("[Content_Types].xml"),
            "无效的 DOCX 文档",
        )
        return {key: z.read(key) for key in z.namelist()}


def sections(files):
    return [
        MAIN,
        *sorted(
            key for key in files if re.fullmatch(r"word/(?:header|footer)\d*\.xml", key)
        ),
    ]


def children(node, tag):
    return [n for n in node.childNodes if n.namespaceURI == W and n.localName == tag]


def tag_value(cell, tag, default):
    nodes = cell.getElementsByTagNameNS(W, tag)
    return nodes[0].getAttributeNS(W, "val") or "continue" if nodes else default


def blocks(files):
    for key in sections(files):
        links = "word/_rels/" + posixpath.basename(key) + ".rels"
        rels = (
            {
                rel.get("Id"): posixpath.normpath(
                    posixpath.join("word", rel.get("Target", ""))
                ).lstrip("/")
                for rel in ElementTree.fromstring(files[links])
            }
            if links in files
            else {}
        )
        with minidom.parseString(files[key]) as doc:
            root = (
                doc.getElementsByTagNameNS(W, "body")[0]
                if key == MAIN
                else doc.documentElement
            )
            for index, node in enumerate(root.childNodes):
                if node.namespaceURI != W or node.localName not in ("p", "tbl"):
                    continue
                item = {"part": key, "node": index, "type": node.localName}

                def content(n):
                    return "".join(
                        c.data
                        for t in n.getElementsByTagNameNS(W, "t")
                        for c in t.childNodes
                        if c.nodeType == Node.TEXT_NODE
                    )

                if node.localName == "p":
                    item["text"] = content(node)
                else:
                    item["rows"] = [
                        [
                            {
                                "text": content(c),
                                "span": int(tag_value(c, "gridSpan", "1")),
                                "vertical_merge": tag_value(c, "vMerge", None),
                            }
                            for c in children(row, "tc")
                        ]
                        for row in children(node, "tr")
                    ]
                images = []
                for pic in node.getElementsByTagNameNS(A, "blip"):
                    ref = pic.getAttributeNS(R, "embed")
                    path = rels.get(ref, "")
                    require(
                        path.startswith("word/media/") and path in files,
                        "图片关系无效",
                        key,
                    )
                    images.append(
                        {
                            "part": path,
                            "sha256": digest(files[path]),
                            "bytes": len(files[path]),
                            "relation": ref,
                        }
                    )
                if images:
                    item["images"] = images
                yield item


def fill(doc, replacements):
    # Match across runs, keeping unrelated formatting and non-text nodes.
    counts = dict.fromkeys(replacements, 0)
    for p in doc.getElementsByTagNameNS(W, "p"):
        runs = [
            node
            for t in p.getElementsByTagNameNS(W, "t")
            for node in t.childNodes
            if node.nodeType == Node.TEXT_NODE
        ]
        value = "".join(node.data for node in runs)
        matches = [
            m for m in re.finditer(r"\{\{([^{}]+)\}\}", value) if m[1] in replacements
        ]
        if not matches:
            continue
        ends = []
        offset = 0
        for node in runs:
            ends.append((offset, offset + len(node.data)))
            offset += len(node.data)
        for match in reversed(matches):
            counts[match[1]] += 1
            for run, (start, end) in zip(runs, ends, strict=True):
                if start >= match.end() or end <= match.start():
                    continue
                insert = replacements[match[1]] if start <= match.start() else ""
                run.data = (
                    run.data[: max(0, match.start() - start)]
                    + insert
                    + run.data[match.end() - start :]
                )
                run.parentNode.setAttribute("xml:space", "preserve")
    return counts


def word_write(files, opts):
    replacements = opts.get("replace", {})
    entries = opts.get("blocks", [])
    require(
        isinstance(replacements, dict)
        and len(replacements) <= 500
        and isinstance(entries, list)
        and len(entries) <= 5000
        and (entries or replacements),
        "请提供模板替换或追加内容",
    )
    for key, value in replacements.items():
        require(text(key) and "{" not in key and "}" not in key, "占位符名称无效")
        text(value)
    counts = dict.fromkeys(replacements, 0)
    for key in sections(files):
        with minidom.parseString(files[key]) as doc:
            for field, count in fill(doc, replacements).items():
                counts[field] += count
            if key == MAIN:
                body = doc.getElementsByTagNameNS(W, "body")[0]
                anchor = next(iter(children(body, "sectPr")), None)

                def add(parent, tag, anchor=anchor, body=body):
                    node = doc.createElementNS(W, "w:" + tag)
                    parent.insertBefore(node, anchor if parent is body else None)
                    return node

                def paragraph(parent, value):
                    t = add(add(add(parent, "p"), "r"), "t")
                    t.setAttribute("xml:space", "preserve")
                    t.appendChild(doc.createTextNode(text(value)))

                if entries:
                    doc.documentElement.setAttribute("xmlns:w", W)
                for item in entries:
                    if isinstance(item, str):
                        paragraph(body, item)
                    else:
                        rows = item["rows"]
                        require(
                            rows
                            and 1 <= len(rows[0]) <= MAX_COLUMNS
                            and len(rows) * len(rows[0]) <= 50000,
                            "表格尺寸无效",
                        )
                        table = add(body, "tbl")
                        grid = add(table, "tblGrid")
                        for _ in rows[0]:
                            add(grid, "gridCol")
                        for row in rows:
                            require(
                                isinstance(row, list) and len(row) == len(rows[0]),
                                "表格列数不符",
                            )
                            tr = add(table, "tr")
                            for value in row:
                                paragraph(add(tr, "tc"), value)
            files[key] = doc.toxml(encoding="utf-8")
    require(all(counts.values()), "找不到指定的模板占位符")
    buf = io.BytesIO()
    with ZipFile(buf, "w") as archive:
        for key, content in files.items():
            archive.writestr(ZipInfo(key), content, compress_type=ZIP_DEFLATED)
    out = buf.getvalue()
    checked = parts([("check.docx", out)])
    total = sum(1 for _ in blocks(checked))
    require(total >= len(entries), "文档回读缺少内容")
    return {"replacements": counts, "block_count": total}, out


def word_job(materials, opts, write):
    files = parts(materials)
    if write:
        return word_write(files, opts)
    start = integer(opts.get("offset", 0), 0, MAX_CELLS)
    limit = integer(opts.get("limit", 100), 1, 500)
    items = []
    for i, item in enumerate(blocks(files)):
        if i >= start:
            items.append(item)
        if len(items) > limit:
            break
    return {
        "blocks": items[:limit],
        "next_offset": start + limit if len(items) > limit else None,
    }, None


def read_sheet(book, data, opts):
    name = opts.get("sheet", book.active.title)
    require(name in book.sheetnames, "工作表不存在")
    sheet = book[name]
    cached = load_workbook(io.BytesIO(data), data_only=True, keep_links=False)[name]
    a, b, c, d = (
        range_boundaries(opts["range"])
        if "range" in opts
        else (1, 1, sheet.max_column, sheet.max_row)
    )
    require(1 <= a <= c <= MAX_COLUMNS and 1 <= b <= d <= MAX_ROWS, "读取范围无效")
    start = integer(opts.get("row", b), b, d)
    end = min(
        d,
        start + integer(opts.get("limit", min(100, 10000 // (c - a + 1))), 1, 5000) - 1,
    )
    require((end - start + 1) * (c - a + 1) <= 10000, "请缩小读取范围")
    rows = []
    for row in sheet.iter_rows(min_row=start, max_row=end, min_col=a, max_col=c):
        cells = []
        for cell in row:
            record = {
                "address": cell.coordinate,
                "data": read_cell(cell),
                "number_format": cell.number_format,
                "style": cell.style_id,
            }
            if cell.data_type == "f":
                record["cached"] = read_cell(cached[cell.coordinate])
            cells.append(record)
        rows.append(cells)
    return {
        "sheets": book.sheetnames,
        "sheet": name,
        "rows": rows,
        "merges": sorted(
            str(r)
            for r in sheet.merged_cells.ranges
            if r.min_row <= end
            and r.max_row >= start
            and r.min_col <= c
            and r.max_col >= a
        ),
        "next_row": end + 1 if end < d else None,
    }, None


def write_sheets(book, opts):
    sheets = opts["sheets"]
    require(isinstance(sheets, list) and sheets, "没有要写入的工作表")
    changes = []
    touched = set()
    for spec in sheets:
        name = text(spec["name"])
        require(1 <= len(name) <= 31, "工作表名称过长")
        sheet = book[name] if name in book.sheetnames else book.create_sheet(name)
        require(name == sheet.title, "工作表重名")
        require(not ("columns" in spec and "ranges" in spec), "表头须与同一区域的 rows 一起声明")
        for area in spec.get("ranges", [spec]):
            top, left = coordinate_to_tuple(area.get("start", "A1"))
            rows = area["rows"]
            if "columns" in area:
                columns = area["columns"]
                require(
                    isinstance(columns, list)
                    and 1 <= len(columns) <= MAX_COLUMNS
                    and all(isinstance(c, str) and c.strip() for c in columns)
                    and isinstance(rows, list)
                    and all(isinstance(row, list) and len(row) == len(columns) for row in rows),
                    "表头必须是非空文本，数据行须与列数一致",
                )
                # The normal cell loop enforces overlap, formula safety, size
                # limits and read-back verification for the header as well.
                rows = [columns, *rows]
            require(
                isinstance(rows, list)
                and rows
                and 1 <= top <= top + len(rows) - 1 <= MAX_ROWS,
                "写入行超限",
            )
            for y, row in enumerate(rows, top):
                require(
                    isinstance(row, list)
                    and 1 <= left <= left + len(row) - 1 <= MAX_COLUMNS,
                    "写入列超限",
                )
                for x, value in enumerate(row, left):
                    cell = sheet.cell(y, x)
                    key = (name, cell.coordinate)
                    require(
                        key not in touched
                        and len(touched) < 50000
                        and not isinstance(cell, MergedCell)
                        and cell.data_type != "f",
                        "重复写入、写入超限或覆盖合并从格或公式",
                        cell.coordinate,
                    )
                    touched.add(key)
                    old = read_cell(cell)
                    if isinstance(value, dict):
                        require(
                            set(value) <= {"value", "format", "date"}
                            and ("date" in value) != ("value" in value),
                            "无效单元格",
                        )
                        if "format" in value:
                            cell.number_format = text(value["format"])
                        value = (
                            datetime.datetime.fromisoformat(value["date"])
                            if "date" in value
                            else value["value"]
                        )
                    if isinstance(value, str):
                        cell.value = text(value) or None
                        if cell.value:
                            cell.data_type = "s"
                    else:
                        require(
                            value is None
                            or isinstance(value, (bool, datetime.datetime))
                            or (type(value) in (int, float) and math.isfinite(value)),
                            "无效的单元格类型",
                        )
                        cell.value = value
                    changes.append(
                        (
                            name,
                            cell.coordinate,
                            old,
                            read_cell(cell),
                            cell.number_format,
                        )
                    )
        require(sheet.max_row * sheet.max_column <= MAX_CELLS, "工作表过大")
    require(changes, "没有写入内容")
    out = workbook_bytes(book)
    checked = workbook(out, "check.xlsx")
    for name, addr, _, expect, fmt in changes:
        actual = checked[name][addr]
        require(
            read_cell(actual) == expect and actual.number_format == fmt,
            "写入结果与回读不符",
            addr,
        )
    return {
        "sheets": checked.sheetnames,
        "written": len(changes),
        "changes": [
            {"sheet": n, "address": a, "before": echoed(old), "after": echoed(new)}
            for n, a, old, new, _ in changes[:100]
        ],
        "partial": len(changes) > 100,
        "recalculated": False,
    }, out


def echoed(cell):
    """A written value as the receipt repeats it. The file holds the whole text, which was read
    back above; repeating a hundred long ones would make the receipt too large to return."""
    value = cell["value"] if cell else None
    if isinstance(value, str) and len(value) > ECHO:
        return {**cell, "value": f"{value[:ECHO]}…（共 {len(value)} 字）"}
    return cell


def office_job(operation, materials, opts):
    if operation.startswith("word_"):
        return word_job(materials, opts, operation == "word_write")
    if materials:
        name, data = materials[0]
        book = workbook(data, name)
        if operation == "sheet_read":
            return read_sheet(book, data, opts)
    else:
        book = Workbook()
        book.remove(book.active)
    return write_sheets(book, opts)
