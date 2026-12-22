"""When an OCR engine gave no answer, the call failed; it did not read a blank.

A region that no engine could read because the engines were down, timed out or
refused the request must never look like an empty field to the service."""

import socket
import urllib.error

from inputs import Invalid

CODE = "dependency_unavailable"

# The engine gave no answer at all.
_UNREACHED = {
    "engine_unavailable": "引擎不可用",
    "engine_failed": "引擎运行失败",
    "connection_refused": "连接被拒绝",
    "connection_failed": "连接失败",
    "timeout": "响应超时",
    "deadline_exceeded": "本次调用的时间已用完",
}
# The engine answered with something that is not a reading.
_UNUSABLE = "invalid_response"
_HTTP = {401: "凭据无效", 403: "没有权限", 404: "服务或模型不存在", 429: "请求过多"}
# No request left this machine, so a metered provider cannot have charged for it.
_NOT_SENT = {
    "engine_unavailable",
    "connection_refused",
    "deadline_exceeded",
    "budget_exceeded",
}


class EngineFailed(Exception):
    """A local engine did not run; its message carries no document content."""


def network_reason(failure):
    """Why an engine reached over HTTP gave no answer."""
    if isinstance(failure, urllib.error.HTTPError):
        return f"http_{failure.code}"
    cause = failure.reason if isinstance(failure, urllib.error.URLError) else failure
    if isinstance(cause, TimeoutError):
        return "timeout"
    if isinstance(cause, (ConnectionRefusedError, socket.gaierror)):
        return "connection_refused"
    return "connection_failed"


def unreached(reason):
    return reason in _UNREACHED or str(reason).startswith("http_")


def _described(reason):
    if reason.startswith("http_"):
        status = int(reason.removeprefix("http_"))
        return f"返回 HTTP {status}" + (f"（{_HTTP[status]}）" if status in _HTTP else "")
    return _UNREACHED.get(reason, "返回的内容不是识别结果")


def _recovery(attempt):
    kind = attempt["engine"]
    if kind == "local_model":
        return f"启动本机模型服务，并确认已安装模型 {attempt['model']}"
    if kind == "apple_vision":
        return "在 macOS 上安装可用的 Swift 与 Vision"
    if kind == "tesseract":
        return "安装 Tesseract 及英文语言包"
    return "确认该识别服务在运行，且网络、凭据和额度可用"


def _named(attempt):
    return " ".join(v for v in (attempt.get("provider"), attempt.get("model")) if v)


def was_sent(page):
    """Whether any request may have reached a provider that charges."""
    return any(
        a["engine"] in ("ocr_model", "vision_llm") and a["reason"] not in _NOT_SENT
        for a in page["attempts"]
    )


def unread_attempts(page):
    """The attempts behind each region no engine answered for. Empty when the
    page was read (possibly as blank) or was only skipped by its budget."""
    unread = [
        [a for a in page["attempts"] if a["key"] == region["key"]]
        for region in page["regions"]
        if not region["candidates"]
    ]
    missed = [
        attempts for attempts in unread if any(unreached(a["reason"]) for a in attempts)
    ]
    if not missed and len(unread) == len(page["regions"]):
        missed = [
            attempts
            for attempts in unread
            if any(a["reason"] == _UNUSABLE for a in attempts)
        ]
    return missed


def require_read(page, *, sent=False):
    """Fail the whole call when a region got no answer from any engine."""
    causes = {}
    for attempt in (a for group in unread_attempts(page) for a in group):
        reason = attempt["reason"]
        if unreached(reason) or reason == _UNUSABLE:
            causes.setdefault((_named(attempt), reason), attempt)
    if not causes:
        return
    failures = "；".join(f"{name}{_described(reason)}" for name, reason in causes)
    recovery = "；".join(dict.fromkeys(_recovery(a) for a in causes.values()))
    failure = Invalid(
        f"识别引擎没有返回结果：{failures}。本次识别未产生任何结果。请{recovery}，然后重试",
        code=CODE,
    )
    failure.details.update(
        dependency="ocr",
        engines=[
            {"engine": attempt["engine"], "name": name, "reason": reason}
            for (name, reason), attempt in causes.items()
        ],
        sent=sent or was_sent(page),
    )
    raise failure
