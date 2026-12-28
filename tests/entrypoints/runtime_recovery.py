"""Suspend the current host, fence an obsolete generation, and rehearse gaps."""

import json
import os
import signal
import subprocess
import time
import uuid

from domain_runtime import until
from runtime_pool import post


def recover(pool, name, controls):
    def sql(statement):
        cmd = [
            "docker",
            "exec",
            "-i",
            name,
            "psql",
            "-U",
            "postgres",
            "-Atq",
            "-v",
            "ON_ERROR_STOP=1",
        ]
        return subprocess.check_output(cmd, input=statement, text=True).strip()

    def submit(title="recover"):
        return pool.rpc("submit", input={"title": title}, request_key=uuid.uuid4().hex)[
            "request_id"
        ]

    def denied(url):
        try:
            post(
                url,
                pool.tokens["requester"],
                "/rpc",
                {
                    "method": "service.submit",
                    "params": dict(
                        pool.scope,
                        request_key=uuid.uuid4().hex,
                        input={"title": "blocked"},
                    ),
                },
            )
        except AssertionError as exc:
            assert "authority_closed" in str(exc), exc
        else:
            raise AssertionError("unfenced writer")

    def frozen(rid):
        """Whether the stopped worker holds the request and no lock of the store."""
        try:
            return pool.rpc("get", request_id=rid)["status"] == "running"
        except AssertionError as exc:
            assert "runtime_storage" in str(exc), exc
            return False

    pool.start("control")
    old_url = pool.url
    a = pool.start("runtime")
    for _ in range(6):
        # Long enough to stop the worker inside its handler. The commit of a short step waits
        # for the poll that sees it running, so a stop then lands in that transaction.
        rid = submit("slow 2000")
        while True:
            state = pool.rpc("get", request_id=rid)["status"]
            if state != "queued":
                break
        if state == "running":
            start = time.monotonic()
            os.kill(a.pid, signal.SIGSTOP)
            if frozen(rid):
                break
            os.kill(a.pid, signal.SIGCONT)
    else:
        raise AssertionError("could not isolate running worker")
    try:
        pool.start("control")
        pool.start("runtime")
        until(
            lambda: (
                sum(
                    event["type"] == "request.started"
                    for event in pool.rpc("events", "admin", request_id=rid)
                )
                >= 2
            ),
            45,
        )
        takeover = time.monotonic() - start
        pool.wait(rid, "completed")
    finally:
        os.kill(a.pid, signal.SIGCONT)
    elapsed = time.monotonic() - start
    time.sleep(0.4)
    history = pool.archive(rid)["events"]
    assert [e["epoch"] for e in history if e["type"] == "request.started"] == [1, 2]
    assert len([e for e in history if e["type"] == "request.completed"]) == 1
    controls["stop"]()
    controls["wait"](timeout=10)
    try:
        try:
            pool.rpc("archive", "admin", request_id=rid)
        except AssertionError as exc:
            assert "object_unavailable" in str(exc)
        else:
            raise AssertionError("archive reported readable during object outage")
        pending = submit()
        pool.wait(pending, "completed")
        assert "sha256" not in pool.rpc(
            "archive", "admin", request_id=pending, metadata_only=True
        )
    finally:
        controls["restart"]()
    pool.archive(pending)
    assert pool.archive(rid)["events"] == history
    sql("UPDATE runtime_authority SET enabled=false")
    denied(old_url)
    denied(pool.url)
    marker = sql("SELECT cursor FROM runtime_authority")
    generation = uuid.uuid4().hex
    script = (
        __import__("pathlib").Path(__file__).resolve().parents[2]
        / "sql/runtime/rotate.sql"
    ).read_text()

    scope = sql("SELECT scope FROM runtime_authority")

    witness = (
        __import__("pathlib").Path(__file__).resolve().parents[2]
        / "sql/runtime/witness.sql"
    ).read_text()
    proof = sql(witness.replace(":'scope'", "'" + scope + "'"))
    assert len(proof) == 64

    def rotate(watermark):
        return sql(
            script.replace("\\ir witness.sql", witness)
            .replace(":'source_digest'", "'" + proof + "'")
            .replace(":'scope'", "'" + scope + "'")
            .replace(":'new_generation'", "'" + generation + "'")
            .replace(":'old_generation'", "'" + pool.cfg["generation"] + "'")
            .replace(":'watermark'", str(watermark))
        )

    assert rotate(int(marker) + 1) == "", "accepted discontinuous history"
    denied(pool.url)
    assert rotate(marker) == generation
    denied(old_url)
    pool.cfg["generation"] = generation
    pool.start("control")
    pool.start("runtime")
    assert pool.archive(rid)["events"] == history
    pool.wait(submit(), "completed")
    marker = sql("SELECT cursor FROM runtime_authority")
    # Deliberately remove an entire request from a throw-away copy's authority.
    sql("UPDATE runtime_authority SET enabled=false")
    proof = sql(witness.replace(":'scope'", "'" + scope + "'"))
    sql(f"DELETE FROM runtime_record WHERE kind='request' AND key='{rid}'")
    generation = uuid.uuid4().hex
    assert rotate(marker) == ""
    denied(pool.url)
    report = {
        "request_id": rid,
        "elapsed_seconds": elapsed,
        "lease_ms": pool.cfg["lease_ms"],
        "takeover_seconds": takeover,
        "events": [e["type"] for e in history],
        "fenced": True,
        "object_recovery": True,
        "missing_request_blocked": True,
        "history_gap_blocked": True,
    }
    print(report)
    (pool.out / "recovery.json").write_text(json.dumps(report, indent=2))
    if pool.cfg["lease_ms"] == 30000:
        assert takeover <= 35, report
