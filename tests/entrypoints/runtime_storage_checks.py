"""Functional migration and concurrency checks against disposable PostgreSQL."""

import argparse
import copy
import json
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import urlopen

import psycopg
from domain_runtime import ROOT, infrastructure, until
from runtime_cutover import db, dump, feed, reject_cursor
from runtime_pool import Pool, stop
from runtime_standby import docker, replicate
from runtime_transactions_http import Scene, exercise, races, recoveries, uid


def install(name):
    docker("cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime")


def sql(name, scope, script, *variables):
    return db(
        name, "-v", f"scope={scope}", *variables, "-f", f"/tmp/runtime/{script}.sql"
    )


def reject_sql(action):
    try:
        answer = action()
    except subprocess.CalledProcessError:
        return
    assert not answer, answer


def interrupted(name, conn, scope, script):
    """Break the script before each of its commits. Ledger, events and writer stay as they were."""
    text = (ROOT / f"sql/runtime/{script}.sql").read_text()
    pieces = text.split("\nCOMMIT;")
    seen = """SELECT jsonb_build_array(
      (SELECT ledger_format FROM runtime_authority WHERE scope=%(s)s),
      (SELECT md5(string_agg(e::text,'' ORDER BY cursor)) FROM runtime_events e WHERE scope=%(s)s),
      (SELECT md5(body::text) FROM runtime_record WHERE scope=%(s)s AND kind='meta' AND key='transactions'),
      (SELECT md5(string_agg(f::text,'' ORDER BY bucket,key)) FROM runtime_fact f WHERE scope=%(s)s
        AND EXISTS (SELECT 1 FROM runtime_authority WHERE scope=%(s)s AND ledger_format=2)))"""
    before = conn.execute(seen, {"s": scope}).fetchone()[0]
    for done in range(1, len(pieces)):
        broken = "\nCOMMIT;".join(pieces[:done]) + "\nSELECT 1/0;"
        reject_sql(lambda broken=broken: db(name, "-v", f"scope={scope}", "-f", "-", data=broken.encode()))
        assert conn.execute(seen, {"s": scope}).fetchone()[0] == before, (script, done)
    return len(pieces) - 1


def status(url):
    try:
        with urlopen(url, timeout=3) as response:
            return response.status
    except HTTPError as exc:
        return exc.code


def select(conn, sql, *args):
    return conn.execute(sql, args).fetchone()[0]


def reversal(pool, peer):
    # Both requests use a fresh compensation key, but the same last unit.
    scene = Scene(pool.url, pool.cfg)
    scene.new()
    scene.claim()
    key = uid()
    scene.approve("worker", scene.specification(key, "charge"))
    scene.send("worker", key)
    scene.command(
        "observer",
        "observe",
        key=key,
        evidence={
            "digest": scene.approved[key],
            "attempt": 1,
            "verdict": "applied",
            "receipt": uid(),
            "units": 10000,
            "closed": True,
        },
    )
    scene.command("requester", "cancel")
    scene.claim("compensator")
    second = copy.copy(scene)
    second.url = peer
    gate = threading.Barrier(2)

    def submit(c):
        gate.wait(5)
        try:
            c.command(
                "compensator",
                "plan",
                spec=c.specification(uid(), "refund", reverse=key),
            )
        except AssertionError as exc:
            assert "insufficient_capacity" in str(exc), exc
            return False
        return True

    with ThreadPoolExecutor(2) as executor:
        winners = list(executor.map(submit, (scene, second)))
    assert sum(winners) == 1
    return winners.index(True)


def fixture(pool, name, conn, evidence):
    ctrl = pool.start("control")
    scope = select(conn, "SELECT scope FROM runtime_authority")
    c = Scene(pool.url, pool.cfg)
    c.new()
    c.claim()
    k = uid()
    c.approve("worker", c.specification(k, "charge"))
    c.command("admin", "alias", key=k, alias=uid())
    item = uid()
    c.command("admin", "define", resource=item, capacity=2)
    c.command(
        "worker", "reserve", key=uid(), resource=item, units=1, until=c.now + 600000
    )
    # Interrupt before committing the copy. The aggregate stays readable.
    boundaries = {"backfill": interrupted(name, conn, scope, "backfill")}
    assert select(conn, "SELECT ledger_format FROM runtime_authority") == 1
    assert select(conn, "SELECT count(*) FROM runtime_fact") == 0
    sql(name, scope, "backfill")
    checkpoint = select(conn, "SELECT high_water FROM runtime_layout")
    assert select(
        conn,
        "SELECT runtime_snapshot(%s)=(SELECT body FROM runtime_record WHERE kind='meta' AND key='transactions')",
        scope,
    )
    attempt = c.command("worker", "permit", key=k)["attempt"]
    before = select(conn, "SELECT cursor FROM runtime_authority")
    c.post(
        "admin",
        {
            "method": "service.access.revoke",
            "params": dict(
                pool.scope,
                principal="historical",
                role="worker",
                expected_epoch=1,
                command_id=uid(),
            ),
        },
        rpc=True,
    )
    assert before == select(conn, "SELECT cursor FROM runtime_authority")
    assert (
        select(conn, "SELECT max(seq) FROM runtime_change WHERE bucket='access'")
        > checkpoint
    )
    audit = c.command("observer", "audit", key=k)
    old = select(
        conn, "SELECT body FROM runtime_record WHERE kind='meta' AND key='transactions'"
    )
    assert select(conn, "SELECT runtime_snapshot(%s)", scope) != old
    stop(ctrl)
    boundaries["activate"] = interrupted(name, conn, scope, "activate")
    sql(name, scope, "activate")
    assert select(conn, "SELECT runtime_snapshot(%s)", scope) == old
    assert (
        select(
            conn, "SELECT count(*) FROM runtime_f_permits WHERE body <> 'null'::jsonb"
        )
        == 1
    )
    ctrl = pool.start("control")
    c.url = pool.url
    assert c.command("observer", "audit", key=k) == audit
    assert (
        c.command("worker", "permit", key=k, expected_error="needs_reconciliation")
        is None
    )
    conn.execute("DROP INDEX runtime_writer_fence")
    conn.execute("CREATE UNIQUE INDEX runtime_writer_fence ON runtime_authority(scope)")
    c.command("worker", "permit", key=k, expected_error="invalid_writer_index")
    conn.execute("DROP INDEX runtime_writer_fence")
    conn.execute(
        "CREATE UNIQUE INDEX runtime_writer_fence ON runtime_authority(scope,generation,enabled,ledger_format)"
    )
    assert attempt == 1
    evidence["shadow"] = {
        "interrupted": boundaries,
        "watermark": checkpoint,
        "same_ledger": True,
        "no_event_access": True,
    }
    print("shadow and activation", flush=True)
    return ctrl, scope, c


def deadlock(url):
    # Explicit crossed SQL locks exercise the abort side of the storage contract.
    barrier = threading.Barrier(2)

    def cross(i):
        with psycopg.connect(url) as c:
            try:
                c.execute("SET LOCAL deadlock_timeout='100ms'")
                c.execute("SELECT pg_advisory_xact_lock(%s)", (9010 + i,))
                barrier.wait(4)
                c.execute("SELECT pg_advisory_xact_lock(%s)", (9011 - i,))
            except psycopg.errors.DeadlockDetected:
                c.rollback()
                return "aborted"
            return "committed"

    with ThreadPoolExecutor(2) as ex:
        assert sorted(ex.map(cross, [0, 1])) == ["aborted", "committed"]


def health(pool, conn, scope, scene):
    """Writers wait for whoever has the scope or their family. Probes and queries do not."""
    url = pool.url
    with ThreadPoolExecutor(4) as workers:
        with conn.transaction():
            conn.execute("SELECT 1 FROM runtime_authority FOR UPDATE")
            locked = workers.submit(scene.post, "worker", {"op": "renew"})
            time.sleep(0.10)
            assert not locked.done()
            start = time.monotonic()
            assert status(url + "/health") == status(url + "/live") == 200
            elapsed = (time.monotonic() - start) * 1000
            assert pool.rpc("health", "admin")["at"] > 0
            assert not locked.done()
        assert locked.result(timeout=4)["until"] > 0
        with conn.transaction():
            conn.execute(
                "SELECT pg_advisory_xact_lock(hashtextextended(%s,1753))",
                (f"{scope}/0:{scene.id}",),
            )
            future = workers.submit(scene.post, "worker", {"op": "renew"})
            time.sleep(0.20)
            assert not future.done()
            assert status(url + "/health") == 200
        assert future.result(timeout=4)["until"] > 0
    return round(elapsed, 2)


def ordered_feed(pool, conn, peer):
    """Pause the transaction holding a low cursor before it can commit."""
    rows = []
    for abort in (False, True):
        a, b = [
            Scene(url, pool.cfg)
            for url in ((pool.url, peer) if abort else (peer, pool.url))
        ]
        for c in (a, b):
            c.new()
            c.claim()
        marker = select(conn, "SELECT cursor FROM runtime_authority")
        conn.execute("""CREATE OR REPLACE FUNCTION e4_wait() RETURNS trigger LANGUAGE plpgsql AS $$
          BEGIN PERFORM pg_advisory_xact_lock(424221); RETURN NEW; END $$""")
        conn.execute(f"""CREATE TRIGGER e4_wait AFTER INSERT ON runtime_events
          FOR EACH ROW WHEN (NEW.request_id='{a.id}') EXECUTE FUNCTION e4_wait()""")

        def plan(c):
            return c.command("worker", "plan", spec=c.specification(uid(), "charge"))

        with ThreadPoolExecutor(2) as workers:
            conn.execute("SELECT pg_advisory_lock(424221)")
            try:
                one = workers.submit(plan, a)
                pid = until(
                    lambda: conn.execute(
                        "SELECT pid FROM pg_locks WHERE locktype='advisory' AND NOT granted AND objid=424221"
                    ).fetchone(),
                    4,
                )[0]
                two = workers.submit(plan, b)
                time.sleep(0.1)
                # The feed stops before the event that is on its way.
                early = feed(pool, marker)
                assert early == {"items": [], "next_cursor": marker}, early
                assert not one.done() and not two.done()
                if abort:
                    assert select(conn, "SELECT pg_cancel_backend(%s)", pid)
                    try:
                        one.result(5)
                    except AssertionError as exc:
                        assert "runtime_storage" in str(exc)
                    else:
                        raise AssertionError("cancel did not abort")
            finally:
                conn.execute("SELECT pg_advisory_unlock(424221)")
            if not abort:
                assert one.result(6)["digest"]
            assert two.result(6)["digest"]
            result = feed(pool, marker)
        conn.execute("DROP TRIGGER e4_wait ON runtime_events")
        assert result["next_cursor"] == marker + 1
        assert result["items"][0]["request_id"] == (b.id if abort else a.id)
        if not abort:
            next_page = feed(pool, result["next_cursor"])
            assert next_page["items"][0]["request_id"] == b.id
        rows.append({"delayed_commit_aborted": abort, "events": 1 if abort else 2})
    return rows


def main(args):
    evidence = {}
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with (
            infrastructure(root) as (name, cfg),
            Pool(root, cfg, args) as pool,
            psycopg.connect(cfg["database"], autocommit=True) as conn,
        ):
            install(name)
            pool.cfg.update(transaction_only=True)
            ctrl, scope, scene = fixture(pool, name, conn, evidence)
            evidence["probe_under_lock_ms"] = health(pool, conn, scope, scene)
            deadlock(cfg["database"])
            evidence["deadlock_victims"] = 1
            peer = pool.url
            other = pool.start("control")
            evidence["ordered_feed"] = ordered_feed(pool, conn, peer)
            for i in range(2):
                left, right = (pool.url, peer) if i else (peer, pool.url)
                evidence[f"race_{i}"] = races(
                    Scene(left, pool.cfg), Scene(right, pool.cfg)
                )
                evidence[f"refund_{i}"] = reversal(pool, peer)
            print("races", flush=True)
            c = Scene(pool.url, pool.cfg)
            c.peer = peer
            evidence["recovery"] = recoveries(c)
            evidence["business"] = exercise(c, root / "target.sqlite")
            assert select(conn, "SELECT runtime_consistent(%s)", scope)
            print("business", flush=True)
            for proc in (ctrl, other):
                stop(proc)
            doc = select(conn, "SELECT runtime_snapshot(%s)", scope)
            evidence["shadow"]["interrupted"]["rollback"] = interrupted(name, conn, scope, "rollback")
            sql(name, scope, "rollback")
            assert (
                select(
                    conn,
                    "SELECT body FROM runtime_record WHERE kind='meta' AND key='transactions'",
                )
                == doc
            )
            pool.start("control")
            scene.url = pool.url
            assert (
                scene.command("observer", "audit", key=next(iter(scene.approved)))[
                    "audit"
                ]["stage"]
                == "permitted"
            )
            evidence["rollback"] = True
            sql(name, scope, "backfill")
            sql(name, scope, "activate")
            evidence["reactivated"] = (
                select(conn, "SELECT runtime_snapshot(%s)", scope) == doc
            )
            assert evidence["reactivated"]
            conn.execute("ANALYZE runtime_fact")
            plans = []
            for bucket in ("commands", "operations", "inventory"):
                stmt = f"EXPLAIN (ANALYZE,BUFFERS,COSTS ON) SELECT body FROM runtime_fact WHERE scope=%s AND bucket='{bucket}' AND key=%s"
                plans += [r[0] for r in conn.execute(stmt, (scope, "probe"))]
            (args.out / "plans.txt").write_text("\n".join(plans))
            evidence["historical_keys"] = len(doc["commands"])
            evidence["migration_db"] = backup(name, scope, pool, conn, root)
    (args.out / "storage-checks.json").write_text(json.dumps(evidence, indent=2))
    print(evidence, flush=True)


def failover_lock(conn, url):
    def close():
        with psycopg.connect(url) as c:
            c.execute("UPDATE runtime_authority SET enabled=false")

    with ThreadPoolExecutor(1) as ex:
        with conn.transaction():
            conn.execute(
                "SELECT scope FROM runtime_authority WHERE enabled FOR KEY SHARE"
            )
            closing = ex.submit(close)
            time.sleep(0.25)
            assert not closing.done(), "writer not fenced"
        closing.result(5)
    assert not select(conn, "SELECT enabled FROM runtime_authority")


def promote(name, scope, old, current, proof):
    args = [
        "-v",
        f"old_generation={old}",
        "-v",
        f"new_generation={current}",
        "-v",
        f"watermark={db(name, '-c', 'SELECT cursor FROM runtime_authority')}",
    ]
    v1 = sql(name, scope, "witness")
    assert not v1, "legacy witness certified layout 2"
    reject_sql(lambda: sql(name, scope, "rotate", *args, "-v", f"source_digest={v1}"))
    for bucket, statement in [
        (
            "permits",
            "DELETE FROM runtime_fact WHERE bucket='permits' AND body<>'null'::jsonb",
        ),
        ("access", "DELETE FROM runtime_record WHERE kind='access'"),
        ("aliases", "DELETE FROM runtime_fact WHERE bucket='aliases'"),
        ("holds", "DELETE FROM runtime_fact WHERE bucket='holds'"),
    ]:
        raw = (
            (ROOT / "sql/runtime/rotate_v2.sql")
            .read_text()
            .replace("COMMIT;", "ROLLBACK;")
        )
        # Corrupt only this transaction's candidate. The same private database
        # remains available for the next negative test after ROLLBACK.
        raw = raw.replace(
            "SET LOCAL devdesk",
            f"DO $$ BEGIN {statement}; IF NOT FOUND THEN RAISE EXCEPTION 'empty probe'; END IF; END $$;\nSET LOCAL devdesk",
        )
        raw = raw.replace("\\ir witness_v2.sql", "\\i /tmp/runtime/witness_v2.sql")
        out = db(
            name,
            "-v",
            f"scope={scope}",
            *args,
            "-v",
            f"source_digest={proof}",
            "-f",
            "-",
            data=raw.encode(),
        )
        assert out == "", (bucket, out)
    assert not sql(name, scope, "rotate_v2", *args, "-v", f"source_digest={'0' * 64}")
    assert (
        sql(name, scope, "rotate_v2", *args, "-v", f"source_digest={proof}") == current
    )


def backup(name, scope, pool, conn, root):
    url = pool.cfg["database"]
    old = pool.cfg["generation"]
    cursor = feed(pool, 0)["next_cursor"]
    c = Scene(pool.url, pool.cfg)
    c.new()
    c.claim()
    with ExitStack() as cleanup:
        standby = "store-" + uid()
        replica = replicate(cleanup, name, standby, url)
        install(standby)
        # A synchronous COMMIT wait must remove readiness without taking down
        # /live or dispatching the pending action twice.
        with ThreadPoolExecutor(1) as ex:
            docker("pause", standby)
            try:
                pending = ex.submit(
                    c.command, "worker", "plan", spec=c.specification(uid(), "charge")
                )
                until(
                    lambda: select(
                        conn,
                        "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE wait_event='SyncRep')",
                    ),
                    5,
                )
                start = time.monotonic()
                until(lambda: status(pool.url + "/health") == 503, 6)
                observed = round(time.monotonic() - start, 3)
                assert status(pool.url + "/live") == 200 and not pending.done()
            finally:
                docker("unpause", standby)
            pending.result(10)
        assert status(pool.url + "/health") == 200
        conn.execute("SET synchronous_commit='remote_apply'")
        live = json.loads(sql(name, scope, "continuity_v2"))
        assert live["layout"] == 2 and live["prior"] == old and live["scope"] == scope
        assert not sql(name, scope, "witness_v2")
        assert not sql(standby, scope, "continuity_v2")
        failover_lock(conn, url)
        assert not sql(name, scope, "continuity_v2")
        assert status(pool.url + "/health") == 503
        proof = sql(name, scope, "witness_v2")
        assert len(proof) == 64 and proof == live["digest"]
        assert sql(standby, scope, "witness_v2") == proof
        with infrastructure(root / "restore") as (backup, _):
            install(backup)
            db(backup, data=dump(name))
            assert sql(backup, scope, "witness_v2") == proof
        next_generation = uid()
        before = time.monotonic()
        docker("kill", name)
        docker("exec", standby, "pg_ctl", "-D", "/tmp/replica", "-w", "promote")
        promote(standby, scope, old, next_generation, proof)
        pool.cfg.update(database=replica, generation=next_generation)
        pool.start("control")
        reject_cursor(pool, cursor)
        c.url = pool.url
        c.post("worker", {"op": "renew"}, "stale_lease")
        c.claim()
        assert c.command("observer", "assessment")["actions"]
        return {
            "old_verifier_blocked": True,
            "missing": ["permit", "revocation", "historical_alias", "hold"],
            "sync_pause_probe_s": observed,
            "logical_backup": True,
            "live_receipt_matches_fenced_source": True,
            "new_generation_recovery_s": round(time.monotonic() - before, 3),
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    main(args)
