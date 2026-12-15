"""Bounded document operations on sealed bytes. No caller-selected filesystem paths."""

import base64
import io
import json
import math
import re
import shutil
import sys
import tempfile
from pathlib import Path

from inputs import (
    MAX_FILE,
    MAX_PAGES,
    MAX_PIXELS,
    PREVIEW_TEXT,
    digest,
    external,
    require,
)
from PIL import Image, ImageOps

FORMATS = {
    "png": "PNG",
    "jpg": "JPEG",
    "jpeg": "JPEG",
    "webp": "WEBP",
    "bmp": "BMP",
    "tif": "TIFF",
    "tiff": "TIFF",
}
PDF_TOOLS = ("pdfinfo", "pdftotext", "pdftoppm", "pdfunite")
OUTPUT = {
    "pdf_merge": "pdf",
    "pdf_render": "png",
    "image_transform": "png",
    "word_write": "docx",
    "sheet_write": "xlsx",
}
OPERATIONS = {
    "document_capabilities",
    "image_info",
    "pdf_read",
    "word_read",
    "sheet_read",
    *OUTPUT,
}
OPTIONAL = {"document_capabilities", "sheet_write", "word_write"}


def integer(value, low, high):
    require(
        type(value) is int and low <= value <= high, f"参数需为 {low} 至 {high} 的整数"
    )
    return value


def capabilities():
    from ocr_engines import describe_options

    Image.init()
    return {
        "ocr": describe_options(),
        "operations": sorted(OPERATIONS),
        "image": {
            **{ext: fmt in Image.OPEN for ext, fmt in FORMATS.items()},
            **{ext: can_convert_heic() for ext in ("heic", "heif")},
        },
        "pdf": {tool: bool(shutil.which(tool)) for tool in PDF_TOOLS},
        "office": ["docx", "xlsx"],
        "limits": {
            "bytes": MAX_FILE,
            "pixels": MAX_PIXELS,
            "pages_per_read": MAX_PAGES,
        },
    }


def can_convert_heic():
    return sys.platform == "darwin" and Path("/usr/bin/sips").is_file()


def decode(name, data, frame):
    suffix = name.rsplit(".", 1)[-1].lower()
    expected = FORMATS.get(suffix)
    if suffix in ("heic", "heif"):
        require(
            can_convert_heic(), "当前环境没有 HEIF 转换器", code="missing_dependency"
        )
        require(
            data[4:8] == b"ftyp"
            and data[8:12] in (b"heic", b"heix", b"mif1", b"hevc", b"msf1"),
            "HEIF 文件标识无效",
        )
        with tempfile.TemporaryDirectory() as tmp:
            src, dst = Path(tmp) / "source.heic", Path(tmp) / "output.png"
            src.write_bytes(data)
            meta = external(
                ["/usr/bin/sips", "-g", "pixelWidth", "-g", "pixelHeight", str(src)]
            ).decode()
            dims = re.findall(r"pixel(?:Width|Height): (\d+)", meta)
            require(
                len(dims) == 2 and 0 < int(dims[0]) * int(dims[1]) <= MAX_PIXELS,
                "HEIF 像素超限",
            )
            external(
                ["/usr/bin/sips", "-s", "format", "png", str(src), "--out", str(dst)]
            )
            require(dst.stat().st_size <= MAX_FILE, "转换结果过大")
            data = dst.read_bytes()
        expected = "PNG"
    require(expected, "不支持的图片格式", name)
    with Image.open(io.BytesIO(data), formats=[expected]) as src:
        frames = getattr(src, "n_frames", 1)
        src.seek(integer(frame, 1, frames) - 1)
        require(src.width * src.height <= MAX_PIXELS, "图片像素超限")
        orientation = src.getexif().get(274, 1)
        raw = src.size
        image = ImageOps.exif_transpose(src).convert(
            "RGBA" if "A" in src.getbands() else "RGB"
        )
        return image, {
            "format": suffix,
            "frames": frames,
            "frame": frame,
            "raw_size": raw,
            "orientation": orientation,
            "size": image.size,
        }


def point(pair):
    require(
        isinstance(pair, list)
        and len(pair) == 2
        and all(type(n) in (int, float) and 0 <= n <= 1 for n in pair),
        "坐标需为归一化数值对",
    )
    return tuple(pair)


def project(quad):
    # Output unit square to source quadrilateral, clockwise from top left.
    (a, b), (c, d), (e, f), (g, h) = quad
    for i in range(4):
        x, y = quad[i]
        u, v = quad[(i + 1) % 4]
        p, q = quad[(i + 2) % 4]
        require(
            (u - x) * (q - y) - (v - y) * (p - x) > 1e-7, "请顺时针指定凸四边形的四个角"
        )
    den = (c - e) * (h - f) - (g - e) * (d - f)
    s = ((a - c + e - g) * (h - f) - (b - d + f - h) * (g - e)) / den
    t = ((c - e) * (b - d + f - h) - (d - f) * (a - c + e - g)) / den
    return (c - a + s * c, g - a + t * g, a, d - b + s * d, h - b + t * h, b, s, t)


def transform(image, options):
    # A single sampling pass. Retain the inverse map for evidence overlay.
    left, top, w, h = options.get("rect", [0, 0, 1, 1])
    point([left, top])
    point([w, h])
    require(
        w * h > 0 and left + w <= 1.0000001 and top + h <= 1.0000001, "裁剪区域越界"
    )
    quad = [(left, top), (left + w, top), (left + w, top + h), (left, top + h)]
    if "quad" in options:
        require(
            "rect" not in options and len(options["quad"]) == 4,
            "校正四角与裁剪框只能选一项",
        )
        quad = [point(p) for p in options["quad"]]
    angle = options.get("degrees", 0)
    require(type(angle) in (int, float) and -360 <= angle <= 360, "角度超限")
    sw, sh = image.size
    pixels = [(x * sw, y * sh) for x, y in quad]
    width = max(math.dist(pixels[0], pixels[1]), math.dist(pixels[2], pixels[3]))
    height = max(math.dist(pixels[0], pixels[3]), math.dist(pixels[1], pixels[2]))
    require(min(width, height) >= 1, "裁剪区域太小")
    a, b, c, d, e, f, g, h = project(quad)
    cos, sin = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    rw, rh = abs(width * cos) + abs(height * sin), abs(height * cos) + abs(width * sin)
    scale = (
        integer(options["long_edge"], 1, 8192) / max(rw, rh)
        if "long_edge" in options
        else 1
    )
    ow, oh = max(1, round(rw * scale)), max(1, round(rh * scale))
    require(ow * oh <= MAX_PIXELS, "输出像素超限")
    ux, uy = cos * rw / (width * ow), sin * rh / (width * oh)
    vx, vy = -sin * rw / (height * ow), cos * rh / (height * oh)
    u0, v0 = (1 - ux * ow - uy * oh) / 2, (1 - vx * ow - vy * oh) / 2

    def row(i, j, k):
        return (i * ux + j * vx, i * uy + j * vy, i * u0 + j * v0 + k)

    matrix = (*row(a, b, c), *row(d, e, f), *row(g, h, 1))
    require(abs(matrix[8]) > 1e-9, "透视变换无效")
    inverse = [
        v * k / matrix[8]
        for v, k in zip(matrix[:8], [sw] * 3 + [sh] * 3 + [1, 1], strict=True)
    ]
    out = image.transform(
        (ow, oh),
        Image.Transform.PERSPECTIVE,
        inverse,
        Image.Resampling.BICUBIC,
        fillcolor="white",
    )
    out.info.clear()
    buf = io.BytesIO()
    out.save(buf, format="PNG")
    return {"output_size": [ow, oh], "to_oriented_pixels": inverse}, buf.getvalue()


def pdf_count(data):
    require(data.startswith(b"%PDF-"), "无效的 PDF 文件")
    meta = external(["pdfinfo", "-"], data).decode(errors="replace")
    require(not re.search(r"(?m)^Encrypted:\s*yes", meta), "请先解密 PDF")
    m = re.search(r"(?m)^Pages:\s*(\d+)", meta)
    require(m and 1 <= int(m[1]) <= 10000, "PDF 页数未知或超限")
    return int(m[1])


def raster(data, page, edge):
    with tempfile.TemporaryDirectory() as tmp:
        prefix = Path(tmp) / "page"
        external(
            [
                "pdftoppm",
                "-f",
                str(page),
                "-l",
                str(page),
                "-png",
                "-singlefile",
                "-scale-to",
                str(edge),
                "-",
                str(prefix),
            ],
            data,
        )
        return prefix.with_suffix(".png").read_bytes()


def pdf_job(operation, materials, opts):
    require(all(name.lower().endswith(".pdf") for name, _ in materials), "仅支持 PDF")
    count = sum(pdf_count(data) for _, data in materials)
    if operation == "pdf_merge":
        require(2 <= len(materials) <= 8, "请选择 2 至 8 份 PDF")
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for i, (_, data) in enumerate(materials):
                src = Path(tmp) / f"{i}.pdf"
                src.write_bytes(data)
                paths.append(str(src))
            dest = Path(tmp) / "merged.pdf"
            external(["pdfunite", *paths, str(dest)])
            require(dest.stat().st_size <= MAX_FILE, "PDF 合并结果过大")
            data = dest.read_bytes()
            require(pdf_count(data) == count, "PDF 合并页数不符")
            return {"page_count": count}, data
    _, data = materials[0]
    start = integer(opts.get("page", 1), 1, count)
    edge = integer(opts.get("resolution", 1800), 72, 4096)
    if operation == "pdf_render":
        image, meta = decode("page.png", raster(data, start, edge), 1)
        result, out = transform(image, opts)
        return {
            "page": start,
            "page_count": count,
            "raster_size": meta["size"],
            **result,
        }, out
    mode = opts.get("ocr", "off")
    require(mode in ("off", "empty", "all"), "无效的扫描页识别选项")
    pages = []
    end = min(count, start + integer(opts.get("limit", MAX_PAGES), 1, MAX_PAGES) - 1)
    for page in range(start, end + 1):
        text = (
            external(
                ["pdftotext", "-f", str(page), "-l", str(page), "-layout", "-", "-"],
                data,
            )
            .decode()
            .strip()
        )
        record = {
            "page": page,
            "text": text[:PREVIEW_TEXT],
            "partial": len(text) > PREVIEW_TEXT,
        }
        if mode == "all" or (mode == "empty" and not text):
            # Local only. A remote engine requires a separate authorized recognize call.
            from inputs import ocr

            layer = ocr(raster(data, page, edge))
            seen = {"".join(token.split()) for token in text.split()}
            record["scan"] = layer
            record["additional_words"] = [
                word
                for word in layer["words"]
                if "".join(word["text"].split()) not in seen
            ]
        pages.append(record)
    return {
        "pages": pages,
        "page_count": count,
        "next_page": end + 1 if end < count else None,
    }, None


def process_document(operation, materials, opts):
    require(isinstance(opts, dict), "document 参数需为对象")
    if operation == "document_capabilities":
        require(not materials, "能力查询无需材料")
        return capabilities()
    if operation != "pdf_merge":
        require(len(materials) <= 1, "每次仅处理一个文档")
    if operation.startswith("pdf_"):
        result, out = pdf_job(operation, materials, opts)
    elif operation.startswith("image_"):
        image, result = decode(*materials[0], opts.get("frame", 1))
        out = None
        if operation == "image_transform":
            info, out = transform(image, opts)
            result.update(info)
            with Image.open(io.BytesIO(out)) as check:
                check.verify()
    else:
        from office_documents import office_job

        result, out = office_job(operation, materials, opts)
    result["sources"] = [
        {"name": name, "sha256": digest(data)} for name, data in materials
    ]
    require(
        len(json.dumps(result, ensure_ascii=False).encode()) <= 4 * 1024 * 1024,
        "回执过大，请缩小读取范围",
    )
    if out is not None:
        require(0 < len(out) <= MAX_FILE, "生成文件过大")
        result.update(
            sha256=digest(out),
            verified=True,
            output_base64=base64.b64encode(out).decode(),
        )
    return result
