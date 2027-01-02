"""Exercise an untrusted service through an isolated Host, with no admin cookie."""

import http.client
import json
import math
import time
import urllib.error
import urllib.parse
import urllib.request
from uuid import uuid4

import page_review
import quality
from inputs import Invalid, digest, get_input, refused_as_signed, require
from limits import RECOGNIZE, call_seconds
from page_layout import page_layout, pending_cells
from page_review import page_cell_problems
from progress import beat
from workbook_check import follows_table, verify_headers, verify_signed


def keeps_state(manifest, key):
    """Whether the installed service declares a write to platform storage."""
    return any(
        (service["id"], service["version"]) == key
        and any(op.get("effect") == "state_put" for op in service.get("operations", {}).values())
        for service in manifest["services"]
    )


def changes_values(response):
    """Whether an answer brings anything of its own, unlike a plain confirmation."""
    answer = response["answer"]
    return any(answer.values()) if isinstance(answer, dict) else bool(answer)


def trial_mode(sample, modes):
    if "interaction_mode" in sample:
        return sample["interaction_mode"]
    if sample.get("responses") and "interactive" in modes:
        return "interactive"
    return "none" if "none" in modes else modes[0]


# How long a request may go without any change. The Host already bounds every step it
# runs; this only ends the wait for a Host that stopped getting anywhere.
_STALL_SECONDS = 60


def upload_identity(sample):
    """Return the ordered sealed upload identities, or None for malformed lists."""
    files = sample.get("files", [])
    legacy = sample.get("file_sha256", [])
    if not isinstance(files, list) or not isinstance(legacy, list):
        return None
    if not all(isinstance(file, dict) and isinstance(file.get("name"), str)
               and file["name"] and valid_sha(file.get("sha256")) for file in files):
        return None
    if not all(valid_sha(sha) for sha in legacy):
        return None
    if "file_sha256" in sample and legacy != [file["sha256"] for file in files]:
        return None
    return [(f.get("material_id"), f["name"], f["sha256"]) for f in files]


def valid_sha(value):
    return (isinstance(value, str) and len(value) == 64
            and all(c in "0123456789abcdef" for c in value))


def same_first_sample(first, sample, service):
    if (not first or sample["kind"] != "positive" or "entry" in sample
            or not isinstance(first.get("input"), dict) or sample["input"] != first["input"]):
        return False
    uploads = upload_identity(first)
    if (uploads is None or uploads != upload_identity(sample)
            or len(uploads) < service.get("min_files", 0)
            or len(uploads) > service.get("max_files", 0)):
        return False
    if not uploads:
        return True
    modes = service.get("modes", ["none"])
    return (trial_mode(first, modes) == trial_mode(sample, modes)
            and first.get("responses", []) == sample.get("responses", []))


def stall_seconds(manifest, key, files):
    """Recognition reports nothing until all of its engine calls have returned."""
    recognizes = any(
        (service["id"], service["version"]) == key
        and "recognize" in service.get("materials", [])
        for service in manifest.get("services", [])
    )
    if not recognizes:
        return _STALL_SECONDS
    images, regions = RECOGNIZE["images_per_call"], RECOGNIZE["regions_per_call"]
    calls = max(1, math.ceil(files / images))
    return _STALL_SECONDS + calls * (
        call_seconds(images, regions) + RECOGNIZE["exit_seconds"]
    )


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
    # The words of a service may repeat what a hold-out submitted.
    if text and sample.get("kind") != "holdout":
        parts.append("错误 " + str(text)[:1500])
    if sample.get("reason_exact") is True and text != sample["reason"]:
        parts.append("签署的原因须逐字等于 " + sample["reason"])
    if error.get("code"):
        parts.append("错误码 " + str(error["code"]))
    if error.get("step"):
        parts.append("出错步骤 " + str(error["step"]))
    if error.get("receipt_outline"):
        fields = json.dumps(error["receipt_outline"], ensure_ascii=False)
        parts.append("处理器当时收到的回执字段（只列类型） " + fields[:1500])
    if row.get("status") == "completed" and not isinstance(row.get("result"), dict):
        parts.append("result 不是对象")
    return "；".join(parts)


def mismatch(key, expected, actual):
    """Say which field of a public case differs and how. Public cases are part
    of the signed criteria the implementer already holds, so both values are shown."""
    shown = lambda value: json.dumps(value, ensure_ascii=False, sort_keys=True)[:300]
    if key not in actual:
        return f"试装返回值与预期不符：结果缺少字段 {key}，期望 {shown(expected)}"
    return f"试装返回值与预期不符：字段 {key} 期望 {shown(expected)}，实际 {shown(actual[key])}"


def undelivered(key, actual, files):
    """Say why a result field of a public case stands for no single final file:
    what it holds, what it must hold and what was delivered."""
    finals = [f for f in files if f["kind"] == "final"]
    if not finals:
        return f"字段 {key} 应是一个交付的文件，但本次没有交付正式文件，complete.files 是空的"
    delivered = "、".join(f"{f['name']}（file_id {f['file_id']}）" for f in finals[:8])
    field = actual.get(key)
    ref = field.get("file_id") if isinstance(field, dict) else field
    if ref is None:
        held = "结果没有这个字段"
    elif any(f["file_id"] == ref for f in finals):
        return f"字段 {key} 指向的文件与签署的内容摘要不同。本次交付：{delivered}"
    else:
        held = f"实际是 {json.dumps(ref, ensure_ascii=False)[:200]}"
    return (
        f"字段 {key} 没有指向交付的文件：{held}。代表文件的结果字段填该文件的 file_id"
        f"（与 complete.files 中的相同，例如 receipt.output.file_id），不填文件名。本次交付：{delivered}"
    )


def require_available(row, location="", key="error"):
    """A dependency that was down says nothing about the delivered service, in
    a positive or in a negative case."""
    error = row.get(key)
    if isinstance(error, dict) and error.get("kind") == "technical":
        raise Invalid(
            "试装没有完成，外部依赖不可用：" + str(error.get("message") or "")[:1500],
            location,
            str(error.get("code") or "dependency_unavailable"),
        )


class Patience:
    """Ends the wait for a request that stopped getting anywhere.

    The Host tries a step again for as long as its dependency is away, and each attempt
    changes the revision. That is no progress: an engine that does not answer ends the
    trial at once, any other outage after the usual time. `expected` is the code of an
    outage the caller caused itself."""

    def __init__(self, seconds, expected=None):
        self.seconds, self.expected = seconds, expected
        self.state, self.until = None, time.monotonic() + seconds

    def check(self, row, request_id):
        trouble = row.get("last_step_error") or {}
        if trouble.get("code") == "dependency_unavailable" != self.expected:
            require_available(row, request_id, "last_step_error")
        state = (row.get("revision"), row["status"])
        if state != self.state and not trouble:
            self.state, self.until = state, time.monotonic() + self.seconds
        if time.monotonic() >= self.until:
            require_available(row, request_id, "last_step_error")
            raise Invalid("试装服务超时", request_id)


def refused_code(error):
    """The Host's code for a call it refused, or None when the call itself went wrong."""
    cause = error.__cause__
    if isinstance(cause, urllib.error.HTTPError) and cause.code == 403:
        try:
            return json.loads(cause.read())["data"]["code"]
        except (ValueError, KeyError, TypeError):
            return None
    return getattr(error, "refused", None)


class ServiceClient:
    def __init__(self, host, target, scope, role="requester", subject=None):
        self.origin, self.scope = host.origin, scope
        self.token = host.call(
            "service.grant",
            **scope,
            source="isolated-trial",
            subject=subject or "test-" + role,
            role=role,
            ttl_seconds=24 * 3600,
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
            raise Invalid(
                "隔离服务请求未完成", path.split("?")[0], "trial_transport"
            ) from error
        except TimeoutError as error:
            raise Invalid(
                "隔离服务请求超时", path.split("?")[0], "trial_transport"
            ) from error
        except http.client.IncompleteRead as error:
            raise Invalid(
                "隔离服务响应体不完整", path.split("?")[0], "trial_transport"
            ) from error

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
        if "error" in reply:
            error = reply["error"] or {}
            refusal = Invalid(
                "试装服务调用未通过：" + str(error.get("message") or "未知原因"), name
            )
            refusal.refused = (error.get("data") or {}).get("code")
            raise refusal
        return reply["result"]

    def upload(self, sample):
        return self.upload_bytes(*get_input(sample))

    def upload_bytes(self, name, content):
        return self.commit(*self.stage(name, content))

    def stage(self, name, content):
        """Send the bytes. Nothing can refer to them before the commit."""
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
        return begin["upload_id"], key

    def commit(self, upload_id, key):
        return self.call("upload.commit", upload_id=upload_id, command_id=key)[
            "file_id"
        ]

    def download(self, request_id, file, location=""):
        query = urllib.parse.urlencode({**self.scope, "request_id": request_id,
            "file_id": file["file_id"], "revision": file["revision"]})
        self.operations.append("service.file")
        data = self.request("/service/file?" + query)
        require(
            len(data) == file["size"] and digest(data) == file["sha256"],
            "下载内容与服务登记的文件不符", location,
        )
        return data

    def verify_downloads(self, request_id, row, stage, checks):
        for fact in row.get("trial_materials", []):
            if fact["operation"] not in ("sheet_write", "workbook"):
                continue
            for file in row["files"]:
                if file["kind"] == "input" or file["sha256"] != fact["sha256"]:
                    continue
                if stage == "final" and file["kind"] != "final":
                    continue
                if any(c["stage"] == stage and c["sha256"] == file["sha256"] for c in checks):
                    continue
                data = self.download(request_id, file)
                count = verify_headers(data, file["name"], fact["headers"])
                checks.append({"stage": stage, "sha256": file["sha256"], "verified_header_cells": count})

    def signed_file(self, result, field, matches):
        """The one final file a signed result field stands for."""
        ref = field.get("file_id") if isinstance(field, dict) else field
        return [
            f
            for f in result["files"]
            if f["kind"] == "final" and (ref is None or f["file_id"] == ref) and matches(f)
        ]

    def collect(self, request_id, result, expected, capture, *, differing=None, measured=(),
                workbook_digests=None):
        """Check the signed result fields. `measured` ones are judged elsewhere.
        A public case refuses with all its differences and their values. For a
        hold-out `differing` takes the names only, and the caller refuses."""
        reveal = differing is None
        actual = dict(result["result"])
        problems = []

        def download_field(key, file):
            try:
                return self.download(request_id, file, key)
            except Invalid as error:
                message = f"字段 {key} 下载失败：{error.details['message']}"
                if reveal:
                    problems.append((message, key, error.details["code"]))
                else:
                    differing[key] = "无法核验交付文件"

        for key, value in expected.items():
            if key in measured:
                continue
            if isinstance(value, dict) and "$sha256" in value:
                files = self.signed_file(
                    result, actual.get(key), lambda f: f["sha256"] == value["$sha256"]
                )
                if len(files) != 1 and not reveal:
                    differing[key] = "没有交付约定的文件"
                    continue
                if len(files) != 1:
                    problems.append((undelivered(key, actual, result["files"]), key, "invalid_material"))
                    continue
                data = download_field(key, files[0])
                if data is None:
                    continue
                if capture is not None:
                    destination = capture / digest(data)
                    if not destination.exists():
                        with destination.open("xb") as out:
                            out.write(data)
                actual[key] = files[0]
            elif isinstance(value, dict) and "$workbook" in value:
                bound = (workbook_digests or {}).get(key)
                reference = actual.get(key)
                files = self.signed_file(result, reference, lambda _: True)
                if bound is not None and not (reference.get("file_id") if isinstance(reference, dict) else reference):
                    files = []
                if len(files) != 1 and not reveal:
                    differing[key] = "没有交付约定的工作簿"
                    continue
                if len(files) != 1:
                    problems.append((undelivered(key, actual, result["files"]), key, "invalid_material"))
                    continue
                data = download_field(key, files[0])
                if data is None:
                    continue
                try:
                    cells = verify_signed(
                        data, files[0]["name"], value["$workbook"], reveal=reveal
                    )
                except Invalid as wrong:
                    if wrong.details["code"] != "invalid_material":
                        raise
                    if not reveal:
                        differing[key] = wrong.details["message"]
                        continue
                    problems.append((str(wrong), wrong.details["location"], wrong.details["code"]))
                    continue
                if bound is not None:
                    observed = digest(data)
                    if bound != "trial" and bound != observed:
                        problems.append((f"H2 工作簿 {key} 下载件摘要与签署不同，请核对实际文件与生成来源", key, "invalid_material"))
                        continue
                    result.setdefault("workbook_products", {})[key] = files[0]
                    if capture is not None:
                        destination = capture / observed
                        if not destination.exists():
                            with destination.open("xb") as out:
                                out.write(data)
                actual[key] = value
                result.setdefault("signed_workbooks", []).append(
                    {"field": key, "sha256": files[0]["sha256"], "verified_cells": cells}
                )
            elif key not in actual or json.dumps(actual[key], sort_keys=True) != json.dumps(
                value, sort_keys=True
            ):
                if not reveal:
                    differing[key] = (
                        quality.differing_cells(value, actual[key])
                        if key in actual
                        else "结果没有这个字段"
                    )
                    continue
                problems.append((mismatch(key, value, actual), key, "invalid_material"))
        if problems:
            raise Invalid("；".join(message for message, _, _ in problems), *problems[0][1:])
        return actual

    def compare_table(self, request_id, row, described, expected, downloads):
        """Note for the reviewer whether each delivered workbook repeats the
        signed result table. Only a signed `$workbook` decides."""
        layout = page_layout(described, row["result"])
        rows = expected.get(layout["table"])
        if not isinstance(rows, list):
            return
        labels = ((described.get("ui") or {}).get("result") or {}).get("labels") or {}
        for check in downloads:
            if check["stage"] != "final":
                continue
            file = next(f for f in row["files"] if f["sha256"] == check["sha256"])
            data = self.download(request_id, file)
            check["signed_table"] = follows_table(data, file["name"], rows, labels)

    def answer(self, admin, request_id, task, response):
        """Give the signed answer to this interaction, as its role."""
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
            sha256=(task.get("data") or {}).get("sha256"),
        )
        if responder is not self:
            self.operations.extend(responder.operations)

    def observe(self, row, sample, described, response, with_page):
        """Evidence of one interaction, taken before it is answered."""
        task = row["interaction"]
        # Before an answer there is no result; the signed one has its shape.
        layout, data = page_layout(described, sample["expected"]), task.get("data") or {}
        if not isinstance(data.get(layout["rows"]), list):
            return None
        trace = {
            "action": response["action"],
            "role": task["role"],
            "interaction_id": task["interaction_id"],
            "empty_corrections": not changes_values(response),
            "rows_match_expected": data[layout["rows"]]
            == sample["expected"].get(layout["table"]),
            "cells": len(data["cells"]) if isinstance(data.get("cells"), list) else None,
            "pending": len(pending_cells(data, layout))
            if isinstance(data.get(layout["keys"], data.get("keys")), list)
            else None,
        }
        view = page_review.review_page(row, sample, described) if with_page else None
        if view:
            trace["workbench"] = view
        return trace

    def next_response(self, replies, task):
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
        return response

    def resume(self, recover, args, created, row):
        """Restart the Host while this request waits. The same request, not a
        new one, must still be there with the same question."""
        admin = recover()
        again = self.call("submit", **args)
        saved = self.call("get", request_id=created["request_id"])
        kept = ("status", "digest", "input", "files")
        asked = ("interaction_id", "role", "actions", "data", "schema")
        require(
            again == created
            and all(saved.get(k) == row.get(k) for k in kept)
            and all(
                (saved.get("interaction") or {}).get(k) == row["interaction"].get(k)
                for k in asked
            ),
            "重启后没有恢复同一个请求，或待确认的内容发生变化",
        )
        return admin, saved

    def exercise(
        self,
        admin,
        sample,
        capture,
        first=None,
        *,
        timeout=_STALL_SECONDS,
        recover=None,
        page=False,
        policy=None,
    ):
        """Run one case. `recover` restarts the Host once while the request waits
        for a person, `page` checks the standard page, and `policy` leaves the
        uncertain cells of a hold-out case to the signed quality policy."""
        self.operations = []
        reveal = sample["kind"] != "holdout"
        described = self.call("describe")
        require(described["id"] == self.scope["service"], "隔离服务目录不匹配")
        # A signed answer requires an interaction even on a dual-mode service.
        args = {
            "request_key": uuid4().hex,
            "input": sample["input"],
            "files": [self.upload(f) for f in sample.get("files", [])],
            "interaction_mode": trial_mode(sample, described.get("modes") or ["none"]),
        }
        created = self.call("submit", **args)
        require(
            self.call("submit", **args) == created and created["digest"] == self.target,
            "试装请求未绑定原候选或重放不一致",
        )
        request_id = created["request_id"]
        interactions, downloads, asked = [], [], []
        layout = page_layout(described)
        replies = list(sample.get("responses", []))
        resumed = False
        patience = Patience(timeout)
        while True:
            beat()
            row = self.call("get", request_id=request_id)
            if row["status"] in ("failed", "completed", "blocked", "cancelled"):
                break
            if row["status"] == "waiting_interaction":
                self.verify_downloads(request_id, row, "draft", downloads)
                cells = page_cell_problems(
                    row["interaction"].get("data"), len(sample.get("files", [])),
                    layout["rows"], (layout["keys"], "cells", "keys"),
                )
                require(not cells, "试装交互的图片或单元格定位不符：" + "；".join(cells[:3]))
                response = self.next_response(replies, row["interaction"])
                if recover and not resumed:
                    admin, row = self.resume(recover, args, created, row)
                    resumed = True
                asked.append(row["interaction"].get("data") or {})
                trace = self.observe(row, sample, described, response, page)
                if trace:
                    interactions.append(trace)
                self.answer(admin, request_id, row["interaction"], response)
            patience.check(row, request_id)
            time.sleep(0.15)
        require_available(row, request_id)
        if sample["kind"] != "negative":
            # Say why it stopped before noting that an answer was left over.
            require(
                row["status"] == "completed" and isinstance(row["result"], dict),
                "服务未成功交付：" + outcome(row, sample),
                request_id,
            )
        # A service that asks about unclear values only does not ask about a clear
        # one. Then a confirmation that changes nothing may be left over, as in the
        # first order; the result is still compared with every signed value. With a
        # policy the service may be surer than the signed answers assumed.
        require(
            policy is not None or not any(changes_values(reply) for reply in replies),
            "服务没有提问就结束了，已签的更正没有用到",
        )
        require(
            row["digest"] == self.target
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
        if resumed:
            evidence["resumed_after_restart"] = True
        if replies:
            evidence["unasked"] = len(replies)
        if sample["kind"] == "negative":
            require(
                row["status"] == "failed"
                and not row.get("result")
                and not any(f["kind"] == "final" for f in row["files"])
                and refused_as_signed(row["error"]["message"], sample),
                "反例未按约定拒绝：" + outcome(row, sample),
            )
            evidence["reason"] = row["error"]["message"]
            return evidence
        expected = dict(sample["expected"])
        # A file ID is allocated on each run. Only a public, matching
        # trial can supply a digest for the next two independent gates.
        workbook_digests = {}
        if first is not None:
            if first.get("files"):
                for field, value in expected.items():
                    if not isinstance(value, dict) or "$workbook" not in value:
                        continue
                    signed = first["expected"].get(field, {})
                    source = first.get("workbook_sources", {}).get(field, {})
                    if not source:
                        continue
                    if source.get("kind") == "trial":
                        workbook_digests[field] = "trial"
                    elif isinstance(signed, dict) and "$sha256" in signed:
                        workbook_digests[field] = signed["$sha256"]
            else:
                evidence.update(first_expectation(row, first, expected))
        layout = page_layout(described, row["result"])
        cells = page_cell_problems(
            row["result"], len(sample.get("files", [])), layout["table"], (layout["confidence"],)
        )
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
        measured = quality.annotations(described, row["result"]) if policy is not None else ()
        differing = None if reveal else {}
        evidence["actual"] = self.collect(
            request_id, row, expected, capture, differing=differing, measured=measured,
            workbook_digests=workbook_digests,
        )
        self.verify_downloads(request_id, row, "final", downloads)
        if row.get("workbook_products"):
            evidence["workbook_products"] = row["workbook_products"]
            dynamic = {
                field: row["workbook_products"][field]["sha256"]
                for field, value in workbook_digests.items() if value == "trial"
            }
            if dynamic:
                evidence["first_files"] = dynamic
        if policy is not None:
            # `collect` compared these as signed; the policy judges the rest.
            evidence["exact_fields"] = sorted(key for key in expected if key not in measured)
            evidence["quality"] = quality.evaluate(
                expected, row["result"], described, asked, differing
            )
            evidence["passed"] = (
                evidence["quality"]["matched"] == evidence["quality"]["fields"]
                and not evidence["quality"]["unflagged_errors"]
            )
        else:
            self.compare_table(request_id, row, described, expected, downloads)
        if differing:
            quality.refuse_differing(differing)
        if downloads or row.get("signed_workbooks"):
            evidence["workbooks"] = [
                *downloads,
                *({"stage": "final", "basis": "signed", **w} for w in row.get("signed_workbooks", [])),
            ]
        if page and (form := page_review.review_form(row, sample, described)):
            evidence["page_form"] = form
        return evidence


def first_expectation(row, first, expected):
    """Merge what the first order signs into the matching public case."""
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
    for key, sha in extra.items():
        value = {"$sha256": sha}
        require(
            key not in expected or expected[key] == value,
            "首单文件与公开正例的预期不一致",
            key,
        )
        expected[key] = value
    return {"first_files": extra} if extra else {}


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


def validate_workbook_sources(verification, service):
    first = verification.get("first")
    if not first or "workbook_sources" not in first:
        return
    sources = first["workbook_sources"]
    require(isinstance(sources, dict) and sources, "首单工作簿来源须按字段填写", "workbook_sources")
    cases = verification["cases"]
    for field, source in sources.items():
        place = f"workbook_sources.{field}"
        require(isinstance(source, dict), "首单工作簿来源须是对象", place)
        index = source.get("case_index")
        require(type(index) is int and 0 <= index < len(cases), "公开正例位置无效，请重新绑定", place)
        sample = cases[index]
        expected = sample["expected"].get(field)
        require(
            source.get("kind") in ("generated", "trial")
            and source.get("service") == verification["service"]
            and source.get("version") == verification["version"]
            and upload_identity(first) and same_first_sample(first, sample, service)
            and isinstance(expected, dict) and "$workbook" in expected,
            "首单与公开正例的服务、输入、附件、作答或工作簿字段不符，请重新绑定", place,
        )
        if source["kind"] == "generated":
            signed = first["expected"].get(field)
            require(isinstance(signed, dict) and valid_sha(signed.get("$sha256")),
                    "缺少签署的工作簿摘要，请补取生成依据", place)
        else:
            require(field not in first["expected"],
                    "首单字段已有签署预期，请重新绑定工作簿来源", place)


def run_services(admin, manifest, verification, archive_digest, epoch, capture):
    domain = manifest["id"]
    primary = (verification["service"], verification["version"])
    contracts = {(s["id"], s["version"]): s for s in manifest.get("services", [])}
    validate_workbook_sources(verification, contracts.get(primary, {}))
    businesses = [
        b for b in manifest["businesses"] if b["id"] == verification["business_id"]
    ]
    require(
        len(businesses) == 1
        and {"id": primary[0], "version": primary[1]} in businesses[0]["services"],
        "候选未绑定本次业务和服务",
    )
    if verification.get("page") == "platform":
        # The Host adds `page` when the signed contract has a platform page
        # (`frontend` internal or workbench). A design cannot state it.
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
    policy = verification.get("quality_policy")
    page = verification.get("page") == "platform"
    page_cases = 0
    resumable = hasattr(admin, "restart")
    restarted = False

    def restart():
        nonlocal admin
        admin = admin.restart()
        for client in services.values():
            client.origin = admin.origin
        return admin

    def resume():
        nonlocal resumable
        resumable = False
        return restart()

    for pos, sample in enumerate(verification["cases"]):
        entry = sample.get("entry", verification)
        key = (entry["service"], entry["version"])
        if key not in services:
            scope = {"project_id": project, "service": key[0], "version": key[1]}
            published = admin.call("service.publish", **scope, enabled=True)
            require(published["digest"] == archive_digest, "试装发布的版本不符")
            services[key] = ServiceClient(admin, archive_digest, scope)
        first = verification.get("first")
        same = key == primary and same_first_sample(first, sample, contracts.get(key, {}))
        if same and first.get("workbook_sources"):
            first = {**first, "workbook_sources": {
                field: source for field, source in first["workbook_sources"].items()
                if source["case_index"] == pos
            }}
        # The page is part of what the developer delivers against, so public
        # cases prove it; a hold-out case is only measured.
        with_page = page and key == primary and sample["kind"] in ("positive", "regression")
        try:
            cases.append(
                services[key].exercise(
                    admin, sample, capture, first if same else None,
                    timeout=stall_seconds(manifest, key, len(sample.get("files", []))),
                    recover=resume if resumable and sample["kind"] == "positive" else None,
                    page=with_page,
                    policy=policy if sample["kind"] == "holdout" else None,
                )
            )
            page_cases += with_page
            # A service that declares persistent writes must find them again in a
            # fresh process. Once per trial, before a later case of that service.
            if (sample["kind"] == "positive" and hasattr(admin, "restart") and not restarted
                    and keeps_state(manifest, key)
                    and any((later.get("entry", verification)["service"],
                             later.get("entry", verification)["version"]) == key
                            for later in verification["cases"][pos + 1:])):
                previous = cases[-1]
                before = services[key].call("get", request_id=previous["request_id"])
                restart()
                restarted = True
                saved = services[key].call("get", request_id=previous["request_id"])
                require(saved["status"] == "completed" and saved["digest"] == archive_digest
                        and saved["result"] == before["result"],
                        "重启后无法核对原请求或其结果")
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
    trial = {
        "kind": "service",
        "service": primary[0],
        "version": primary[1],
        "business_id": verification["business_id"],
        "project": project,
        "archive_sha256": archive_digest,
        "digest": archive_digest,
        "cases": cases,
        "passed": True,
    }
    # A hold-out run has no public case to try them with; it only measures.
    if any(case["kind"] not in ("negative", "holdout") for case in cases):
        from service_scenarios import run_scenarios

        trial["scenarios"] = run_scenarios(
            admin, manifest, verification, archive_digest, epoch, cases
        )
    if policy is not None and any(case["kind"] == "holdout" for case in cases):
        trial["quality"] = quality.summary(
            policy, [case["quality"] for case in cases if case["kind"] == "holdout"]
        )
        trial["passed"] = trial["quality"]["passed"]
    if page_cases:
        trial["page"] = (
            {"status": "verified", "passed": True, "cases": page_cases}
            if page_review.configured()
            else page_review.not_verified()
        )
    return {
        "domain": {"id": domain, "version": manifest["version"]},
        "defaults": {},
        "retained": [],
        "archive_sha256": archive_digest,
        "dependencies": manifest["requires"],
        "services": manifest["services"],
        "businesses": manifest["businesses"],
        "trial": trial,
    }
