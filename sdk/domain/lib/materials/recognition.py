"""One engine call: crop the regions of a few images and read each of them."""

import os
import tempfile
import time

from engine_failures import EngineFailed, network_reason, require_read, was_sent
from inputs import Invalid, digest, require
from limits import RECOGNIZE, call_seconds
from ocr_engines import (
    _CONTEXT,
    _LOCAL,
    _MODEL_KIND,
    _MODELS,
    apple_vision,
    candidate,
    crops,
    engine_key,
    load_local_model,
    local_engine,
    model_engine,
    post_crop,
    profiles,
    tesseract,
)

# One failed region may be the region's fault; two in a row are the engine's.
_FAILURES_TO_STOP = 2
_SOURCE = (
    "provider",
    "model",
    "revision",
    "deployment",
    "model_ref",
    "harness_ref",
)


class Call:
    """What the regions of one engine call share."""

    def __init__(self, profile, usage, batch, first_material, first_region, seconds):
        self.profile = profile
        self.usage = usage
        self.batch = batch
        self.first_material = first_material
        self.first_region = first_region
        self.deadline = time.monotonic() + seconds
        self._engines = {}
        self._down = {}
        self._failures = {}

    def engine(self, provider):
        key = engine_key(provider)
        if key not in self._engines:
            if provider["kind"] in _LOCAL:
                self._engines[key] = local_engine(provider["kind"])
            elif provider["kind"] == _MODEL_KIND:
                self._engines[key] = load_local_model(
                    model_engine(_MODELS[key]), self.deadline
                )
        return self._engines.get(key, provider)

    def request_id(self, material, sequence, region):
        # The Host derives the same number when it reconciles a charge, so it
        # counts materials and regions over the whole request, not this call.
        return digest(
            f"{self.batch}/{self.first_material + material}/{sequence}"
            f"/{self.first_region + region}".encode()
        )

    def refusal(self, sequence, engine):
        """Why this engine is not asked for the next region, if it is not."""
        if not engine.get("available", True):
            return "engine_unavailable"
        if sequence in self._down:
            return self._down[sequence]
        if time.monotonic() >= self.deadline:
            return "deadline_exceeded"
        cost = engine.get("cost_micros", 0)
        if self.usage["reserved_micros"] + cost > self.usage["budget_micros"]:
            return "budget_exceeded"
        return None

    def heard(self, sequence, reason):
        """Stop asking an engine that has stopped answering."""
        silent = reason in ("timeout", "engine_failed")
        failures = self._failures.get(sequence, 0) + 1 if silent else 0
        self._failures[sequence] = failures
        if reason == "connection_refused" or failures >= _FAILURES_TO_STOP:
            self._down[sequence] = reason


def _quality(item, profile):
    """Why a reading still goes to the next engine, or None to accept it."""
    if not item["text"].strip():
        return "no_text"
    if item["confidence"] is None:
        return (
            "missing_confidence" if profile.get("review_missing_confidence") else None
        )
    low = item["confidence"] < profile.get("min_confidence", 0)
    return "low_confidence" if low else None


def _read(call, engine, path, receipt, prepared):
    """One region by one engine. Returns the raw reading."""
    kind = engine["kind"]
    if kind == "apple_vision":
        if prepared.get("error"):
            raise EngineFailed("Apple Vision")
        return prepared
    if kind == "tesseract":
        return tesseract(path)
    cost = engine.get("cost_micros", 0)
    call.usage["reserved_micros"] += cost
    receipt["reserved_micros"] = cost
    timeout = max(0.1, min(RECOGNIZE["region_seconds"], call.deadline - time.monotonic()))
    row, receipt["usage"] = post_crop(engine, path, receipt["request_id"], timeout)
    return row


def _attempt(call, sequence, engine, source, region, path, receipt, prepared):
    """Ask one engine for one region; keep its reading and return the reason
    the region goes on to the next engine."""
    reason = call.refusal(sequence, engine)
    if reason:
        return reason
    try:
        if isinstance(prepared, EngineFailed):
            raise prepared
        row = _read(call, engine, path, receipt, prepared)
        item = {
            **source,
            **candidate(row, engine["kind"]),
            "request_id": receipt["request_id"],
        }
    except EngineFailed:
        reason = "engine_failed"
    except OSError as failure:
        reason = network_reason(failure)
    except (ValueError, KeyError, TypeError, IndexError, AttributeError):
        reason = "invalid_response"
    else:
        region["candidates"].append(item)
        reason = _quality(item, call.profile)
    if prepared is None:
        call.heard(sequence, reason)
    return reason


def _prepared(call, sequence, engine, paths):
    """Vision reads all pending crops in one run; other engines take one each."""
    if engine["kind"] != "apple_vision" or call.refusal(sequence, engine):
        return [None] * len(paths)
    try:
        return apple_vision(paths)
    except EngineFailed as failure:
        return [failure] * len(paths)


def _choose(page):
    for region in page["regions"]:
        options = [item for item in region["candidates"] if item["text"].strip()]
        region["disagreement"] = len({v["text"] for v in options}) > 1
        # Keep all readings; the domain or human decides on conflicting values.
        if options:
            for field in (
                "text",
                "confidence",
                "confidence_source",
                "engine",
                "request_id",
            ):
                region[field] = options[0][field]
    actual = {row["engine"] for row in page["regions"] if row.get("engine")}
    page["engine"] = (
        next(iter(actual)) if len(actual) == 1 else "mixed" if actual else None
    )
    if not actual:
        page["error"] = "未能识别此页，请查看引擎回执、补充配置或人工录入"


def recognize_page(page, paths, call, material):
    regions = page["regions"]
    pending = list(range(len(regions)))
    for sequence, provider in enumerate(call.profile["engines"]):
        if not pending:
            break
        engine = call.engine(provider)
        source = {k: engine.get(k) for k in _SOURCE}
        if engine.get("extension"):
            source["extension"] = engine["extension"]
        source["engine"] = provider["kind"]
        started = time.monotonic()
        prepared = _prepared(call, sequence, engine, [paths[i] for i in pending])
        retry = []
        for offset, i in enumerate(pending):
            receipt = {
                **source,
                "request_id": call.request_id(material, sequence, i),
                "key": regions[i]["key"],
                "usage": {},
                "reserved_micros": 0,
            }
            page["attempts"].append(receipt)
            reason = _attempt(
                call,
                sequence,
                engine,
                source,
                regions[i],
                paths[i],
                receipt,
                prepared[offset],
            )
            receipt.update(
                reason=reason, elapsed_ms=round((time.monotonic() - started) * 1000)
            )
            started = time.monotonic()
            if reason:
                retry.append(i)
        pending = retry
    _choose(page)


def transcribe(images, regions, *, form_frame=None, batch=None):
    """`batch` places these images and regions in a larger request (see the
    Host's recognition batches); numbering and budget continue from there."""
    batch = batch or {}
    selected = _CONTEXT.get("selected", "local")
    profile = next((p for p in profiles() if p["id"] == selected), None)
    require(profile and profile["engines"], "OCR 配置不可用")
    require(
        form_frame is None
        or all(e["kind"] in (*_LOCAL, _MODEL_KIND) for e in profile["engines"]),
        "表格边框定位只支持本机识别引擎",
    )
    identity = _CONTEXT.get("batch_id") or digest(os.urandom(32))
    usage = {
        "budget_micros": profile.get("budget_micros", 0),
        "reserved_micros": batch.get("reserved_micros", 0),
    }
    call = Call(
        profile,
        usage,
        identity,
        batch.get("first_material", 0),
        batch.get("first_region", 0),
        call_seconds(len(images), len(regions)),
    )
    output = []
    for index, (name, data) in enumerate(images):
        page = {
            "name": name,
            "sha256": digest(data),
            "page": 1,
            "attempts": [],
            "regions": [
                {
                    **r,
                    "text": "",
                    "confidence": None,
                    "confidence_source": "unavailable",
                    "candidates": [],
                }
                for r in regions
            ],
        }
        with tempfile.TemporaryDirectory(prefix="devdesk-ocr-") as directory:
            try:
                paths, page["image"] = crops(
                    name, data, page["regions"], directory, form_frame
                )
            except (Invalid, OSError, ValueError) as error:
                # A tool that is missing or stuck says nothing about this image.
                if getattr(error, "details", {}).get("code") in (
                    "missing_dependency",
                    "dependency_unavailable",
                ):
                    raise
                page.update(error="无法识别此图片，请检查原件或人工录入", regions=[])
            else:
                recognize_page(page, paths, call, index)
        output.append(page)
        require_read(page, sent=any(was_sent(p) for p in output[:-1]))
    return {
        "materials": output,
        "usage": usage,
        "profile": selected,
        "policy_revision": _CONTEXT.get("policy_revision", "offline"),
        "batch_id": identity,
    }
