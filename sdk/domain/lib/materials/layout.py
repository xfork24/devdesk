"""Project a declared form onto the oriented original. No provider calls."""

import math
import unicodedata
from collections import Counter

from documents import decode, point, project
from inputs import digest, require
from office import location
from PIL import Image


def normalize(text, aliases):
    return "".join(
        aliases.get(c, c)
        for c in unicodedata.normalize("NFKC", text).casefold()
        if c.isalnum() or c in aliases
    )


def edge(points, width, height, reverse):
    """Find a long outer printed rule even with small gaps, text or page skew."""
    if len(points) < width * 0.45:
        return None
    # Find the line with broad support, then refit at pixel precision.
    best = []
    for step in range(-24, 25):
        slope = step / 80
        hist = Counter(round(y - x * slope) for x, y in points)
        center = max(hist, key=lambda b: sum(hist.get(b + i, 0) for i in range(-3, 4)))
        hits = [(x, y) for x, y in points if abs(y - slope * x - center) < 4]
        if len(hits) > len(best):
            best = hits
    if len(best) < 0.43 * width:
        return None
    mx = sum(x for x, _ in best) / len(best)
    my = sum(y for _, y in best) / len(best)
    slope = sum((x - mx) * (y - my) for x, y in best) / sum(
        (x - mx) ** 2 for x, _ in best
    )
    start, stop = best[0][0], best[-1][0]
    if stop - start < width * 0.48 or len(best) < (stop - start) * 0.78:
        return None

    def fit(x):
        y = my + (x - mx) * slope
        return (x / width, (height - 1 - y if reverse else y) / height)

    return fit(start), fit(stop)


def rules(im):
    w, h = im.size
    pixels = im.load()
    result = []
    for reverse in (False, True):
        points = []
        for x in range(w):
            for y in range(int(h * 0.36)):
                if pixels[x, h - 1 - y if reverse else y] < 165:
                    points.append((x, y))
                    break
        line = edge(points, w, h, reverse)
        if line is None:
            return None
        result.append(line)
    return result


def boundary(image, horizontal):
    gray = image.convert("L")
    gray.thumbnail((768, 768), Image.Resampling.BILINEAR)
    if min(gray.size) < 40:
        return None
    lines = rules(gray)
    if not lines:
        return None
    (a, b), (d, c) = lines
    quad = [a, b, c, d]
    if not horizontal:
        sides = rules(gray.transpose(Image.Transpose.TRANSPOSE))
        if not sides:
            return None
        (l, r), (u, v) = sides
        if any(
            math.dist(p, (q[1], q[0])) > 0.035
            for p, q in zip(quad, [l, u, v, r], strict=True)
        ):
            return None
    if any(not 0 < n < 1 for p in quad for n in p):
        return None
    if min(c[1] - b[1], d[1] - a[1]) < 0.45:
        return None
    return quad


def project_rect(matrix, rect, reference):
    x, y, w, h = location(rect)
    left, top, width, height = reference
    a, b, c, d, e, f, g, k = matrix

    def mapped(s, t):
        u, v = (s - left) / width, (t - top) / height
        z = g * u + k * v + 1
        require(z > 1e-8, "投影超出图片")
        return [(a * u + b * v + c) / z, (d * u + e * v + f) / z]

    quad = [mapped(x, y), mapped(x + w, y), mapped(x + w, y + h), mapped(x, y + h)]
    xs, ys = zip(*quad, strict=True)
    return quad, [min(xs), min(ys), max(xs) - min(xs), max(ys) - min(ys)]


def layout(material, spec, page):
    name, data = material
    require(
        set(spec)
        <= {"templates", "quad", "rotation", "aliases", "ocr_command", "frame"},
        "未知版面参数",
    )
    templates = spec.get("templates")
    require(
        isinstance(templates, list) and 1 <= len(templates) <= 16,
        "需提供 1–16 个候选版式",
    )
    angle = spec.get("rotation", 0)
    require(type(angle) is int and angle in (0, 90, 180, 270), "旋转应为直角倍数")
    aliases = spec.get("aliases", {})
    require(
        isinstance(aliases, dict)
        and len(aliases) <= 32
        and all(
            len(k) == 1 and isinstance(v, str) and len(v) == 1
            for k, v in aliases.items()
        ),
        "标签别名仅支持单字符",
    )
    image, meta = decode(name, data, spec.get("frame", 1))
    rotation = angle // 90
    result = {
        "sha256": digest(data),
        "image": meta,
        "rotation": angle,
        "matched": False,
        "regions": [],
        "matches": [],
    }
    regions = page.get("regions", []) if page else []
    if regions:
        require(
            len(regions) == 1
            and regions[0]["rect"] == [0, 0, 1, 1]
            and meta["frames"] == 1,
            "版式须引用同一单帧图片的整图识别",
        )
        if regions[0].get("disagreement") or any(
            c.get("partial") for c in regions[0].get("candidates", [])
        ):
            return {**result, "issue": "uncertain_anchors"}
    text = normalize(" ".join(r["text"] for r in regions), aliases)
    names = set()
    for t in templates:
        require(
            isinstance(t, dict)
            and set(t)
            <= {"id", "anchors", "exclude", "regions", "reference", "mode", "aspect"},
            "版式参数无效",
        )
        key = t.get("id")
        require(
            isinstance(key, str) and 0 < len(key) <= 64 and key not in names,
            "版式编号无效或重复",
        )
        names.add(key)
        anchors = t.get("anchors", [])
        exclude = t.get("exclude", [])
        require(
            isinstance(anchors, list)
            and isinstance(exclude, list)
            and len(anchors) + len(exclude) <= 32
            and all(
                isinstance(a, str) and len(a) <= 120 and normalize(a, aliases)
                for a in anchors + exclude
            ),
            "版式锚点无效",
        )
        require(anchors or "quad" in spec, "自动定位需要文字锚点")
        require(
            not (anchors or exclude) or page is not None, "文字锚点需要整页识别回执"
        )
        missing = [a for a in anchors if normalize(a, aliases) not in text]
        blocked = [a for a in exclude if normalize(a, aliases) in text]
        result["matches"].append({"id": key, "missing": missing, "excluded": blocked})
    matched = [
        t
        for t, m in zip(templates, result["matches"], strict=True)
        if not m["missing"] and not m["excluded"]
    ]
    if len(matched) != 1:
        return {**result, "issue": "ambiguous_layout" if matched else "unknown_layout"}
    t = matched[0]
    mode = t.get("mode", "frame")
    require(mode in ("page", "frame", "horizontal"), "未知定位模式")
    if "quad" in spec:
        require(
            len(spec["quad"]) == 4 and not angle, "手工四角应按内容顺序给出，无需再旋转"
        )
        quad = [point(p) for p in spec["quad"]]
        mode = "manual"
    elif mode == "page":
        quad = [(0, 0), (1, 0), (1, 1), (0, 1)]
    else:
        quad = boundary(image, mode == "horizontal" and not rotation % 2)
        if not quad:
            return {**result, "issue": "missing_border"}
    quad = quad[rotation:] + quad[:rotation]
    matrix = project(quad)
    if "aspect" in t:
        lo, hi = t["aspect"]
        require(0 < lo <= hi, "版面宽高比无效")
        corners = [(x * image.width, y * image.height) for x, y in quad]
        lengths = [math.dist(corners[i - 1], corners[i]) for i in range(4)]
        if not lo <= (lengths[1] + lengths[3]) / (lengths[0] + lengths[2]) <= hi:
            return {**result, "issue": "unexpected_aspect"}
    reference = location(t.get("reference", [0, 0, 1, 1]))
    fields = t.get("regions")
    require(isinstance(fields, list) and 1 <= len(fields) <= 12, "版式需 1–12 个区域")
    output = []
    for field in fields:
        key = field["key"]
        require(
            isinstance(key, str)
            and key.strip()
            and key.isprintable()
            and len(key) <= 48
            and all(r["key"] != key for r in output),
            "版式字段重复或无效",
        )
        polygon, rect = project_rect(matrix, field["rect"], reference)
        if any(n < 0 or n > 1 for p in polygon for n in p):
            return {**result, "issue": "out_of_frame"}
        output.append({"key": key, "rect": rect, "quad": polygon})
    return {
        **result,
        "matched": True,
        "template": t["id"],
        "mode": mode,
        "quad": quad,
        "to_oriented": matrix,
        "reference": reference,
        "regions": output,
    }
