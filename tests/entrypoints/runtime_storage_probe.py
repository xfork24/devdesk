"""Measure head-of-line blocking under a paused command in a non-owner deployment."""

import argparse
import json
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import psycopg
from domain_runtime import ROOT, infrastructure, until
from runtime_pool import Pool, stop
from runtime_storage import prepare
from runtime_storage_checks import install, select, sql, status, uid


def measure(args, root, split):
    args.host = args.host_v2 if split else args.baseline
    args.jobs, args.v2 = 2, split
    with (
        infrastructure(root) as (name, cfg),
        Pool(root, cfg, args) as pool,
        psycopg.connect(cfg["database"], autocommit=True) as conn,
    ):
        scope, users, ctrl = prepare(args, name, conn, pool, 8)
        stop(ctrl)
        if not split:
            install(name)
        secret = uid()
        conn.execute(f"CREATE ROLE runtime_app LOGIN PASSWORD '{secret}'")
        sql(name, scope, "application", "-v", "application=runtime_app")
        if split:
            sql(name, scope, "application_v2", "-v", "application=runtime_app")
        pool.cfg["database"] = (
            f"postgresql://runtime_app:{secret}@" + cfg["database"].split("@")[1]
        )
        pool.start("control")

        one, two = users
        for s in (one, two):
            s.url = pool.url
            s.claim()
        conn.execute("""CREATE FUNCTION pause_write() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN PERFORM pg_advisory_xact_lock(543255); RETURN NEW; END $$""")
        if split:
            conn.execute(
                "CREATE TRIGGER pause_write BEFORE INSERT ON runtime_f_commands FOR EACH ROW EXECUTE FUNCTION pause_write()"
            )
        else:
            conn.execute("""CREATE TRIGGER pause_write BEFORE INSERT OR UPDATE ON runtime_record
                FOR EACH ROW WHEN (NEW.kind='meta' AND NEW.key='transactions') EXECUTE FUNCTION pause_write()""")
        with ThreadPoolExecutor(3) as ex:
            conn.execute("SELECT pg_advisory_lock(543255)")
            try:
                busy = ex.submit(
                    one.command,
                    "worker",
                    "plan",
                    spec=one.specification(uid(), "charge"),
                )
                until(
                    lambda: select(
                        conn,
                        "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND NOT granted AND objid=543255",
                    ),
                    4,
                )

                def timed(fn, *params):
                    start = time.monotonic()
                    result = fn(*params)
                    return result, round((time.monotonic() - start) * 1000, 2)

                probe = ex.submit(timed, status, pool.url + "/health")
                renewal = ex.submit(timed, two.post, "worker", {"op": "renew"})
                time.sleep(0.45)
                assert not busy.done()
                if split:
                    assert probe.done() and renewal.done()
            finally:
                conn.execute("SELECT pg_advisory_unlock(543255)")
            assert busy.result(5)["digest"]
            code, elapsed = probe.result(5)
            assert code == 200
            renewed, ms = renewal.result(5)
            assert renewed["until"] > 0
            return {"v2": split, "probe_ms": elapsed, "independent_renew_ms": ms}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--baseline", type=Path, required=True)
    p.add_argument("--host-v2", type=Path, default=ROOT / "target/debug/devdesk-host")
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    rows = []
    for split in [False, True]:
        with tempfile.TemporaryDirectory() as tmp:
            rows.append(measure(args, Path(tmp), split))
        print(rows[-1], flush=True)
    (args.out / "probe.json").write_text(json.dumps(rows, indent=2))
