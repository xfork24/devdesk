"""A request keeps going while its worker, its database or its neighbours have trouble."""

import json
import signal
import subprocess
import threading
import time

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_saga_faults import Proxy
from runtime_scenes import main, scene


def started(pool, rid):
    return [e for e in pool.timeline(rid) if e["type"] == "request.started"]


def undisturbed(pool, rid):
    """One worker held the request from its claim to its end."""
    row = pool.settled(rid)
    assert row["status"] == "completed", row
    stored = pool.row(rid)
    assert stored["epoch"] == 1 and not stored.get("lease_losses_total"), stored
    assert len(started(pool, rid)) == 1, pool.timeline(rid)
    return row


def heartbeat(args):
    """AC-04: the lock everyone needs is held for 5.6 seconds of a lease of 9."""
    with scene(args, lease_ms=9000) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("slow 13000")
        until(lambda: pool.row(rid)["status"] == "running")
        pool.start("runtime")
        first = pool.row(rid)["until"]
        until(lambda: pool.row(rid)["until"] != first)
        pool.sql("BEGIN; SELECT 1 FROM runtime_authority FOR UPDATE;"
                 "SELECT pg_sleep(5.6); COMMIT;")
        undisturbed(pool, rid)


def takeover(args):
    """AC-03: a worker that lost its right ends the handler it was waiting for."""
    with scene(args, lease_ms=3000) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("slow 14000")
        until(lambda: pool.row(rid)["status"] == "running")
        node = pool.row(rid)["node"]
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"node":"other"}}'
                WHERE kind='request' AND key='{rid}'"""
        )
        log = pool.out / f"{node.rsplit('-', 5)[0]}.log"
        began = time.monotonic()
        until(lambda: "request interrupted" in log.read_text(), 10)
        assert time.monotonic() - began < 5, "the handler ran on without a right"


def disconnected(args):
    """AK-05: the database goes away before a commit, after one, and during external work."""
    with scene(args, lease_ms=15000) as pool:
        proxy = Proxy(pool)
        pool.start("control")
        pool.cfg["database"], direct = proxy.dsn, pool.cfg["database"]
        pool.start("runtime")
        pool.cfg["database"] = direct
        for before in (True, False):
            proxy.arm("request.completed", before=before)
            rid = pool.submit("steps 2")
            undisturbed(pool, rid)
            proxy.landed()
        # Claiming is a commit too: its answer is lost, the claim is not.
        proxy.arm("request.started")
        undisturbed(pool, pool.submit("plain claim"))
        proxy.landed()


def receipts(args):
    """AK-05: the external result outlives a database that is away for a while."""
    with scene(args, lease_ms=15000) as pool:
        proxy = Proxy(pool)
        pool.start("control")
        pool.cfg["database"], direct = proxy.dsn, pool.cfg["database"]
        pool.start("runtime")
        pool.cfg["database"] = direct
        (pool.sdk / "delay").write_text("2")
        file = pool.upload()
        for count, phase in enumerate(["ocr.binding", "external_fact"], 1):
            rid = pool.submit("read", files=[file])
            until(lambda count=count: pool.calls() == count)
            # The next write of this kind is the one that keeps the result.
            proxy.arm(phase, before=True)
            row = undisturbed(pool, rid)
            proxy.landed()
            assert row["result"]["text"] == "读数 42", row
            assert pool.calls() == count, "the processor ran twice"


CASES = {
    "heartbeat": heartbeat,
    "takeover": takeover,
    "disconnected": disconnected,
    "receipts": receipts,
    "answers": answers,
}

if __name__ == "__main__":
    main(__doc__, CASES)
