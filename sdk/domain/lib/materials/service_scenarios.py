"""What no signed public case can state: a cancellation at an exact step, a dependency that is
away, somebody else's access, a file that is not what its name says.

They follow from the installed contract and from what the public cases really did, and run in
the trial's own Host after those cases, each in a project of its own. They judge what holds
for every service. Whether a number may stay unused, or how a refusal is worded, is for the
signed clauses, so the values before and after are part of the record.

`trial_scenarios` in schemas/service-acceptance-rules.json lists the same rows for people."""

import io
import json
import os
import time
from uuid import uuid4

from inputs import Invalid, digest, get_input
from progress import beat
from workbook_check import workbook_rows
from service_trial import Patience, ServiceClient, refused_code, stall_seconds, trial_mode

TITLES = {
    "repeat": "同一输入再次办理",
    "cancel_before_write": "业务写入前取消",
    "cancel_before_delivery": "交付前取消",
    "cancel_while_waiting": "待确认时取消",
    "file_not_stored": "交付文件无法保存",
    "recognition_unavailable": "识别引擎没有应答",
    "other_subject": "他人访问",
    "disguised_upload": "伪装的上传文件",
    "damaged_upload": "损坏的图片",
    "unaccepted_type": "契约没有列出的文件类型",
}
DELIVERY, PLATFORM = "delivery", "platform"
_ENDED = ("completed", "failed", "cancelled", "blocked")
_WRITES = ("intake", "start", "track", "state_put")
_DENIED = "permission_denied"


class NotApplicable(Exception):
    """The contract, or what the public cases did, gives this scenario nothing to try."""


class Record:
    """One scenario as the reviewer and the delegating side read it."""

    def __init__(self, name):
        self.row = {"id": name, "title": TITLES[name], "requests": [], "state": {}, "checks": []}

    def sample(self, sample, mode):
        self.row["input"] = sample["input"]
        self.row["files"] = [file_name(f) for f in sample.get("files", [])]
        self.row["interaction_mode"] = mode

    def request(self, role, row):
        """A request as it stood at that moment, with the plain values of its result."""
        result = row.get("result") if isinstance(row.get("result"), dict) else {}
        error = row.get("error") or row.get("last_step_error")
        self.row["requests"].append({
            "role": role,
            "request_id": row["request_id"],
            "status": row["status"],
            "error": {k: error[k] for k in ("code", "handler_code", "message", "retryable") if k in error}
            if isinstance(error, dict) else None,
            "result": {k: v for k, v in result.items() if not isinstance(v, (dict, list))},
            "files": [{"name": f["name"], "kind": f["kind"]} for f in row.get("files", [])],
        })

    def state(self, moment, entities):
        self.row["state"][moment] = entities

    def check(self, what, held, observed, owner):
        self.row["checks"].append(
            {"check": what, "passed": bool(held), "observed": observed, "owner": owner}
        )

    def settled(self):
        failed = [c for c in self.row["checks"] if not c["passed"]]
        self.row["status"] = "failed" if failed else "passed"
        if failed:
            # What the platform got wrong here may be all that the next request suffers from.
            self.row["owner"] = PLATFORM if any(c["owner"] == PLATFORM for c in failed) else DELIVERY
            self.row["reason"] = "；".join(f"{c['check']}，实际：{shown(c['observed'])}" for c in failed)
        else:
            self.row["reason"] = "；".join(c["check"] for c in self.row["checks"])
        return self.row

    def spared(self, reason):
        return {"id": self.row["id"], "title": self.row["title"], "status": "not_applicable", "reason": reason}


def shown(value):
    return value if isinstance(value, str) else json.dumps(value, ensure_ascii=False, sort_keys=True)


def file_name(material):
    return {key: material[key] for key in ("name", "sha256") if key in material}


def finals(row):
    return [f for f in row.get("files", []) if f["kind"] == "final"]


def revisions(entities):
    """How often each record was written. The keys of some records differ in every project."""
    return sorted((e["type_ref"], e["revision"]) for e in entities)


def refused_by_service(row):
    """The service said no itself. A step that broke on the platform's rules did not."""
    error = row.get("error") or {}
    return row["status"] == "failed" and (
        error.get("code") == "domain_service_rejected" or bool(error.get("handler_code"))
    )


def accepts(entries, media_type, suffix):
    family = media_type.split("/")[0] + "/*"
    stated = {str(entry).strip().lower() for entry in entries}
    if suffix == ".jpg" and stated & {".jpeg", "jpeg"}:
        return True
    return bool(stated & {media_type, family, "*/*", "*", suffix, suffix[1:]})


def picture(sample, kind):
    """A sound file of another type. It shows the submitted page where that is an image."""
    from PIL import Image

    try:
        with Image.open(io.BytesIO(get_input(sample["files"][0])[1])) as source:
            page = source.convert("RGB")
    except (OSError, Invalid, LookupError):
        page = Image.new("RGB", (64, 64), "white")
    out = io.BytesIO()
    page.save(out, kind)
    return out.getvalue()


def shows(content):
    """Whether an image can be read to its end."""
    from PIL import Image

    try:
        with Image.open(io.BytesIO(content)) as image:
            image.load()
    except (OSError, SyntaxError):
        return False
    return True


def cut(content):
    """The start of an image, without enough of it to show the picture. Its first bytes, all
    that tells its type, stay as they are."""
    size = len(content) // 2
    while shows(content[:size]):
        size //= 2
    return content[:size]


class Desk:
    """One project that starts at zero, with its requester."""

    def __init__(self, bench, title):
        self.bench, admin = bench, bench.admin
        self.project = admin.call(
            "domain.project.create", epoch=bench.epoch, domain_id=bench.domain,
            title="平台场景：" + title, command_id=uuid4().hex,
        )["id"]
        self.scope = {"project_id": self.project, "service": bench.key[0], "version": bench.key[1]}
        admin.call("service.publish", **self.scope, enabled=True)
        self.client = ServiceClient(admin, bench.digest, self.scope)

    def state(self):
        types, found, after = self.bench.types, [], None
        while types:
            page = self.bench.admin.call(
                "query.domain.entities", project_id=self.project, epoch=self.bench.epoch,
                types=types, limit=100, **({"after": after} if after else {}),
            )
            found += [{k: r.get(k) for k in ("type_ref", "id", "revision", "data")} for r in page["records"]]
            after = page.get("next_after")
            if not after:
                break
        return sorted(found, key=lambda r: (r["type_ref"], r["id"]))

    def submit(self, sample, files=None):
        client = self.client
        if files is None:
            files = [client.upload(f) for f in sample.get("files", [])]
        return client.call(
            "submit", request_key=uuid4().hex, input=sample["input"], files=files,
            interaction_mode=self.bench.mode(sample),
        )["request_id"]

    def get(self, request_id):
        return self.client.call("get", request_id=request_id)

    def follow(self, request_id, sample, reached=lambda row: False, expected=None):
        """Drive a request with the signed answers until it ends, asks something nobody signed,
        or `reached` what the caller waits for."""
        replies = list(sample.get("responses", []))
        patience = Patience(self.bench.seconds(sample), expected)
        while True:
            beat()
            row = self.get(request_id)
            if row["status"] in _ENDED or reached(row):
                return row
            if row["status"] == "waiting_interaction":
                if not replies:
                    return row
                task = row["interaction"]
                self.client.answer(self.bench.admin, request_id, task, self.client.next_response(replies, task))
            patience.check(row, request_id)
            time.sleep(0.05)

    def cancel(self, request_id):
        self.client.call("cancel", request_id=request_id, command_id=uuid4().hex, reason="隔离试装：平台场景")

    def closed(self, request_id, sample):
        """A request that was cancelled, once everything it had started has ended."""
        return self.follow(request_id, {**sample, "responses": []})

    def fetch(self, request_id, file, client=None):
        """None when the file can be read, else the code it was refused with."""
        return refusal(lambda: (client or self.client).download(request_id, file))


def refusal(call):
    """None when the call was carried out, else the Host's code for refusing it."""
    try:
        call()
    except Invalid as error:
        code = refused_code(error)
        if code is None:
            raise
        return code
    return None


class Bench:
    """The candidate under trial and what its public cases showed about it."""

    def __init__(self, admin, manifest, verification, digest_, epoch, cases):
        self.admin, self.digest, self.epoch = admin, digest_, epoch
        self.domain, self.manifest = manifest["id"], manifest
        self.key = (verification["service"], verification["version"])
        self.contract = next(s for s in manifest["services"] if (s["id"], s["version"]) == self.key)
        operations = self.contract.get("operations") or {}
        self.writes = any(op.get("effect") in _WRITES for op in operations.values())
        self.types = sorted({
            op["fixed"]["type_ref"] for op in operations.values() if (op.get("fixed") or {}).get("type_ref")
        })
        # The first case that delivers. Nothing was written before it, so its signed
        # values are what any first request of a project has to deliver.
        self.public = [
            (sample, row) for sample, row in zip(verification["cases"], cases)
            if sample["kind"] not in ("negative", "holdout")
            and (sample.get("entry", verification)["service"], sample.get("entry", verification)["version"]) == self.key
        ]
        self.base = self.public[0][0] if self.public else None
        self._first = None
        self.again = None
        self.waited = None

    def mode(self, sample):
        return trial_mode(sample, self.contract.get("modes") or ["none"])

    def seconds(self, sample):
        return stall_seconds(self.manifest, self.key, len(sample.get("files", [])))

    def control(self, **asked):
        """What the trial Host does to the next step of its kind; nothing without arguments."""
        path = self.admin.control
        path.with_name(path.name + ".held").unlink(missing_ok=True)
        draft = path.with_name(path.name + ".new")
        draft.write_text(json.dumps(asked))
        os.replace(draft, path)

    def held(self, request_id):
        try:
            named = json.loads(self.admin.control.with_name(self.admin.control.name + ".held").read_text())
        except (OSError, ValueError):
            return False
        return named["request_id"] == request_id

    def first(self):
        """The base case as the first request of a project, delivered once."""
        if self._first is None:
            desk = Desk(self, "首件")
            before = desk.state()
            request_id = self.delivered(desk)
            self._first = (desk, before, desk.get(request_id), desk.state())
        return self._first

    def delivered(self, desk):
        """Run the base case with every signed check; an `Invalid` says what differs."""
        return desk.client.exercise(
            self.admin, self.base, None, timeout=self.seconds(self.base)
        )["request_id"]


def next_as_signed(bench, desk, record, wrote=False):
    """A request that delivered nothing changes nothing for the next one, so the next is
    what the signed case states for a first request. `wrote`: this one had stored something
    before it stopped. That alone is no defect, a number it used up is."""
    late = "（文件生成之前已经写入业务状态，应先生成交付文件再写入）" if wrote else ""
    try:
        request_id = bench.delivered(desk)
    except Invalid as error:
        if error.details["code"] != "invalid_material":
            raise
        record.check("下一件按已签预期交付" + late, False, error.details["message"], DELIVERY)
        record.state("after_next", desk.state())
        return
    row, state = desk.get(request_id), desk.state()
    record.request("next", row)
    record.state("after_next", state)
    record.check("下一件按已签预期交付", True, row["status"], DELIVERY)
    handed_over(desk, record, row)
    signed = bench.first()[3]
    if not wrote:
        record.check(
            "下一件之后的业务状态与直接办理一件相同", revisions(state) == revisions(signed),
            {"now": revisions(state), "direct": revisions(signed)}, DELIVERY,
        )


def handed_over(desk, record, row):
    """The requester takes the delivered files, each read back where it is a workbook. Without
    it the record names the files of the next order and proves none of them."""
    if row["status"] != "completed" or not finals(row):
        return
    result = row["result"] if isinstance(row.get("result"), dict) else {}
    seen, held = {}, True
    for file in finals(row):
        fact = {"file_id": file["file_id"], "fields": [
            k for k, v in result.items() if (v.get("file_id") if isinstance(v, dict) else v) == file["file_id"]
        ]}
        try:
            data = desk.client.download(row["request_id"], file)
            fact |= {"bytes": len(data), "sha256": digest(data)}
            if file["name"].lower().endswith(".xlsx"):
                fact["rows"] = workbook_rows(data, file["name"])
        except Invalid as error:
            held, fact["refused"] = False, error.details["message"]
        seen[file["name"]] = fact
    record.check("下一件的正式文件已由申请人下载并回读", held, seen, PLATFORM)


def withheld(desk, record, request_id, row, made):
    """Nothing of a cancelled request is offered to anybody."""
    record.check("请求结束为已取消", row["status"] == "cancelled", row["status"], PLATFORM)
    record.check("没有结果和正式文件", not row.get("result") and not finals(row),
                 [f["name"] for f in finals(row)], PLATFORM)
    listed = desk.client.call("files", request_id=request_id)["items"]
    offered = [f["name"] for f in listed if f["kind"] != "input"]
    record.check("未交付的文件不列出", not offered, offered, PLATFORM)
    if made:
        codes = {f["name"]: desk.fetch(request_id, f) or "可以下载" for f in made}
        record.check("未交付的文件不能下载", all(c == _DENIED for c in codes.values()), codes, PLATFORM)


def unreached(row):
    """The base case took another way this time. One that broke down is a finding."""
    if row["status"] in ("failed", "blocked"):
        raise Invalid("请求提前失败：" + str((row.get("error") or {}).get("message") or row["status"]), row["request_id"])
    raise NotApplicable(f"用例这次没有走到这一步，状态 {row['status']}")


def made_so_far(row):
    return [f for f in row.get("files", []) if f["kind"] != "input"]


def repeat(bench, record):
    if not bench.writes:
        raise NotApplicable("契约没有声明业务写入，两次办理互不影响")
    desk, before, first, state = bench.first()
    record.request("first", first)
    second = desk.follow(desk.submit(bench.base), bench.base)
    after = desk.state()
    record.request("second", second)
    record.state("before", before)
    record.state("after_first", state)
    record.state("after_second", after)
    bench.again = (second["status"], after)
    asked = second["status"] == "waiting_interaction"
    if asked:
        desk.cancel(second["request_id"])
        desk.closed(second["request_id"], bench.base)
    refused = refused_by_service(second)
    observed = second["status"]
    if second.get("error"):
        observed += "：" + str(second["error"].get("message") or second["error"].get("code"))
    record.check("第二件办结、转人确认或由服务明确拒绝",
                 second["status"] == "completed" or asked or refused, observed, DELIVERY)
    if refused:
        record.check("被拒绝的第二件没有写入和文件", after == state and not finals(second),
                     {"after": revisions(after), "files": [f["name"] for f in finals(second)]}, DELIVERY)
    kept = {(e["type_ref"], e["id"]): e["revision"] for e in after}
    lost = [e for e in state if kept.get((e["type_ref"], e["id"]), 0) < e["revision"]]
    record.check("首件写入的业务状态没有丢失", not lost, lost, PLATFORM)
    again = desk.get(first["request_id"])
    codes = {f["name"]: desk.fetch(first["request_id"], f) for f in finals(again)}
    record.check("首件的答复和文件不变",
                 again["result"] == first["result"] and finals(again) == finals(first) and not any(codes.values()),
                 {"same_result": again["result"] == first["result"], "download_refused": codes}, PLATFORM)


def cancelled_at(bench, record, moment):
    desk = Desk(bench, record.row["title"])
    before = desk.state()
    bench.control(hold=moment)
    request_id = desk.submit(bench.base)
    row = desk.follow(request_id, bench.base, lambda _: bench.held(request_id))
    if not bench.held(request_id):
        unreached(row)
    row, held = desk.get(request_id), desk.state()
    made = made_so_far(row)
    desk.cancel(request_id)
    bench.control()
    end = desk.closed(request_id, bench.base)
    after = desk.state()
    record.request("cancelled", end)
    record.state("before", before)
    record.state("when_cancelled", held)
    record.state("after", after)
    withheld(desk, record, request_id, end, made)
    return desk, before, held, after


def cancel_before_write(bench, record):
    if not bench.writes:
        raise NotApplicable("契约没有声明业务写入")
    desk, before, _, after = cancelled_at(bench, record, "write")
    record.check("业务状态与办理前相同", after == before, revisions(after), PLATFORM)
    next_as_signed(bench, desk, record)


def cancel_before_delivery(bench, record):
    desk, before, held, after = cancelled_at(bench, record, "delivery")
    record.check("取消没有改变已生效的业务写入", after == held, revisions(after), PLATFORM)
    if held == before:
        # Nothing was written yet: the service writes nothing, or writes with the completion itself.
        # Then the next request may not find a gap.
        next_as_signed(bench, desk, record)
        return
    # The write stands, as after a first request that was delivered.
    row = desk.follow(desk.submit(bench.base), bench.base)
    state = desk.state()
    record.request("next", row)
    record.state("after_next", state)
    handed_over(desk, record, row)
    if bench.again is None:
        return  # `repeat` found out that not even a first request is delivered, and says so.
    status, reference = bench.again
    record.check("下一件与正常办理的第二件一样结束", row["status"] == status,
                 {"next": row["status"], "second": status}, DELIVERY)
    record.check("下一件之后的业务状态与正常办理两件相同", revisions(state) == revisions(reference),
                 {"now": revisions(state), "two": revisions(reference)}, DELIVERY)


def cancel_while_waiting(bench, record):
    sample = next((s for s, row in bench.public if "service.respond" in row["operations"]), None)
    if sample is None:
        raise NotApplicable("没有公开用例走到待确认")
    record.sample(sample, bench.mode(sample))
    desk = Desk(bench, record.row["title"])
    before = desk.state()
    request_id = desk.submit(sample)
    row = desk.follow(request_id, sample, lambda r: r["status"] == "waiting_interaction")
    if row["status"] != "waiting_interaction":
        unreached(row)
    waiting, task = desk.state(), row["interaction"]
    answer = dict(
        request_id=request_id, interaction_id=task["interaction_id"], revision=task["revision"],
        action=task["actions"][0], answer=sample["responses"][0]["answer"],
        sha256=(task.get("data") or {}).get("sha256"),
    )
    stranger = other(desk)
    bench.waited = (row, {
        "service.get": refusal(lambda: stranger.call("get", request_id=request_id)),
        "service.respond": refusal(lambda: stranger.call("respond", command_id=uuid4().hex, **answer)),
        "service.cancel": refusal(lambda: stranger.call("cancel", request_id=request_id, command_id=uuid4().hex)),
    }, desk.get(request_id)["status"])
    desk.cancel(request_id)
    end = desk.closed(request_id, sample)
    after = desk.state()
    record.request("cancelled", end)
    record.state("before", before)
    record.state("when_cancelled", waiting)
    record.state("after", after)
    withheld(desk, record, request_id, end, made_so_far(row))
    record.check("取消没有改变业务状态", after == waiting, revisions(after), PLATFORM)
    late = refusal(lambda: desk.client.call("respond", command_id=uuid4().hex, **answer))
    record.check("取消后的答复被拒绝", late is not None, late or "已受理", PLATFORM)


def outage(bench, desk, record, sample, kind, code):
    """A request whose step cannot go on because its dependency is away."""
    before = desk.state()
    bench.control(fail=kind)
    request_id = desk.submit(sample)
    row = desk.follow(
        request_id, sample, lambda r: (r.get("last_step_error") or {}).get("code") == code, expected=code
    )
    state = desk.state()
    record.request("while_away", row)
    record.state("before", before)
    record.state("while_away", state)
    trouble = row.get("last_step_error") or {}
    if trouble.get("code") != code and (row.get("error") or {}).get("code") != code:
        unreached(row)
    record.check("请求没有办结，保持可重试", row["status"] == "running" and trouble.get("retryable") is True,
                 {"status": row["status"], "error": trouble or row.get("error")}, PLATFORM)
    record.check("没有结果和正式文件", not row.get("result") and not finals(row),
                 [f["name"] for f in finals(row)], PLATFORM)
    return request_id, row, before, state


def file_not_stored(bench, record):
    if not finals(bench.first()[2]):
        raise NotApplicable("基准用例没有交付文件")
    desk = Desk(bench, record.row["title"])
    request_id, row, before, state = outage(bench, desk, record, bench.base, "file", "storage")
    if row["status"] not in _ENDED:
        desk.cancel(request_id)
    bench.control()
    end = desk.closed(request_id, bench.base)
    after = desk.state()
    record.request("cancelled", end)
    record.state("after", after)
    record.check("文件无法保存之后没有再写入", after == state, revisions(after), PLATFORM)
    withheld(desk, record, request_id, end, made_so_far(row))
    next_as_signed(bench, desk, record, wrote=state != before)


def recognition_unavailable(bench, record):
    read = [s for s, row in bench.public if row.get("recognition")]
    if not read:
        raise NotApplicable("公开用例没有调用识别")
    sample = bench.base if any(s is bench.base for s in read) else read[0]
    record.sample(sample, bench.mode(sample))
    desk = Desk(bench, record.row["title"])
    code = "dependency_unavailable"
    request_id, _, before, state = outage(bench, desk, record, sample, "recognize", code)
    record.check("引擎没有应答时没有业务写入", state == before, revisions(state), DELIVERY)
    bench.control()
    row = desk.follow(request_id, sample, expected=code)
    record.request("recovered", row)
    record.state("after", desk.state())
    held, observed = row["status"] == "completed", row["status"]
    if held and sample is bench.base:
        try:
            desk.client.collect(request_id, row, sample["expected"], None)
        except Invalid as error:
            if error.details["code"] != "invalid_material":
                raise
            held, observed = False, error.details["message"]
    elif row.get("error"):
        observed = row["error"].get("message") or observed
    record.check("引擎恢复后同一请求办结", held, observed, DELIVERY)


def other(desk):
    return ServiceClient(desk.bench.admin, desk.bench.digest, desk.scope, subject="test-somebody-else")


def other_subject(bench, record):
    desk, _, row, _ = bench.first()
    request_id, stranger = row["request_id"], other(desk)
    record.request("completed", row)
    codes = {
        "service.get": refusal(lambda: stranger.call("get", request_id=request_id)),
        "service.files": refusal(lambda: stranger.call("files", request_id=request_id)),
        "service.cancel": refusal(lambda: stranger.call("cancel", request_id=request_id, command_id=uuid4().hex)),
        **{"下载 " + f["name"]: desk.fetch(request_id, f, stranger) for f in finals(row)},
    }
    listed = [r["request_id"] for r in stranger.call("list_requests")["items"]]
    if bench.waited:
        waiting, tried, status = bench.waited
        record.request("waiting", waiting)
        codes.update({"待确认 " + name: code for name, code in tried.items()})
        record.check("他人的操作没有改变待确认的请求", status == "waiting_interaction", status, PLATFORM)
    record.check("他人的读取、下载、答复和取消都被拒绝", all(c == _DENIED for c in codes.values()),
                 {name: code or "已受理" for name, code in codes.items()}, PLATFORM)
    record.check("他人的请求列表里没有这个请求", request_id not in listed, listed, PLATFORM)
    own = {f["name"]: desk.fetch(request_id, f) or "可以下载" for f in finals(row)}
    record.check("申请人可以读取和下载",
                 desk.get(request_id)["status"] == row["status"] and set(own.values()) <= {"可以下载"}, own, PLATFORM)


def disguised_upload(bench, record):
    if not bench.contract.get("max_files"):
        raise NotApplicable("服务不接收文件")
    desk = Desk(bench, record.row["title"])
    codes, record.row["files"] = {}, []
    for label, content in (
        ("文本改名为 .png", "this is not a picture".encode()),
        ("JPEG 改名为 .png", picture({"files": []}, "JPEG")),
    ):
        record.row["files"].append({"name": "disguised.png", "sha256": digest(content)})
        codes[label] = refusal(lambda: desk.client.upload_bytes("disguised.png", content)) or "已收下"
    record.check("以 invalid_material 拒收", set(codes.values()) == {"invalid_material"}, codes, PLATFORM)
    made = [r["request_id"] for r in desk.client.call("list_requests")["items"]]
    record.check("没有产生请求", not made, made, PLATFORM)


def damaged_upload(bench, record):
    whole = next((
        (sample, name, content)
        for sample, _ in bench.public for name, content in map(get_input, sample.get("files", []))
        if content.startswith((b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff"))
    ), None)
    if whole is None:
        raise NotApplicable("公开用例没有提交 PNG 或 JPEG 图片")
    sample, name, content = whole
    record.sample(sample, bench.mode(sample))
    desk, part, staged = Desk(bench, record.row["title"]), cut(content), []
    before = desk.state()
    record.row["files"] = [{"name": name, "sha256": digest(part), "size": len(part),
                            "cut_from": {"sha256": digest(content), "size": len(content)}}]

    def send():
        staged.extend(desk.client.stage(name, part))
        desk.client.commit(*staged)

    code = refusal(send)
    record.check("截断的图片以 invalid_material 拒收", code == "invalid_material", code or "已收下", PLATFORM)
    # Only the commit registers a material, so one that is refused again has registered none.
    again = refusal(lambda: desk.client.commit(*staged)) if staged else code
    record.check("没有登记材料", again is not None, again or "已登记", PLATFORM)
    made = [r["request_id"] for r in desk.client.call("list_requests")["items"]]
    after = desk.state()
    record.state("before", before)
    record.state("after", after)
    record.check("没有产生请求", not made, made, PLATFORM)
    record.check("业务状态不变", after == before, revisions(after), PLATFORM)
    next_as_signed(bench, desk, record)


def unaccepted_type(bench, record):
    accept = ((bench.contract.get("ui") or {}).get("files") or {}).get("accept")
    if not accept or not bench.base.get("files"):
        raise NotApplicable("契约没有写明接收的文件类型，或基准用例不带文件")
    other_type = next(
        ((kind, suffix) for media, suffix, kind in (
            ("image/jpeg", ".jpg", "JPEG"), ("image/png", ".png", "PNG"), ("application/pdf", ".pdf", "PDF"),
        ) if not accepts(accept, media, suffix)), None,
    )
    if other_type is None:
        raise NotApplicable("契约接收图片和 PDF，没有可以拿来试的其他类型")
    kind, suffix = other_type
    desk, name, content = Desk(bench, record.row["title"]), "other" + suffix, picture(bench.base, kind)
    before = desk.state()
    record.row["files"] = [{"name": name, "sha256": digest(content)}, *record.row["files"][1:]]
    files = [desk.client.upload_bytes(name, content), *(desk.client.upload(f) for f in bench.base["files"][1:])]
    row = desk.follow(desk.submit(bench.base, files), bench.base)
    after = desk.state()
    record.request("refused", row)
    record.state("before", before)
    record.state("after", after)
    record.check(f"契约只列出 {'、'.join(map(str, accept))}，提交 {name} 被服务拒绝", refused_by_service(row),
                 (row.get("error") or {}).get("message") or row["status"], DELIVERY)
    read = [f for f in row.get("trial_materials") or [] if f["operation"] == "recognize"]
    record.check("拒绝之前没有调用识别", not read, len(read), DELIVERY)
    record.check("没有写入和正式文件", after == before and not finals(row),
                 {"state": revisions(after), "files": [f["name"] for f in finals(row)]}, DELIVERY)


# In the order of the registry; a later one uses what an earlier one showed.
SCENARIOS = {
    "repeat": repeat,
    "cancel_before_write": cancel_before_write,
    "cancel_before_delivery": cancel_before_delivery,
    "cancel_while_waiting": cancel_while_waiting,
    "file_not_stored": file_not_stored,
    "recognition_unavailable": recognition_unavailable,
    "other_subject": other_subject,
    "disguised_upload": disguised_upload,
    "damaged_upload": damaged_upload,
    "unaccepted_type": unaccepted_type,
}


def run_scenarios(admin, manifest, verification, archive_digest, epoch, cases):
    """Every scenario with its verdict. A finding is recorded, not raised, so whoever fixes
    the package sees all of them at once. A trial that broke down raises as it always did."""
    bench = Bench(admin, manifest, verification, archive_digest, epoch, cases)
    rows = []
    for name, tried in SCENARIOS.items():
        record = Record(name)
        if bench.base is None:
            rows.append(record.spared("签署的服务没有公开正例或回归用例"))
            continue
        record.sample(bench.base, bench.mode(bench.base))
        record.row["service"], record.row["version"] = bench.key
        try:
            tried(bench, record)
        except NotApplicable as reason:
            rows.append(record.spared(str(reason)))
            continue
        except Invalid as error:
            if error.details["code"] != "invalid_material":
                raise
            record.check("场景按已签答复走完", False, error.details["message"], DELIVERY)
        finally:
            bench.control()
        rows.append(record.settled())
    return rows
