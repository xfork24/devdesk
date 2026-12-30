"""Bounded read-only decoders. Document text is data, never an instruction."""

import base64
import codecs
import csv
import hashlib
import io
import re
import subprocess
import tempfile
import zipfile
from pathlib import Path

from defusedxml import ElementTree as ET
from openpyxl import load_workbook
from PIL import Image

MAX_FILE = 64 * 1024 * 1024
MAX_ROWS = 50000
MAX_COLUMNS = 256
MAX_CELLS = 500000
PREVIEW_ROWS = 20
PREVIEW_COLUMNS = 24
PREVIEW_TEXT = 8192
MAX_PAGES = 12
MAX_PIXELS = 24000000


class Invalid(ValueError):
    def __init__(self, message, location="", code="invalid_material"):
        super().__init__(message)
        self.details = {"code": code, "message": message, "location": location}


def require(value, message, location="", code="invalid_material"):
    if not value:
        raise Invalid(message, location, code)


def digest(content):
    return hashlib.sha256(content).hexdigest()


def get_input(material, allow_paths=False):
    name = material.get("name", "")
    require(isinstance(name, str) and 0 < len(name) <= 255, "文件名无效")
    if "content_base64" in material:
        require(
            len(material["content_base64"]) <= 4 * MAX_FILE // 3 + 4, "文件过大", name
        )
        data = base64.b64decode(material["content_base64"], validate=True)
    else:
        require(allow_paths and "path" in material, "仅接受封存材料", name)
        with Path(material["path"]).open("rb") as file:
            data = file.read(MAX_FILE + 1)
    require(0 < len(data) <= MAX_FILE, "材料为空或超过 64 MiB", name)
    require(
        material.get("sha256") == digest(data),
        "材料与封存内容不符",
        name,
        "digest_mismatch",
    )
    return name, data


def check_archive(data, name):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        items = archive.infolist()
        require(
            len(items) <= 2048 and sum(i.file_size for i in items) <= 64 * 1024 * 1024,
            "解压后文件数量或内容过大",
            name,
        )
        require(len(set(archive.namelist())) == len(items), "压缩包有同名条目", name)
        merged_cells = 0
        physical_cells = 0
        for item in items:
            lower = item.filename.lower()
            require(not (item.flag_bits & 1), "不读取加密文件", name)
            require(
                not any(
                    x in lower
                    for x in ("vbaproject", "externallinks/", "embeddings/", "activex/")
                ),
                "请移除外部工作簿链接、宏与嵌入对象",
                name,
            )
            if lower.endswith((".xml", ".rels")):
                content = archive.read(item)
                require(
                    b"<!DOCTYPE" not in content.upper(), "不接受 XML 文档类型声明", name
                )
                if lower.endswith(".rels"):
                    for rel in ET.fromstring(content):
                        require(
                            rel.get("TargetMode") != "External", "外部关联未授权", name
                        )
                if lower.startswith("xl/worksheets/") and lower.endswith(".xml"):
                    for _, element in ET.iterparse(io.BytesIO(content)):
                        if element.tag.endswith("}c"):
                            physical_cells += 1
                            require(
                                physical_cells <= MAX_CELLS, "工作簿单元格过多", name
                            )
                        if element.tag.endswith("}mergeCell"):
                            from openpyxl.utils.cell import range_boundaries

                            a, b, c, d = range_boundaries(element.get("ref"))
                            merged_cells += (c - a + 1) * (d - b + 1)
                            require(
                                1 <= a <= c <= MAX_COLUMNS
                                and 1 <= b <= d <= MAX_ROWS + 512
                                and merged_cells <= MAX_CELLS,
                                "合并区域过大",
                                name,
                            )
                        element.clear()


def workbook(data, name):
    require(name.lower().endswith(".xlsx"), "只接受 .xlsx 工作簿", name)
    check_archive(data, name)
    wb = load_workbook(io.BytesIO(data), keep_links=False)
    for ws in wb.worksheets:
        require(
            ws.max_row <= MAX_ROWS + 512
            and ws.max_column <= MAX_COLUMNS
            and ws.max_row * ws.max_column <= MAX_CELLS,
            "表格超过读取范围",
            ws.title,
        )
    return wb


def part(value, limit=240):
    return "" if value is None else str(value)[:limit]


def inspect_workbook(name, data):
    wb = workbook(data, name)
    cached = load_workbook(
        io.BytesIO(data), data_only=True, keep_links=False, read_only=True
    )
    sheets = []
    for ws in wb.worksheets:
        rows = []
        height = min(ws.max_row, PREVIEW_ROWS)
        width = min(ws.max_column, PREVIEW_COLUMNS)
        cached_rows = cached[ws.title].iter_rows(
            max_row=height, max_col=width, values_only=True
        )
        for row, values in zip(
            ws.iter_rows(max_row=height, max_col=width), cached_rows
        ):
            rows.append(
                [
                    {
                        "cell": cell.coordinate,
                        "data_type": cell.data_type,
                        "number_format": part(cell.number_format),
                        "value": part(cell.value),
                        **(
                            {"cached": part(value), "requires_recalculation": True}
                            if cell.data_type == "f"
                            else {}
                        ),
                    }
                    for cell, value in zip(row, values)
                    if cell.value is not None
                ]
            )
        hidden = [r for r, v in ws.row_dimensions.items() if v.hidden]
        merged = sorted(str(r) for r in ws.merged_cells.ranges)
        sheets.append(
            {
                "sheet": ws.title,
                "state": ws.sheet_state,
                "row_count": ws.max_row,
                "column_count": ws.max_column,
                "rows": rows,
                "hidden_rows": hidden[:100],
                "merged": merged[:100],
                "partial": ws.max_row > height
                or ws.max_column > width
                or len(hidden) > 100
                or len(merged) > 100
                or any(
                    len(str(c.value)) > 240
                    for row in ws.iter_rows(max_row=height, max_col=width)
                    for c in row
                    if c.value is not None
                ),
            }
        )
    cached.close()
    return {"sheets": sheets, "partial": any(s["partial"] for s in sheets)}


def external(command, data=None):
    try:
        run = subprocess.run(
            command, input=data, capture_output=True, timeout=15, check=True
        )
    except FileNotFoundError:
        raise Invalid(
            f"缺少本机解析器 {command[0]}，请安装后重试", code="missing_dependency"
        ) from None
    except subprocess.TimeoutExpired:
        raise Invalid(
            f"{command[0]} 没有在 15 秒内完成，本次未产生任何结果。请稍后重试；"
            "反复超时请检查该工具或拆分文件",
            code="dependency_unavailable",
        ) from None
    except subprocess.CalledProcessError:
        raise Invalid(f"{command[0]} 不能解析文件") from None
    return run.stdout


def ocr(data):
    with Image.open(io.BytesIO(data)) as image:
        width, height = image.size
        require(width * height <= MAX_PIXELS, "图像像素过多")
        require(image.format in ("JPEG", "PNG"), "仅接受 PNG 或 JPEG 图片")
        image.verify()
    langs = external(["tesseract", "--list-langs"]).decode().splitlines()
    lang = "chi_sim+eng" if "chi_sim" in langs else "eng"
    # Language-only installations may omit configs/tsv. The positional
    # config can silently produce plain text with exit code 0 in that case.
    rows = external(
        ["tesseract", "stdin", "stdout", "-l", lang, "-c", "tessedit_create_tsv=1"],
        data,
    )
    reader = csv.DictReader(
        io.StringIO(rows.decode()), delimiter="\t", quoting=csv.QUOTE_NONE
    )
    require(
        {"text", "conf", "left", "top", "width", "height"}.issubset(
            reader.fieldnames or []
        ),
        "Tesseract 未返回文字、位置与置信度，请检查 OCR 安装",
    )
    words, total = [], 0
    for row in reader:
        if row["text"] and row["text"].strip():
            total += 1
            if len(words) < 200:
                words.append(
                    {
                        "text": part(row["text"]),
                        "confidence": float(row["conf"]),
                        "box": [
                            int(row[k]) for k in ("left", "top", "width", "height")
                        ],
                    }
                )
    return {
        "width": width,
        "height": height,
        "words": words,
        "languages": lang,
        "partial": total > len(words) or "chi_sim" not in lang,
        "needs_review": True,
    }


def inspect_pdf(data):
    require(data.startswith(b"%PDF-"), "不是 PDF 文件")
    meta = external(["pdfinfo", "-"], data).decode(errors="replace")
    m = re.search(r"(?m)^Pages:\s*(\d+)", meta)
    require(m, "PDF 页数未知")
    count = int(m[1])
    pages = []
    with tempfile.TemporaryDirectory() as tmp:
        for number in range(1, min(count, MAX_PAGES) + 1):
            flags = ["-f", str(number), "-l", str(number)]
            text = (
                external(["pdftotext", *flags, "-layout", "-", "-"], data)
                .decode()
                .strip()
            )
            page = {
                "page": number,
                "text": part(text, PREVIEW_TEXT),
                "partial": len(text) > PREVIEW_TEXT,
            }
            if not text:
                output = str(Path(tmp) / "preview")
                external(
                    [
                        "pdftoppm",
                        *flags,
                        "-png",
                        "-singlefile",
                        "-scale-to",
                        "1800",
                        "-",
                        output,
                    ],
                    data,
                )
                page.update(ocr(Path(output + ".png").read_bytes()))
            pages.append(page)
    return {
        "pages": pages,
        "page_count": count,
        "partial": count > MAX_PAGES or any(p["partial"] for p in pages),
    }


def inspect(name, data):
    ext = Path(name).suffix.lower()
    if ext == ".xlsx":
        return inspect_workbook(name, data)
    if ext in (".jpg", ".jpeg", ".png"):
        return ocr(data)
    if ext in (".webp", ".bmp", ".tiff", ".tif", ".heic", ".heif"):
        from documents import decode, transform

        image, meta = decode(name, data, 1)
        _, png = transform(image, {"long_edge": min(max(image.size), 2400)})
        return {**meta, **ocr(png), "more_frames": meta["frames"] > 1}
    if ext == ".pdf":
        return inspect_pdf(data)
    if ext == ".docx":
        check_archive(data, name)
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            root = ET.fromstring(archive.read("word/document.xml"))
        paras = [
            "".join(t.text or "" for t in p.findall(".//{*}t"))
            for p in root.findall(".//{*}p")
        ]
        return {
            "paragraphs": [
                {"index": i, "text": part(t, 1024)} for i, t in enumerate(paras[:80], 1)
            ],
            "paragraph_count": len(paras),
            "partial": len(paras) > 80 or any(len(t) > 1024 for t in paras),
        }
    if ext not in (".txt", ".md", ".markdown", ".csv", ".json"):
        # Preserve opaque evidence without executing it or guessing its meaning.
        try:
            text = codecs.getincrementaldecoder("utf-8-sig")().decode(
                data[:PREVIEW_TEXT], final=len(data) <= PREVIEW_TEXT
            )
        except UnicodeDecodeError:
            text = ""
        if not text or any(not c.isprintable() and not c.isspace() for c in text):
            return {
                "partial": True,
                "unsupported": True,
                "reason": "仅保存原件，暂不支持自动解析",
            }
        return {
            "text": text,
            "partial": len(data) > PREVIEW_TEXT,
            "format": "plain_text",
        }
    text = data.decode("utf-8-sig")
    require("\x00" not in text, "不是 UTF-8 文本", name)
    if ext == ".csv":
        rows = []
        count = 0
        partial = False
        for count, row in enumerate(csv.reader(io.StringIO(text), strict=True), 1):
            require(count <= MAX_ROWS and len(row) <= MAX_COLUMNS, "CSV 超出范围", name)
            if len(rows) < PREVIEW_ROWS:
                rows.append(
                    {"row": count, "values": [part(v) for v in row[:PREVIEW_COLUMNS]]}
                )
                partial |= len(row) > PREVIEW_COLUMNS or any(len(v) > 240 for v in row)
        return {
            "rows": rows,
            "row_count": count,
            "partial": partial or count > PREVIEW_ROWS,
        }
    return {"text": part(text, PREVIEW_TEXT), "partial": len(text) > PREVIEW_TEXT}


def refused_as_signed(message, sample):
    """Whether a refusal says what was signed. A service may add a row number or a value to the signed
    words, unless the requester asked for these words and nothing else."""
    return message == sample["reason"] if sample.get("reason_exact") is True else sample["reason"] in message
