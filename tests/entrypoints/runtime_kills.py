"""AH-01: a Runtime dies with SIGKILL at four exact points of a step, with the lease of production.

Right after its claim, while the handler computes, after an external result and before the commit
that keeps it, and after a commit whose answer it never reads. A second node is there all the time.
"""

import json
import time

import runtime_invariants
from domain_runtime import until
from runtime_pool import at_work, crash
from runtime_saga_faults import Proxy
from runtime_scenes import main, scene

LEASE = 30000
AGREED = 35


class Deadly(list):
    """What the gate reports, and the death of the process in the same moment."""

    def __init__(self, process):
        super().__init__()
        self.process = process

    def append(self, phase):
        super().append(phase)
        crash(self.process)


def killed(pool, proxy, moment):
    """Returns the request that lost its worker, and when that was."""
    pool.cfg["database"], direct = proxy.dsn, pool.cfg["database"]
    victim = at_work(pool, pool.start("runtime"))
    pool.cfg["database"] = direct
    proxy.seen, proxy.rolled_back = Deadly(victim), Deadly(victim)
    title, phase, before = {
        "after the claim": ("slow 4000", None, None),
        "during the handler": ("slow 6000", None, None),
        "after the external result": ("read", "external_fact", True),
        "after the commit": ("steps 3", "request.progress", False),
    }[moment]
    files = [pool.upload()] if title == "read" else []
    if phase:
        proxy.arm(phase, before=before)
    rid = pool.submit(title, files=files)
    if phase:
        proxy.landed()
    else:
        until(lambda: pool.row(rid)["status"] == "running")
        time.sleep(3 if moment == "during the handler" else 0)
        crash(victim)
    return rid, victim, time.monotonic()


def points(args):
    report = {}
    with scene(args, lease_ms=LEASE) as pool:
        pool.start("control")
        for moment in (
            "after the claim",
            "during the handler",
            "after the external result",
            "after the commit",
        ):
            proxy = Proxy(pool)
            before = pool.calls()
            rid, victim, died = killed(pool, proxy, moment)
            assert victim.poll() is not None
            lost = pool.row(rid)
            successor = pool.start("runtime")
            until(lambda rid=rid, lost=lost: pool.row(rid)["epoch"] > lost["epoch"], AGREED + 5)
            took = time.monotonic() - died
            row = pool.settled(rid)
            crash(successor)
            assert row["status"] == "completed", row
            line = [(e["type"], e["epoch"], e["step"]) for e in pool.timeline(rid)]
            report[moment] = {
                "takeover_seconds": round(took, 1),
                "at_death": [lost["status"], lost["epoch"], lost["step"]],
                "external_calls": pool.calls() - before,
                "events": line,
            }
            print(moment, json.dumps(report[moment]), flush=True)
            assert took <= AGREED, report[moment]
        store = {k: pool.cfg[k] for k in ("bucket", "access", "secret")}
        facts = runtime_invariants.load(pool.sql, store=store)
        found = runtime_invariants.violations(facts, "I1", "I2", "I3", "I8", "I9", "I11")
        assert not found, found
        report["scan"] = runtime_invariants.counted(facts)
    (args.out / "kills.json").write_text(json.dumps(report, indent=1))


if __name__ == "__main__":
    main(__doc__, {"points": points})
