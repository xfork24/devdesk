"""Check the platform's standard page with a trial request, in a real browser.

The Host names the web sources and the browser (DEVDESK_TRIAL_WEB_ROOT and
DEVDESK_TRIAL_BROWSER_BIN); a package or a case never does. Without them the
evidence says "not verified"."""

import base64
import json
import os
import subprocess
from pathlib import Path

from inputs import Invalid, digest, get_input, require
from page_layout import cell_address, first_row, page_layout, pending_cells, row_values

SETTINGS = ("DEVDESK_TRIAL_WEB_ROOT", "DEVDESK_TRIAL_BROWSER_BIN")
_IMAGES = ("image/png", "image/jpeg", "image/webp")


def configured():
    return all(os.environ.get(name) for name in SETTINGS)


def not_verified():
    return {
        "status": "not_verified",
        "passed": False,
        "reason": "Host 没有配置工作台核对用的网页源码和浏览器，统一页面未经验证。请设置 "
        + " 和 ".join(SETTINGS)
        + " 后重新试装",
    }


def page_cell_problems(value, files, table="rows", groups=("keys", "cells", "confidence")):
    """Cells the platform page draws on images[file]: every cell with a
    confidence that names a file must name a 0-based index of the submitted
    images (service-page.md). Lists of such cells anywhere at the top level of
    a result or of interaction data (rows, keys, cells) are checked."""
    problems = []
    rows = (value or {}).get(table)
    # A records grid with explicit row IDs and a values map must be able
    # to address every annotated field. Flat tables keep the default layout.
    if isinstance(rows, list) and rows and all(
        isinstance(row, dict) and type(row.get("row")) is int and isinstance(row.get("values"), dict)
        for row in rows
    ):
        first = rows[0]["row"]
        addresses = {
            f"{row['row']}:{field}"
            for pos, row in enumerate(rows)
            if first in (0, 1) and row["row"] == first + pos
            for field in row["values"]
        }
        for group in groups:
            entries = value.get(group)
            if not isinstance(entries, list):
                continue
            for i, cell in enumerate(entries):
                if not isinstance(cell, dict) or "confidence" not in cell:
                    continue
                address = cell_address(cell)
                name = f"{address[0]}:{address[1]}" if address else cell.get("key")
                if name is not None and name not in addresses:
                    problems.append(f"{group}[{i}] 的 {name!r} 无法定位到 {table} 的 values，核对行号起点和字段名")
    for key, items in (value or {}).items():
        if not isinstance(items, list):
            continue
        for i, cell in enumerate(items):
            if isinstance(cell, dict) and "confidence" in cell and "file" in cell:
                index = cell["file"]
                if not (isinstance(index, int) and not isinstance(index, bool) and 0 <= index < files):
                    problems.append(
                        f"{key}[{i}].file={index!r}：须为本次提交图片的序号，从 0 起，小于 {files}（平台页面按此取图）"
                    )
    return problems


def _expected_board(data, described):
    """What the review grid must show, from the interaction data alone."""
    layout = page_layout(described)
    rows, base = data[layout["rows"]], first_row(data[layout["rows"]])
    ui = described.get("ui") or {}
    threshold = (ui.get("result") or {}).get("threshold")
    columns = (ui.get("interaction") or {}).get("columns")
    asked = pending_cells(data, layout)
    pending = {a for a in map(cell_address, asked) if a}
    for answer in (data.get("prefill") or {}).values():
        if isinstance(answer, dict):
            pending.update(a for a in (cell_address({"key": k}) for k in answer) if a)
    cells = {}
    for cell in [*(data.get("cells") or []), *asked]:
        address = cell_address(cell)
        if address:
            known = cells.get(address, {})
            cells[address] = {**known, **{k: v for k, v in cell.items() if v is not None}}
    board = []
    for index, row in enumerate(rows):
        number = index + base
        here = {
            f: c
            for (r, f), c in cells.items()
            if r == number and f in row_values(row) and (not columns or f in columns)
        }
        attention = {
            field
            for field, cell in here.items()
            if (number, field) in pending
            or (
                threshold is not None
                and cell.get("confidence") is not None
                and cell["confidence"] <= threshold
            )
        }
        board.append(
            {
                "fields": sorted(set(row_values(row)) & set(columns or row_values(row))),
                "pending": sorted(f"{r}:{f}" for r, f in pending if r == number),
                "boxed": sorted(f"{number}:{f}" for f, c in here.items() if c.get("box")),
                "attention": sorted(
                    f"{number}:{f}" for f in attention if here[f].get("box")
                ),
                "files": sorted({c["file"] for c in here.values() if "file" in c})
                or [index],
            }
        )
    return board


def _previews(files, uploads):
    shown = []
    for source, uploaded in zip(files, uploads, strict=True):
        _, content = get_input(source)
        require(digest(content) == uploaded["sha256"], "工作台预览与提交文件不符")
        shown.append(
            {
                "file_id": uploaded["file_id"],
                "name": uploaded["name"],
                "media_type": uploaded.get("media_type") or "application/octet-stream",
                "data": base64.b64encode(content).decode(),
                "image": uploaded.get("media_type") in _IMAGES,
            }
        )
    return shown


def _run(payload, location):
    try:
        result = subprocess.run(
            ["node", str(Path(__file__).with_name("trial-records.mjs"))],
            input=json.dumps(payload).encode(),
            capture_output=True,
            timeout=120,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        raise Invalid(
            "工作台核对没有运行，请检查 Host 配置的浏览器和网页依赖后重试",
            location,
            "dependency_unavailable",
        ) from None
    try:
        reply = json.loads(result.stdout)
    except ValueError:
        reply = {}
    if reply.get("started") is not True:
        cause = str(reply.get("problem") or result.stderr.decode(errors="replace").strip() or "没有输出")
        raise Invalid(
            "工作台核对没有启动，请检查 Host 配置的浏览器和网页依赖后重试：" + cause[:300],
            location,
            "dependency_unavailable",
        )
    require(
        result.returncode == 0 and reply.get("problem") is None,
        "统一页面核对未通过：" + str(reply.get("problem") or "页面运行出错")[:300],
        location,
    )
    return reply["evidence"]


def is_records_review(task, described):
    """The page shows the records grid for this interaction."""
    data = task.get("data") or {}
    view = ((described.get("ui") or {}).get("interaction") or {}).get("view")
    properties = (task.get("schema") or {}).get("properties") or {}
    mapped = any(
        isinstance(spec, dict)
        and spec.get("type") == "object"
        and not spec.get("properties")
        and isinstance(spec.get("additionalProperties"), dict)
        and spec["additionalProperties"].get("type") == "string"
        for spec in properties.values()
    )
    rows = data.get(page_layout(described)["rows"])
    return view != "form" and mapped and isinstance(rows, list)


def review_page(row, sample, described):
    """Any number of files and rows. No grant or signed answer is sent to the page."""
    task = row["interaction"]
    if not configured() or not is_records_review(task, described):
        return None
    inputs = [f for f in row["files"] if f["kind"] == "input"]
    return _run(
        {
            "review": {
                "item": {"request_id": row["request_id"], "interaction": task, "files": inputs},
                "keys": pending_cells(task.get("data") or {}, page_layout(described)),
                "previews": _previews(sample.get("files", []), inputs),
                "ui": described.get("ui"),
                "board": _expected_board(task.get("data") or {}, described),
            }
        },
        "interaction.data",
    )


def review_form(row, sample, described):
    """Submit the signed input through the page's form. A value the request
    leaves out, above all an optional choice, must stay out."""
    if not configured():
        return None
    inputs = [f for f in row["files"] if f["kind"] == "input"]
    return _run(
        {
            "form": {
                "contract": described,
                "input": sample["input"],
                "previews": _previews(sample.get("files", []), inputs),
            }
        },
        "input",
    )
