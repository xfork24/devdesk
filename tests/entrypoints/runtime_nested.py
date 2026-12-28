"""Delegated intake review on a fresh Pool with independently restarted workers."""

import base64
import hashlib
import json
import runpy
import uuid

from domain_runtime import ROOT, until
from runtime_pool import stop

CHILD = "intake-register.verify"


def package(out):
    target = out / "delegated-review.zip"
    build = runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"]
    build(target, delegated_review=True)
    return target


def rejected(pool, method, role, reason, **params):
    try:
        pool.rpc(method, role, **params)
    except AssertionError as exc:
        assert reason in str(exc), exc
        return
    raise AssertionError(f"{method} unexpectedly permitted")


def nested(pool):
    target = package(pool.root)
    digest = hashlib.sha256(target.read_bytes()).hexdigest()
    pool.cfg.update(
        digest=digest,
        packages={digest: str(target)},
        internal_services={CHILD: {"version": 1, "relay": ["reviewer"]}},
    )
    control = pool.start("control")
    a = pool.start("runtime")

    def submit(mode="interactive"):
        args = {
            "request_key": uuid.uuid4().hex,
            "input": {"title": "review title"},
            "interaction_mode": mode,
        }
        first = pool.rpc("submit", **args)
        assert pool.rpc("submit", **args) == first
        return first["request_id"]

    def question(rid):
        prompt = pool.wait(rid, "waiting_interaction")["interaction"]
        assert prompt["role"] == "reviewer"
        assert prompt["data"] == {"title": "review title"}
        return {
            "request_id": rid,
            "command_id": uuid.uuid4().hex,
            "action": "confirm",
            "interaction_id": prompt["interaction_id"],
            "revision": prompt["revision"],
            "answer": {},
        }

    rid = submit()
    cmd = question(rid)
    rejected(pool, "respond", "requester", "stale", **cmd)
    rejected(
        pool, "respond", "reviewer", "stale", **{**cmd, "revision": cmd["revision"] - 1}
    )
    stop(a)
    pool.start("control")
    stop(control)
    b = pool.start("runtime")
    ack = pool.rpc("respond", "reviewer", **cmd)
    assert pool.wait(rid, "completed")["result"] == {
        "confirmed": True,
        "title": "review title",
    }
    assert pool.rpc("respond", "reviewer", **cmd) == ack
    rejected(
        pool,
        "respond",
        "reviewer",
        "idempotency_conflict",
        **{**cmd, "answer": {"different": True}},
    )
    events = pool.archive(rid)["events"]
    kinds = [e["type"] for e in events]
    for kind in (
        "child.accepted",
        "child.question",
        "interaction.required",
        "interaction.resolved",
        "child.completed",
        "child.adopted",
        "request.completed",
    ):
        assert kinds.count(kind) == 1, kinds
    assert len({e["node"] for e in events if e["type"] == "request.started"}) == 2
    pending = events[kinds.index("interaction.required")]["checkpoint"]
    child = pending["child"]
    assert child["digest"] == digest and child["service"] == CHILD
    assert child["interaction"]["interaction_id"] != cmd["interaction_id"]
    assert events[-1]["checkpoint"]["child"]["adopted"]
    rejected(pool, "get", "requester", "denied", request_id=child["id"])

    other = submit()
    late = question(other)
    pool.rpc("cancel", request_id=other, command_id=uuid.uuid4().hex)
    rejected(pool, "respond", "reviewer", "stale", **late)
    archive = until(
        lambda: pool.rpc("archive", "admin", request_id=other).get("content_base64")
    )
    cancelled = json.loads(base64.b64decode(archive))["events"][-1]["checkpoint"]
    assert cancelled["status"] == cancelled["child"]["status"] == "cancelled"
    assert cancelled["child"]["interaction"] is None

    # An interactive child cannot expand a silent parent's authority. A worker
    # with no deployment binding cannot run even a declared internal service.
    def failed(rid):
        return until(lambda: pool.rpc("get", request_id=rid)["error"], 60)["code"]

    assert failed(submit(mode="none")) == "nested_denied"
    stop(b)
    pool.cfg["internal_services"] = {}
    pool.start("runtime")
    assert failed(submit()) == "nested_denied"

    summary = {
        "request_id": rid,
        "events": kinds,
        "digest": digest,
        "nodes": 2,
        "cross_role_denied": True,
        "cancelled_child": True,
        "missing_grant_denied": True,
    }
    (pool.out / "nested.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(
        "Nested review, relay, replay, handoff, cancellation and authorization OK",
        flush=True,
    )
    return summary
