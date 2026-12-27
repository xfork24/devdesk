"""Background work of a deployment: one job that keeps failing holds up no other."""

import runpy
import tempfile
from contextlib import ExitStack
from pathlib import Path

from domain_runtime import ROOT, infrastructure, until
from runtime_cutover import db
from runtime_directory import peers
from runtime_pool import stop
from runtime_scenes import exclusive, main, scene

ARCHIVED = """SELECT count(*) FROM runtime_record WHERE kind='archive' AND body?'sha256'"""


def alarm(pool, name):
    def raised():
        health = pool.rpc("health", "admin")
        return name in health["alerts"] and health

    return until(raised, 40)


def archive(args):
    """AC-10: twenty requests are archived behind one that cannot be."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        bad = pool.submit("first")
        pool.settled(bad)
        good = pool.archive(bad)
        # The job asks for an event the history does not have.
        pool.edit(
            f"""UPDATE runtime_record SET due=0,body='{{"id":"{bad}","through":9999}}'
                WHERE kind='archive' AND key='{bad}'"""
        )
        rest = [pool.submit(f"plain {n}") for n in range(20)]
        for rid in rest:
            assert pool.settled(rid)["status"] == "completed"
        until(lambda: int(pool.sql(ARCHIVED)) == 20, 30)
        health = alarm(pool, "archive_failing")
        (job,) = health["failing_jobs"]
        assert job["request_id"] == bad and job["kind"] == "archive", job
        assert job["code"] == "archive_changed" and job["errors"] > 2, job
        # A job that is due stays listed until the next pass takes it and waits longer again.
        until(
            lambda: (now := pool.rpc("health", "admin"))["failing_jobs"][0]["retry_at"]
            > now["at"],
            10,
        )
        pending = pool.rpc("archive", "admin", request_id=bad)
        assert pending["pending"] and pending["code"] == "archive_changed", pending
        # Repaired, it is taken up by itself.
        last = good["events"][-1]["revision"]
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"through":{last}}}'
                WHERE kind='archive' AND key='{bad}'"""
        )
        assert pool.archive(bad) == good
        until(lambda: "archive_failing" not in pool.rpc("health", "admin")["alerts"])
        assert pool.rpc("health", "admin")["failing_jobs"] == []


def package(args):
    """A request whose package no Runtime holds steps back; the ones behind it are served."""
    with scene(args) as pool:
        pool.start("control")
        bad = pool.submit("first")
        digest = pool.row(bad)["digest"]

        def set_digest(value):
            pool.edit(
                f"""UPDATE runtime_record SET body=body||'{{"digest":"{value}"}}'
                    WHERE kind='request' AND key='{bad}'"""
            )

        set_digest("f" * 64)
        rest = [pool.submit(f"plain {n}") for n in range(3)]
        pool.start("runtime")
        for rid in rest:
            assert pool.settled(rid)["status"] == "completed"
        held = pool.rpc("get", request_id=bad)
        assert held["status"] == "queued", held
        assert held["last_step_error"]["code"] == "missing_package", held
        alarm(pool, "step_retrying")
        set_digest(digest)
        assert pool.settled(bad)["status"] == "completed"


def segments(args):
    """AC-10: a history larger than one object of the store is archived and read back."""
    with scene(args) as pool:
        control = pool.start("control")
        pool.start("runtime")
        rid = pool.submit("steps 90")
        assert pool.settled(rid)["status"] == "completed"
        before = pool.archive(rid)["events"]
        pool.edit(
            f"""UPDATE runtime_events e
                SET checkpoint=h.checkpoint||jsonb_build_object('pad',repeat('x',1000000)),base=NULL
                FROM runtime_history h WHERE h.request_id='{rid}' AND h.cursor=e.cursor;
                UPDATE runtime_record
                SET due=0,body='{{"id":"{rid}","through":{len(before)}}}'
                WHERE kind='archive' AND key='{rid}'"""
        )
        events = until(
            lambda: pool.rpc("archive", "admin", request_id=rid).get("sha256"), 60
        ) and pool.archive(rid)["events"]
        assert len(events) == len(before)
        assert all(len(e["checkpoint"].pop("pad")) == 1000000 for e in events)
        assert events == before
        entry = pool.rpc("archive", "admin", request_id=rid)
        assert entry["size"] > 64 << 20 and "content_base64" not in entry, entry
        # A recovery checks every segment, not an object that does not exist.
        stop(control)
        inventory = runpy.run_path(str(ROOT / "scripts/domain/recovery_inventory.py"))
        scope = pool.sql(
            "UPDATE runtime_authority SET enabled=false RETURNING scope"
        ).split()[0]
        psql = ["docker", "exec", pool.database, "psql", "-U", "postgres"]
        found = inventory["inventory"](scope, psql)
        parts = {part["sha256"] for part in entry["segments"]}
        assert parts <= set(found["required"]) and parts <= set(found["objects"])
        assert entry["sha256"] not in found["required"]


def delegation(args):
    """One hand-over that cannot be delivered; the hand-overs behind it arrive."""
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with (
        tempfile.TemporaryDirectory(prefix="devdesk-backlog-") as tmp,
        infrastructure(Path(tmp)) as (name, cfg),
        ExitStack() as stack,
    ):
        parent, child = peers(stack, Path(tmp), cfg, args, "outbox", cfg)

        parent.start("control")
        parent.start("runtime")

        def submit(title):
            return parent.rpc("submit", input={"title": title}, request_key=title)[
                "request_id"
            ]

        bad = submit("bad")
        parent.wait(bad, "waiting_child")
        job = f"kind='delegation' AND body->>'parent'='{bad}'"
        grant = db(name, "-c", f"SELECT body->>'grant' FROM runtime_record WHERE {job}")
        set_grant = (
            """UPDATE runtime_record SET body=body||'{"grant":"%s"}' WHERE """ + job
        )
        db(name, "-c", exclusive(set_grant % "revoked"))
        rest = [submit(f"good {n}") for n in range(5)]
        child.start("runtime")
        for rid in rest:
            parent.wait(rid, "completed")
        stuck = until(
            lambda: (r := parent.rpc("get", request_id=bad)).get("last_step_error")
            and r
        )
        assert stuck["status"] == "waiting_child", stuck
        assert stuck["last_step_error"]["code"] == "delegation_changed", stuck
        health = alarm(parent, "peer_unreachable")
        (row,) = health["failing_jobs"]
        assert (row["kind"], row["request_id"]) == ("delegation", bad), row
        told = [
            e for e in parent.rpc("events", "admin", request_id=bad)
            if e["type"] == "effect.deferred"
        ]
        assert len(told) == 1, told
        db(name, "-c", exclusive(set_grant % grant))
        done = parent.wait(bad, "completed")
        assert not done.get("last_step_error"), done


CASES = {
    "archive": archive,
    "package": package,
    "segments": segments,
    "delegation": delegation,
}

if __name__ == "__main__":
    main(__doc__, CASES)
