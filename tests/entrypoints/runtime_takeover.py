"""Control durability pin, promotion, five independently signed recovery phases."""

import argparse
import hashlib
import json
import runpy
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import urlopen

from domain_runtime import ROOT, infrastructure, until
from runtime_cutover import db
from runtime_pool import Pool, post, stop
from runtime_receipts import Signers
from runtime_standby import docker, replicate


def pin(container):
    standby = db(container, "-c", "SELECT application_name FROM pg_stat_replication")
    assert standby.isidentifier()
    db(container, "-c", f"ALTER SYSTEM SET synchronous_standby_names='{standby}'")
    db(container, "-c", "SELECT pg_reload_conf()")
    until(
        lambda: (
            db(container, "-c", "SELECT sync_state FROM pg_stat_replication") == "sync"
        )
    )
    return {
        "system_id": db(
            container, "-c", "SELECT system_identifier FROM pg_control_system()"
        ),
        "timeline": db(
            container,
            "-c",
            "SELECT left(pg_walfile_name(pg_current_wal_insert_lsn()),8)",
        ),
        "standby": standby,
    }


def proof(container, scope, layout=1):
    result = db(
        container,
        "-v",
        f"scope={scope}",
        "-f",
        "/tmp/runtime/witness_v2.sql" if layout == 2 else "/tmp/runtime/witness.sql",
    )
    assert len(result) == 64, result
    return result


def boundary(source, url, scope):
    """Nothing is missing when the log ends exactly where a page does. The insert position already
    counts the header of the next page there, which nobody writes before the next record."""
    for _ in range(5):
        db(source, "-c", "SELECT pg_switch_wal()")
        until(
            lambda: (
                db(
                    source,
                    "-c",
                    "SELECT flush_lsn=pg_current_wal_flush_lsn() FROM pg_stat_replication",
                )
                == "t"
            )
        )
        with urlopen(url + "/health", timeout=5) as response:
            assert response.status == 200
    db(source, "-c", "SELECT pg_switch_wal()")
    lsn = json.loads(
        db(source, "-v", f"scope={scope}", "-f", "/tmp/runtime/continuity.sql")
    )["confirmed_lsn"]
    flushed = db(source, "-c", "SELECT pg_current_wal_flush_lsn()")
    assert (
        db(source, "-c", f"SELECT '{lsn}'::pg_lsn<='{flushed}'::pg_lsn") == "t"
    ), (lsn, flushed)


def rejection(f):
    try:
        f()
    except (ValueError, subprocess.CalledProcessError, AssertionError, HTTPError):
        return
    raise RuntimeError("expected denial")


def storage_proof(standby, cfg, scope):
    tool = runpy.run_path(str(ROOT / "scripts/domain/recovery_inventory.py"))
    index = tool["inventory"](
        scope, ["docker", "exec", "-i", standby, "psql", "-U", "postgres"]
    )
    assert index["objects"] and index["required"]
    profile = dict(
        cfg, required_copies=1, protected_until_ms=int(time.time() * 1000) + 300000
    )
    verify = tool["verify"]
    rejection(lambda: verify(dict(profile, packages={}), scope, index))
    rejection(lambda: verify(profile, scope, dict(index, objects={})))
    rejection(lambda: verify(dict(profile, protected_until_ms=1), scope, index))
    rejection(lambda: verify(dict(profile, required_copies=2), scope, index))
    _key, obj = next(iter(index["objects"].items()))
    original = obj["physical"]
    obj["physical"] = "0" * 64
    rejection(lambda: verify(profile, scope, index))
    obj["physical"] = original
    alias = "f" * 64
    damaged = dict(index, objects={alias: dict(obj, digest=alias)})
    rejection(lambda: verify(profile, scope, damaged))
    return verify(profile, scope, index)


def cycle(home, standby, identity, config=None):
    storage = None
    signers = Signers(home, ["docker", "exec", "-i", standby, "psql", "-U", "postgres"])

    def step(i, *, alternate=False, bad=False, **how):
        receipt = signers.receipt(identity, i, **how)
        receipt["evidence_digest"] = hashlib.sha256(
            json.dumps([identity, receipt["facts"]]).encode()
        ).hexdigest()
        if i == 2 and storage:
            receipt["evidence_digest"] = storage
        if alternate:
            receipt["identity"].update(
                ticket=uuid.uuid4().hex, successor=uuid.uuid4().hex
            )
        if i == 3 and config:
            receipt["control_policy_digest"] = runpy.run_path(
                str(ROOT / "scripts/domain/catalog.py")
            )["policy_digest"](config)
        if i == 5:
            receipt["final_digest"] = db(
                standby,
                "-c",
                f"SELECT rotated_digest FROM runtime_handover WHERE ticket='{identity['ticket']}'",
            )
        signers.apply(receipt, damaged=bad, times=2)

    rejection(lambda: step(1, skip="quorum"))
    rejection(lambda: step(1, age=100000))
    rejection(lambda: step(1, age=-60000))
    rejection(lambda: step(1, bad=True))
    step(1, ttl=2000)
    time.sleep(2.05)
    if config:
        storage = storage_proof(standby, config, identity["scope"])
    rejection(lambda: step(1, alternate=True))
    rejection(lambda: step(2, skip="object_manifest"))
    rejection(lambda: step(2, skip="packages"))
    rejection(lambda: step(2, skip="clock"))
    rejection(lambda: step(3))
    rejection(lambda: step(2))
    step(1)  # Refresh only the signature window on identical attestations.
    step(2)
    step(3)
    rejection(lambda: step(4, skip="no_unresolved"))
    step(4)
    assert db(standby, "-c", "SELECT enabled FROM runtime_authority") == "f"
    # Even a fresh release signature over a new candidate digest is insufficient.
    drift = "UPDATE runtime_authority SET cursor=cursor%s1 WHERE scope='%s'"
    db(standby, "-c", drift % ("+", identity["scope"]))
    rejection(lambda: step(5))
    db(standby, "-c", drift % ("-", identity["scope"]))
    step(5)
    assert db(standby, "-c", "SELECT count(*) FROM runtime_handover_audit") == "5"


def exercise(args):
    with (
        tempfile.TemporaryDirectory() as tmp,
        infrastructure(Path(tmp)) as (source, cfg),
        ExitStack() as cleanup,
        Pool(Path(tmp), cfg, args) as pool,
    ):
        standby = "wal-" + uuid.uuid4().hex
        database = replicate(cleanup, source, standby, cfg["database"])
        old = pool.cfg["durability"] = pin(source)
        pool.cfg["control_policy"] = {"version": 1}
        for name in (source, standby):
            docker("cp", str(ROOT / "sql/runtime"), name + ":/tmp/runtime")
        pool.start("control")
        first = pool.url
        pool.start("control")
        warm = pool.start("runtime")
        archived = pool.rpc("submit", input={"title": "archive"}, request_key="before")[
            "request_id"
        ]
        pool.wait(archived, "completed")
        original = pool.archive(archived)
        stop(warm)
        boundary(source, first, db(source, "-c", "SELECT scope FROM runtime_authority"))
        payload = {"input": {"title": "before"}, "request_key": uuid.uuid4().hex}
        # Stop the WAL receiver *after* successful admission, while the source
        # still sees a streaming synchronous peer. A fresh reader can see local
        # rows in this window but must not publish the answer.
        receiver = db(standby, "-c", "SELECT pid FROM pg_stat_wal_receiver")
        assert receiver.isdigit()
        db(
            source,
            "-c",
            """CREATE FUNCTION pause_submit() RETURNS trigger LANGUAGE plpgsql AS $$
              BEGIN PERFORM pg_sleep(2); RETURN NEW; END $$;
              CREATE TRIGGER pause_submit BEFORE INSERT ON runtime_record FOR EACH ROW
              WHEN (NEW.kind='submission') EXECUTE FUNCTION pause_submit();""",
        )
        with ThreadPoolExecutor(2) as executor:
            try:
                pending = executor.submit(pool.rpc, "submit", **payload)
                until(
                    lambda: (
                        db(
                            source,
                            "-c",
                            "SELECT count(*) FROM pg_stat_activity WHERE wait_event='PgSleep'",
                        )
                        == "1"
                    ),
                    8,
                )
                backend = db(
                    source,
                    "-c",
                    "SELECT pid FROM pg_stat_activity WHERE wait_event='PgSleep'",
                )
                assert backend.isdigit()
                docker("exec", standby, "kill", "-STOP", receiver)
                until(
                    lambda: (
                        db(
                            source,
                            "-c",
                            f"SELECT wait_event FROM pg_stat_activity WHERE pid={backend}",
                        )
                        == "SyncRep"
                    ),
                    5,
                )
                # Break only the synchronous wait on this disposable backend.
                # The write can now be visible without the required remote flush.
                assert db(source, "-c", f"SELECT pg_cancel_backend({backend})") == "t"
                until(
                    lambda: (
                        db(
                            source,
                            "-c",
                            "SELECT count(*) FROM runtime_record WHERE kind='request'",
                        )
                        == "2"
                    ),
                    5,
                )
                visible = db(
                    source,
                    "-c",
                    "SELECT key FROM runtime_record WHERE kind='request' AND body->>'status'='queued'",
                )
                query = {
                    "method": "service.get",
                    "params": dict(pool.scope, request_id=visible),
                }
                replay = executor.submit(
                    post, first, pool.tokens["requester"], "/rpc", query
                )
                time.sleep(0.5)
                assert all(
                    not f.done() or f.exception() is not None for f in (pending, replay)
                )
            finally:
                docker("exec", standby, "kill", "-CONT", receiver)
            assert not pending.exception() or isinstance(
                pending.exception(), AssertionError
            )
        db(
            source,
            "-c",
            "DROP TRIGGER pause_submit ON runtime_record; DROP FUNCTION pause_submit()",
        )
        rid = pool.rpc("submit", **payload)["request_id"]
        assert rid == visible
        start = time.monotonic()
        docker(
            "exec", standby, "pg_ctl", "-D", "/tmp/replica", "-m", "fast", "-w", "stop"
        )
        rejection(lambda: urlopen(first + "/health", timeout=5))
        rejection(lambda: pool.rpc("submit", **payload))
        rejection(lambda: pool.rpc("get", request_id=rid))
        detect = time.monotonic() - start
        docker(
            "exec",
            standby,
            "pg_ctl",
            "-D",
            "/tmp/replica",
            "-l",
            "/tmp/pg.log",
            "-w",
            "start",
        )
        until(
            lambda: (
                db(source, "-c", "SELECT sync_state FROM pg_stat_replication") == "sync"
            )
        )
        assert pool.rpc("submit", **payload)["request_id"] == rid
        before = time.monotonic()

        scope, marker = db(
            source, "-c", "SELECT scope,cursor FROM runtime_authority"
        ).split("|")
        history = json.loads(
            db(source, "-v", f"scope={scope}", "-f", "/tmp/runtime/continuity.sql")
        )
        lsn = history["confirmed_lsn"]
        # What is confirmed after the last snapshot belongs to the history as well.
        late = {"input": {"title": "late"}, "request_key": uuid.uuid4().hex}
        late_id = pool.rpc("submit", **late)["request_id"]
        until(
            lambda: (
                db(standby, "-c", f"SELECT pg_last_wal_replay_lsn()>='{lsn}'::pg_lsn")
                == "t"
            )
        )
        docker("kill", source)
        docker("exec", standby, "pg_ctl", "-D", "/tmp/replica", "-w", "promote")
        pool.cfg["database"] = database
        rejection(lambda: pool.start("control"))
        replicate(
            cleanup, standby, "replacement-" + uuid.uuid4().hex, database, promoted=True
        )
        new = pin(standby)
        db(standby, "-c", f"SELECT runtime_close('{scope}')")
        digest = proof(standby, scope)
        assert digest != history["digest"]
        cursor = int(db(standby, "-c", "SELECT cursor FROM runtime_authority"))
        assert cursor > int(marker)
        redundancy = time.monotonic() - before
        identity = {
            "scope": scope,
            "ticket": uuid.uuid4().hex,
            "prior": pool.cfg["generation"],
            "standby": new["standby"],
            "issued_at": history["issued_at"],
            "successor": uuid.uuid4().hex,
            "system": old["system_id"],
            "database": "postgres",
            "timeline": new["timeline"],
            "source_timeline": old["timeline"],
            "digest": digest,
            "layout": 1,
            "cursor": cursor,
            "snapshot_cursor": int(marker),
            "mode": "replica",
            "replica": standby,
            "confirmed_lsn": lsn,
        }
        revoked = pool.tokens["requester"]
        pool.tokens = {
            role: uuid.uuid4().hex + uuid.uuid4().hex for role in pool.tokens
        }
        pool.cfg["tokens"] = {
            token: {"principal": role, "role": role}
            for role, token in pool.tokens.items()
        }
        pool.cfg["control_policy"] = {"version": 2}
        cycle(Path(tmp), standby, identity, pool.cfg)
        rejection(lambda: pool.start("control"))
        pool.cfg.update(generation=identity["successor"], durability=new)
        pool.start("control")
        recovery = time.monotonic() - before
        rejection(lambda: post(pool.url, revoked, "/rpc", query))
        pool.start("runtime")
        assert pool.rpc("submit", **payload)["request_id"] == rid
        assert pool.rpc("submit", **late)["request_id"] == late_id
        pool.wait(late_id, "completed")
        pool.wait(rid, "completed")
        pool.archive(rid)
        assert pool.archive(archived) == original
        result = {
            "sync_loss_detection": detect,
            "replacement_ready": redundancy,
            "service_ready": recovery,
            "drained": time.monotonic() - before,
            "phases": 5,
            "confirmed_lsn": lsn,
            "old": old["timeline"],
            "new": new["timeline"],
        }
        print(result)
        (args.out / "takeover.json").write_text(json.dumps(result))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    exercise(args)
