"""Limits and health read counters, not the history: they stay exact and they stay fast."""

import json
import statistics
import time

from domain_runtime import until
from runtime_pictures import picture
from runtime_scenes import main, scene

DRIFT = "SELECT coalesce(json_agg(d),'[]') FROM runtime_drift d"
TALLY = "SELECT bytes||','||lease_losses FROM runtime_tally"
SMALL = 300
# What one upload of a scene takes.
FILE = len(picture(bytes(64)))
FACTOR = 100
SAMPLES = 40
# Finished requests like the ones the service has finished itself, with all that belongs to them.
GROW = """
INSERT INTO runtime_record(scope,kind,key,body,due)
 SELECT r.scope,r.kind,k,r.body||CASE r.kind WHEN 'object' THEN jsonb_build_object('digest',k,'physical',k)
   WHEN 'request' THEN jsonb_build_object('id',k,'lease_losses_total',1) ELSE jsonb_build_object('id',k) END,NULL
 FROM (SELECT * FROM runtime_record WHERE kind IN ('request','archive','object','submission')
   AND due IS NULL AND (kind<>'object' OR body->>'state'='pinned')
   AND (kind<>'request' OR body->>'status'='completed')) r,
  LATERAL (SELECT encode(sha256((r.key||'/{times}/'||n)::bytea),'hex') k FROM generate_series(1,{times}) n) g;
ANALYZE runtime_record;
"""


def balanced(pool):
    drift = json.loads(pool.sql(DRIFT))
    assert not drift, drift


def counted(args):
    """Files and lost leases are counted with the change itself, and released files free their
    place."""
    limits = {"service": {"bytes": FILE * 3 // 2, "running": 8}}
    with scene(args, limits=limits, retry_limit=5) as pool:
        pool.start("control")
        pool.upload()
        assert pool.sql(TALLY) == f"{FILE},0"
        try:
            pool.upload()
        except AssertionError as error:
            assert "group_limit" in str(error), error
        else:
            raise AssertionError("the limit did not hold")
        # Nobody published it in time, so the collector takes it back.
        pool.edit(
            """UPDATE runtime_record SET body=body||'{"state":"reserved","until":1}',due=1
               WHERE kind='object'"""
        )
        until(lambda: pool.sql(TALLY) == "0,0", 20)
        pool.upload()
        assert pool.sql(TALLY) == f"{FILE},0"
        balanced(pool)
        # The check finds a counter that is wrong.
        assert pool.migrate("--check")["drift"] == []
        pool.sql("UPDATE runtime_tally SET bytes=bytes+1")
        assert json.loads(pool.sql(DRIFT))[0]["counted_bytes"] == FILE + 1
        pool.sql("UPDATE runtime_tally SET bytes=bytes-1")


def latencies(pool, title):
    """How long the health report takes, and how long an accepted request waits for its claim."""
    health, claims = [], []
    pool.settled(pool.submit(f"{title} warm"))
    for n in range(SAMPLES):
        start = time.monotonic()
        pool.rpc("health", "admin")
        health.append(1000 * (time.monotonic() - start))
        rid = pool.submit(f"{title} {n}")
        assert pool.settled(rid)["status"] == "completed"
        at = {e["type"]: e["time_ms"] for e in pool.timeline(rid)}
        claims.append(at["request.started"] - at["request.accepted"])
    return {
        "health_ms": round(statistics.median(health), 1),
        "claim_ms": round(statistics.median(claims), 1),
    }


def hundredfold(args):
    """The same work with a small history and with one that is a hundred times as long."""
    limits = {
        "service": {"bytes": 10**12, "running": 64, "queue": 10**6, "micros": 10**9}
    }
    with scene(args, limits=limits) as pool:
        pool.start("control")
        pool.start("runtime")
        first = [pool.submit("plain") for _ in range(6)]
        for rid in first:
            pool.settled(rid)
            pool.archive(rid)
        pool.upload()
        pool.sql(GROW.format(times=SMALL // len(first)))
        small = latencies(pool, "small")
        rows = int(pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'"))
        pool.sql(GROW.format(times=FACTOR))
        more = int(pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'"))
        assert more > FACTOR * rows * 0.9, (rows, more)
        large = latencies(pool, "large")
        report = {"requests": [rows, more], "small": small, "large": large}
        print(json.dumps(report), flush=True)
        (args.out / "history.json").write_text(json.dumps(report, indent=2))
        for name in ("health_ms", "claim_ms"):
            assert large[name] < 2 * small[name] + 20, (name, report)
        balanced(pool)


if __name__ == "__main__":
    main(__doc__, {"counted": counted, "hundredfold": hundredfold})
