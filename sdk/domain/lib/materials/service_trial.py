"""Exercise an untrusted service through an isolated Host, with no admin cookie."""

import base64
import io
import json
import os
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from uuid import uuid4

from inputs import Invalid, digest, get_input, require, workbook
from openpyxl.utils.cell import coordinate_to_tuple


def verify_headers(data, name, headers):
    """Compare downloaded cells against the original area declarations."""
    book = workbook(data, name)
    try:
        for entry in headers:
            sheet = entry["sheet"]
            require(sheet in book.sheetnames, "下载文件缺少约定工作表", sheet)
            row, col = coordinate_to_tuple(entry["start"])
            cells = [book[sheet].cell(row, col + i) for i in range(entry["width"])]
            require(all(cell.data_type == "s" for cell in cells), "表头必须为文本", sheet)
            raw = json.dumps([cell.value for cell in cells], ensure_ascii=False, separators=(",", ":"))
            require(digest(raw.encode()) == entry["sha256"], "下载文件与声明的表头或列顺序不同", sheet)
        return sum(entry["width"] for entry in headers)
    finally:
        book.close()


def review_page(row, sample, described):
    """Opt-in trusted browser probe. No grant or signed answer is sent to the page."""
    task, files = row["interaction"], sample.get("files", [])
    data = task.get("data") or {}
    if not (os.environ.get("DEVDESK_TRIAL_WEB_ROOT") and len(files) == 1
            and len(data.get("rows") or []) == 1 and isinstance(data.get("cells"), list)
            and isinstance(data.get("keys"), list) and "confirm" in task.get("actions", [])
            and all(isinstance(c, dict) and c.get("box") for c in data["cells"])):
        return None
    inputs = [f for f in row["files"] if f["kind"] == "input"]
    if len(inputs) != 1 or inputs[0].get("media_type") != "image/png":
        return None
    _, content = get_input(files[0])
    require(digest(content) == inputs[0]["sha256"], "工作台预览与提交图片不符")
    payload = {
        "item": {"request_id": row["request_id"], "interaction": task, "files": inputs},
        "preview": {"file_id": inputs[0]["file_id"], "data": base64.b64encode(content).decode()},
        "ui": described.get("ui"), "contract": described, "input": sample["input"],
    }
    try:
        result = subprocess.run(
            ["node", str(Path(__file__).with_name("trial-records.mjs"))],
            input=json.dumps(payload).encode(), capture_output=True, timeout=30, check=True,
        )
        return json.loads(result.stdout)
    except (OSError, ValueError, subprocess.SubprocessError):
        raise Invalid("工作台复核失败，检查浏览器配置、原图区域、待确认格与预填回传", "interaction.data") from None


def trial_mode(sample, modes):
    if "interaction_mode" in sample:
        return sample["interaction_mode"]
    if sample.get("responses") and "interactive" in modes:
        return "interactive"
    return "none" if "none" in modes else modes[0]


def trial_seconds(manifest, key):
    # service.describe hides material permissions. Use the installed manifest.
    # A single L1 recognition call has a 68 s budget including model load.
    for service in manifest.get("services", []):
        if (service["id"], service["version"]) == key:
            if "recognize" in service.get("materials", []):
                return 100
    return 40


def page_cell_problems(value, files):
    """Cells the platform page draws on images[file]: every cell with a
    confidence that names a file must name a 0-based index of the submitted
    images (service-page.md). Lists of such cells anywhere at the top level of
    a result or of interaction data (rows, keys, cells) are checked."""
    problems = []
    rows = (value or {}).get("rows")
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
        for group in ("keys", "cells", "confidence"):
            entries = value.get(group)
            if not isinstance(entries, list):
                continue
            for i, cell in enumerate(entries):
                if not isinstance(cell, dict) or "confidence" not in cell:
                    continue
                if group != "confidence" and isinstance(cell.get("key"), str):
                    name = cell["key"]
                elif type(cell.get("row")) is int and isinstance(cell.get("field"), str):
                    name = f"{cell['row']}:{cell['field']}"
                else:
                    continue
                if name not in addresses:
                    problems.append(f"{group}[{i}] 的 {name!r} 无法定位到 rows 的 values，核对行号起点和字段名")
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


def ocr_score(actual, expected, files):
    """Count fields only on a complete review grid. Never discard row metadata."""
    rows, truth = actual.get("rows"), expected.get("rows")
    if not (isinstance(rows, list) and rows and isinstance(truth, list) and len(rows) == len(truth)):
        return None
    fields = {}
    for row, target in zip(rows, truth):
        if not isinstance(row, dict) or not isinstance(target, dict):
            return None
        values, wanted = row.get("values"), target.get("values")
        if not (isinstance(values, dict) and values and isinstance(wanted, dict) and values.keys() == wanted.keys()):
            return None
        if json.dumps({**row, "values": wanted}, sort_keys=True) != json.dumps(target, sort_keys=True):
            return None
        index, file = row.get("row"), row.get("file")
        if type(index) is not int or type(file) is not int or not 0 <= file < files:
            return None
        for key, value in values.items():
            if (index, key) in fields or not isinstance(value, str) or not isinstance(wanted[key], str):
                return None
            fields[index, key] = (file, value == wanted[key])
    cells = actual.get("confidence", actual.get("cells"))
    if not isinstance(cells, list) or len(cells) != len(fields):
        return None
    total, matched, pending, missed = len(fields), 0, set(), set()
    for cell in cells:
        if not isinstance(cell, dict) or type(cell.get("row")) is not int or not isinstance(cell.get("field"), str):
            return None
        key = cell["row"], cell["field"]
        if key not in fields:
            return None
        file, same = fields.pop(key)
        box, confidence = cell.get("box"), cell.get("confidence", False)
        if type(cell.get("file")) is not int or cell["file"] != file or not isinstance(box, dict):
            return None
        if not all(type(box.get(k)) in (float, int) and 0 <= box[k] <= 1 for k in "xywh"):
            return None
        if not box["w"] or not box["h"] or box["x"] + box["w"] > 1.000001 or box["y"] + box["h"] > 1.000001:
            return None
        if confidence is not None and not (type(confidence) in (float, int) and 0 <= confidence <= 1):
            return None
        if confidence is None or confidence <= 0.9:
            pending.add(key)
        if not same:
            missed.add(key)
        matched += same
    if actual.get("status") == "draft":
        entries = actual.get("pending")
        if not isinstance(entries, list) or len(entries) != len(pending):
            return None
        for entry in entries:
            if not isinstance(entry, dict) or type(entry.get("row")) is not int or not isinstance(entry.get("field"), str):
                return None
            key = entry["row"], entry["field"]
            if key not in pending:
                return None
            pending.remove(key)
            missed.discard(key)
    return {"matched": matched, "total": total, "unflagged_errors": len(missed)}


def outcome(row, sample):
    """What the trial request actually ended as, so the delivering side gets a
    concrete reason it can fix instead of a bare verdict."""
    error = row.get("error") or {}
    if not isinstance(error, dict):
        error = {"message": str(error)}
    text = error.get("message")
    parts = [
        "用例 " + str(sample.get("kind", "?")),
        "状态 " + str(row.get("status")),
    ]
    if text:
        parts.append("错误 " + str(text)[:1500])
    if error.get("code"):
        parts.append("错误码 " + str(error["code"]))
    if error.get("step"):
        parts.append("出错步骤 " + str(error["step"]))
    if row.get("status") == "completed" and not isinstance(row.get("result"), dict):
        parts.append("result 不是对象")
    return "；".join(parts)


def mismatch(key, expected, actual):
    """Say which public field differs and how. Public cases are part of the
    signed criteria the implementer already holds, so both values are shown."""
    shown = lambda value: json.dumps(value, ensure_ascii=False, sort_keys=True)[:300]
    if key not in actual:
        return f"试装返回值与预期不符：结果缺少字段 {key}，期望 {shown(expected)}"
    return f"试装返回值与预期不符：字段 {key} 期望 {shown(expected)}，实际 {shown(actual[key])}"

class ServiceClient:
    def __init__(self, host, target, scope, role="requester"):
        self.origin, self.scope = host.origin, scope
        self.token = host.call(
            "service.grant",
            **scope,
            source="isolated-trial",
            subject="test-" + role,
            role=role,
            ttl_seconds=300,
        )["token"]
        self.operations = []
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        self.target = target

    def request(self, path, data=None, binary=False):
        headers = {"Authorization": "Bearer " + self.token}
        if data is not None:
            headers["Content-Type"] = (
                "application/octet-stream" if binary else "application/json"
            )
            if not binary:
                data = json.dumps(data).encode()
        request = urllib.request.Request(self.origin + path, data=data, headers=headers)
        try:
            with self.opener.open(request, timeout=40) as response:
                return response.read(64 * 1024 * 1024 + 1)
        except urllib.error.URLError as error:
            raise Invalid("隔离服务请求未完成", path.split("?")[0]) from error

    def call(self, method, **params):
        name = "service." + method
        self.operations.append(name)
        reply = json.loads(
            self.request(
                "/rpc",
                {
                    "jsonrpc": "2.0",
                    "id": uuid4().hex,
                    "method": name,
                    "params": {**self.scope, **params},
                },
            )
        )
        # Name the refusal itself, so whoever must fix the package knows why.
        require(
            "error" not in reply,
            "试装服务调用未通过："
            + str((reply.get("error") or {}).get("message") or "未知原因"),
            name,
        )
        return reply["result"]

    def upload(self, sample):
        name, content = get_input(sample)
        key = uuid4().hex
        begin = self.call(
            "upload.begin",
            command_id=key,
            purpose="input",
            name=name,
            size=len(content),
            sha256=digest(content),
        )
        offset = begin["offset"]
        while offset < len(content):
            part = content[offset : offset + begin["chunk_size"]]
            query = urllib.parse.urlencode(
                {
                    **self.scope,
                    "upload_id": begin["upload_id"],
                    "offset": offset,
                    "sha256": digest(part),
                }
            )
            reply = json.loads(
                self.request("/service/chunk?" + query, part, binary=True)
            )
            require(
                len(part) and reply["offset"] == offset + len(part), "试装上传偏移不符"
            )
            offset = reply["offset"]
        return self.call("upload.commit", upload_id=begin["upload_id"], command_id=key)[
            "file_id"
        ]

    def verify_downloads(self, request_id, row, stage, checks):
        for fact in row.get("trial_materials", []):
            if fact["operation"] != "sheet_write":
                continue
            for file in row["files"]:
                if file["kind"] == "input" or file["sha256"] != fact["sha256"]:
                    continue
                if stage == "final" and file["kind"] != "final":
                    continue
                if any(c["stage"] == stage and c["sha256"] == file["sha256"] for c in checks):
                    continue
                query = urllib.parse.urlencode({**self.scope, "request_id": request_id,
                    "file_id": file["file_id"], "revision": file["revision"]})
                self.operations.append("service.file")
                data = self.request("/service/file?" + query)
                require(len(data) == file["size"] and digest(data) == file["sha256"], "工作簿下载内容不符")
                count = verify_headers(data, file["name"], fact["headers"])
                checks.append({"stage": stage, "sha256": file["sha256"], "verified_header_cells": count})

    def collect(self, request_id, result, expected, capture):
        actual = dict(result["result"])
        for key, value in expected.items():
            if isinstance(value, dict) and "$sha256" in value:
                field = actual.get(key)
                ref = field.get("file_id") if isinstance(field, dict) else field
                files = [
                    f
                    for f in result["files"]
                    if f["kind"] == "final"
                    and (ref is None or f["file_id"] == ref)
                    and f["sha256"] == value["$sha256"]
                ]
                require(len(files) == 1, "未交付唯一的约定文件", key)
                file = files[0]
                query = urllib.parse.urlencode(
                    {
                        **self.scope,
                        "request_id": request_id,
                        "file_id": file["file_id"],
                        "revision": file["revision"],
                    }
                )
                self.operations.append("service.file")
                data = self.request("/service/file?" + query)
                require(
                    digest(data) == value["$sha256"] and len(data) == file["size"],
                    "试装下载内容与已签摘要不符",
                    key,
                )
                if capture is not None:
                    destination = capture / digest(data)
                    if not destination.exists():
                        with destination.open("xb") as out:
                            out.write(data)
                actual[key] = file
            else:
                require(
                    key in actual
                    and json.dumps(actual[key], sort_keys=True)
                    == json.dumps(value, sort_keys=True),
                    mismatch(key, value, actual),
                    key,
                )
        return actual

    def exercise(self, admin, sample, capture, first=None, *, timeout=40, review_ocr=False):
        self.operations = []
        described = self.call("describe")
        require(described["id"] == self.scope["service"], "隔离服务目录不匹配")
        # A signed answer requires an interaction even on a dual-mode service.
        modes = described.get("modes") or ["none"]
        args = {
            "request_key": uuid4().hex,
            "input": sample["input"],
            "files": [self.upload(f) for f in sample.get("files", [])],
            "interaction_mode": trial_mode(sample, modes),
        }
        created = self.call("submit", **args)
        require(
            self.call("submit", **args) == created and created["digest"] == self.target,
            "试装请求未绑定原候选或重放不一致",
        )
        request_id = created["request_id"]
        until = time.monotonic() + timeout
        interactions, downloads = [], []
        replies = list(sample.get("responses", []))
        while True:
            row = self.call("get", request_id=request_id)
            if row["status"] in ("failed", "completed", "blocked", "cancelled"):
                break
            if row["status"] == "waiting_interaction":
                task = row["interaction"]
                self.verify_downloads(request_id, row, "draft", downloads)
                cells = page_cell_problems(task.get("data"), len(sample.get("files", [])))
                require(not cells, "试装交互的图片或单元格定位不符：" + "；".join(cells[:3]))
                require(
                    replies
                    and replies[0]["role"] in ("requester", "reviewer", "approver")
                    and replies[0]["role"] == task["role"],
                    "缺少约定的试装答复",
                )
                response = replies.pop(0)
                require(
                    response["action"] in task.get("actions", []),
                    "试装答复的动作不在服务交互允许的动作中："
                    + str(response["action"])
                    + " 不属于 "
                    + str(task.get("actions", [])),
                )
                data = task.get("data") or {}
                if isinstance(data.get("rows"), list):
                    interactions.append({
                        "action": response["action"], "role": task["role"],
                        "interaction_id": task["interaction_id"],
                        "empty_corrections": response["answer"] == {"values": {}},
                        "rows_match_expected": data["rows"] == sample["expected"].get("rows"),
                        "cells": len(data["cells"]) if isinstance(data.get("cells"), list) else None,
                        "pending": len(data["keys"]) if isinstance(data.get("keys"), list) else None,
                    })
                    view = review_page(row, sample, described)
                    if view:
                        interactions[-1]["workbench"] = view
                # Owner-bound interactions must use the exact submitting grant.
                responder = self if task["role"] == "requester" else ServiceClient(
                    admin, self.target, self.scope, task["role"]
                )
                responder.call(
                    "respond",
                    request_id=request_id,
                    command_id=uuid4().hex,
                    interaction_id=task["interaction_id"],
                    revision=task["revision"],
                    action=response["action"],
                    answer=response["answer"],
                    sha256=task["data"].get("sha256"),
                )
                if responder is not self:
                    self.operations.extend(responder.operations)
            require(time.monotonic() < until, "试装服务超时", request_id)
            time.sleep(0.15)
        require(
            not replies
            and row["digest"] == self.target
            and row["input"] == sample["input"],
            "试装交互、输入或候选与签署不符",
        )
        evidence = {
            "service": self.scope["service"],
            "version": self.scope["version"],
            "digest": self.target,
            "request_id": request_id,
            "project": self.scope["project_id"],
            "operations": self.operations,
            "interaction_mode": args["interaction_mode"],
            "input": sample["input"],
            "expected": sample["expected"],
            "kind": sample["kind"],
            "status": row["status"],
            "passed": True,
        }
        if sample["kind"] == "negative":
            require(
                row["status"] == "failed"
                and not row.get("result")
                and not any(f["kind"] == "final" for f in row["files"])
                and sample["reason"] in row["error"]["message"],
                "反例未按约定拒绝：" + outcome(row, sample),
            )
            evidence["reason"] = row["error"]["message"]
        else:
            require(
                row["status"] == "completed" and isinstance(row["result"], dict),
                "服务未成功交付：" + outcome(row, sample),
                request_id,
            )
            expected = dict(sample["expected"])
            # A file ID is allocated on each run. Only a public, matching
            # trial can supply a digest for the next two independent gates.
            if first is not None:
                for key, value in first["expected"].items():
                    require(
                        key not in expected or expected[key] == value,
                        "首单与同输入公开正例的预期不一致",
                        key,
                    )
                    expected[key] = value
                # A digest on the sample alone is not yet part of the pilot.
                # Preserve it as a reviewed field and still check its value.
                extra = first_file_digests(row, first["expected"])
                if extra:
                    evidence["first_files"] = extra
                    for key, sha in extra.items():
                        value = {"$sha256": sha}
                        require(
                            key not in expected or expected[key] == value,
                            "首单文件与公开正例的预期不一致",
                            key,
                        )
                        expected[key] = value
            cells = page_cell_problems(row["result"], len(sample.get("files", [])))
            require(not cells, "试装结果的图片或单元格定位不符：" + "；".join(cells[:3]))
            evidence["input_sha256"] = [f["sha256"] for f in row["files"] if f["kind"] == "input" and "sha256" in f]
            if interactions:
                answers = {d["interaction_id"]: d for d in row.get("decisions", [])}
                for trace in interactions:
                    if answer := answers.get(trace["interaction_id"]):
                        trace["answered_at"] = answer["at"]
                        trace["answer_digest"] = answer.get("answer_digest")
                evidence["interactions"] = interactions
            recognition = [f for f in row.get("trial_materials", []) if f["operation"] == "recognize"]
            if recognition:
                evidence["recognition"] = recognition
            self.verify_downloads(request_id, row, "final", downloads)
            if downloads:
                evidence["workbooks"] = downloads
            # An operator may request aggregate scoring on an isolated private
            # OCR draft. Public contracts and final files always compare exactly.
            if (review_ocr and sample["kind"] == "holdout" and args["interaction_mode"] == "none"
                    and expected.get("status") == row["result"].get("status") == "draft"):
                score = ocr_score(row["result"], expected, len(sample.get("files", [])))
                require(score is not None, "留验草稿行、字段、位置或待确认列表不完整")
                evidence["ocr"] = score
                if score["matched"] and not score["unflagged_errors"]:
                    expected.pop("rows")
            evidence["actual"] = self.collect(request_id, row, expected, capture)
        return evidence


def first_file_digests(row, expected):
    extra = {}
    for file in row["files"]:
        if file["kind"] != "final":
            continue
        refs = [
            field
            for field, value in row["result"].items()
            if (value.get("file_id") if isinstance(value, dict) else value)
            == file["file_id"]
        ]
        if any(
            isinstance(value, dict)
            and value.get("$sha256") == file["sha256"]
            and (key in refs or key not in row["result"])
            for key, value in expected.items()
        ):
            continue
        require(
            len(refs) == 1 and refs[0] not in expected and refs[0] not in extra,
            "首单文件须有唯一结果字段，且不能覆盖签署预期",
        )
        extra[refs[0]] = file["sha256"]
    return extra


def scaled_public_check(admin, domain, epoch, target, primary, sample, timeout, percent):
    """An operator-enabled diagnostic on a public sample, outside the signed sequence."""
    from PIL import Image

    source = sample["files"][0]
    name, data = get_input(source)
    if not name.lower().endswith(".png"):
        return None
    with Image.open(io.BytesIO(data)) as image:
        if image.format != "PNG" or image.width * image.height > 24000000:
            return None
        size = tuple(max(1, round(n * percent / 100)) for n in image.size)
        output = io.BytesIO()
        image.resize(size, Image.Resampling.LANCZOS).save(output, format="PNG")
    raw = output.getvalue()
    project = admin.call(
        "domain.project.create", epoch=epoch, domain_id=domain,
        title="公开样本缩放复核", command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "service": primary[0], "version": primary[1]}
    require(admin.call("service.publish", **scope, enabled=True)["digest"] == target, "公开缩放试装版本不符")
    case = {
        "kind": "regression", "interaction_mode": "none", "input": sample["input"],
        "files": [{"name": name, "sha256": digest(raw), "content_base64": base64.b64encode(raw).decode()}],
        "expected": {},
    }
    result = ServiceClient(admin, target, scope).exercise(None, case, None, timeout=timeout)
    score = ocr_score(result["actual"], sample["expected"], 1)
    require(score is not None, "缩放后无法核对字段、原图位置或待确认格")
    return {"project": project, "request_id": result["request_id"], "source_sha256": digest(data),
            "input_sha256": digest(raw), "scale_percent": percent, "ocr": score,
            "recognition": result.get("recognition"), "workbooks": result.get("workbooks")}


def run_services(admin, manifest, verification, archive_digest, epoch, capture, *, review_ocr=False):
    domain = manifest["id"]
    primary = (verification["service"], verification["version"])
    businesses = [
        b for b in manifest["businesses"] if b["id"] == verification["business_id"]
    ]
    require(
        len(businesses) == 1
        and {"id": primary[0], "version": primary[1]} in businesses[0]["services"],
        "候选未绑定本次业务和服务",
    )
    if verification.get("page") == "platform":
        # The workbench reads this exact Host projection. An internal or
        # handlerless service must never satisfy the signed navigation check.
        active = admin.call("query.domain.active")
        offered = [
            (service["id"], service["version"])
            for package in active["domains"]
            if package["id"] == domain and package["digest"] == archive_digest
            for business in package["businesses"]
            if business["id"] == verification["business_id"] and not business.get("entry")
            for service in business["services"]
        ]
        require(primary in offered, "平台目录没有本次签署的业务、服务和版本")
    project = admin.call(
        "domain.project.create",
        epoch=epoch,
        domain_id=domain,
        title="隔离服务试装",
        command_id=uuid4().hex,
    )["id"]
    services = {}
    cases = []
    for pos, sample in enumerate(verification["cases"]):
        entry = sample.get("entry", verification)
        key = (entry["service"], entry["version"])
        if key not in services:
            scope = {"project_id": project, "service": key[0], "version": key[1]}
            published = admin.call("service.publish", **scope, enabled=True)
            require(published["digest"] == archive_digest, "试装发布的版本不符")
            services[key] = ServiceClient(admin, archive_digest, scope)
        first = verification.get("first")
        same = (
            first
            and sample["kind"] == "positive"
            and key == primary
            and sample["input"] == first["input"]
            and not sample.get("files")
            and not first.get("file_sha256")
        )
        try:
            cases.append(
                services[key].exercise(
                    admin, sample, capture, first if same else None,
                    timeout=trial_seconds(manifest, key),
                    review_ocr=review_ocr and any(
                        (s["id"], s["version"]) == key and "recognize" in s.get("materials", [])
                        for s in manifest["services"]
                    ),
                )
            )
            # Exercise persistence without another submission. Reissue the same
            # requester identity and resume the signed sequence after restart.
            if (sample["kind"] == "positive" and hasattr(admin, "restart")
                    and "sequence" in sample["expected"]
                    and any(later["kind"] == "regression" and "sequence" in later["expected"]
                            for later in verification["cases"][pos + 1:])):
                previous = cases[-1]
                admin = admin.restart()
                services = {k: ServiceClient(admin, archive_digest, v.scope) for k, v in services.items()}
                saved = services[key].call("get", request_id=previous["request_id"])
                require(saved["status"] == "completed" and saved["digest"] == archive_digest
                        and saved["result"]["sequence"] == previous["actual"]["sequence"]
                        and saved["result"].get("rows") == previous["actual"].get("rows"),
                        "重启后无法核对原请求、序号或记录")
                previous["restart_verified"] = True
        except Invalid as error:
            # Name the public case, so the implementer can find it in the signed criteria.
            label = sample.get("name") or f'第 {len(cases) + 1} 条用例'
            raise Invalid(
                f'{label}（{sample.get("kind", "")}）：{error.details["message"]}',
                error.details.get("location", ""),
                error.details.get("code", "invalid_material"),
            ) from None
    require(primary in services, "没有实际调用签署服务")
    # Only a public positive/regression pair already signed for both modes
    # authorizes this shape of comparison. Never derive it from private inputs.
    scale = os.environ.get("DEVDESK_TRIAL_OCR_SCALE_PERCENT")
    if scale and capture is not None:
        require(scale.isdecimal() and 50 <= int(scale) < 100, "公开缩放比例应为 50 到 99 的整数")
        for case, sample in zip(cases, verification["cases"]):
            if (case["kind"] == "regression" and case["interaction_mode"] == "none"
                    and (case["service"], case["version"]) == primary
                    and case.get("recognition") and len(case.get("input_sha256", [])) == 1
                    and case["actual"].get("status") == "draft"
                    and ocr_score(case["actual"], case["expected"], 1) is not None
                    and any(c["kind"] == "positive" and c["service"] == primary[0]
                            and c["version"] == primary[1] and c["input"] == case["input"]
                            and c.get("input_sha256") == case["input_sha256"]
                            and c["expected"].get("rows") == case["expected"].get("rows") for c in cases)):
                proof = scaled_public_check(admin, domain, epoch, archive_digest, primary, sample,
                                            trial_seconds(manifest, primary), int(scale))
                if proof:
                    case["scaled_public"] = proof
                break
    return {
        "domain": {"id": domain, "version": manifest["version"]},
        "defaults": {},
        "retained": [],
        "archive_sha256": archive_digest,
        "dependencies": manifest["requires"],
        "services": manifest["services"],
        "businesses": manifest["businesses"],
        "trial": {
            "kind": "service",
            "service": primary[0],
            "version": primary[1],
            "business_id": verification["business_id"],
            "project": project,
            "archive_sha256": archive_digest,
            "digest": archive_digest,
            "cases": cases,
            "passed": True,
        },
    }
