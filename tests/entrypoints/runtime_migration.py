"""Versions of the runtime schema: step by step, resumed after a kill, refused when unknown."""

import json
import os
import secrets
import signal
import subprocess
import time
import uuid

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_scenes import main, scene


ALL = [1, 2, 3, 4, 5]
CURRENT = ALL[-1]
LISTED = ",".join(map(str, ALL))
VERSIONS = "SELECT string_agg(version::text,',' ORDER BY version) FROM runtime_schema"
TABLES = "SELECT count(*) FROM pg_class WHERE relname IN ('runtime_layout','runtime_handover')"
# What the releases before the version table left behind: their tables without the later ones.
OLDER = """
DROP VIEW runtime_drift, runtime_recount;
DROP TABLE runtime_tally;
DROP FUNCTION runtime_count CASCADE;
DROP FUNCTION runtime_bytes, runtime_losses;
DROP INDEX runtime_disputed, runtime_degraded;
DROP TABLE runtime_schema, runtime_handover, runtime_handover_renewal, runtime_handover_audit;
ALTER INDEX runtime_writer_fence RENAME TO runtime_writer_key;
DROP FUNCTION runtime_gate, runtime_close, runtime_clock, runtime_enter, runtime_key, runtime_take,
 runtime_claimable, runtime_job, runtime_place, runtime_places, runtime_busy, runtime_publish;
"""
OLDEST = (
    OLDER
    + """
DROP TRIGGER runtime_v1_fence ON runtime_record;
DROP TRIGGER runtime_v2_fence ON runtime_authority;
DROP TRIGGER runtime_change_record ON runtime_record;
DROP TRIGGER runtime_change_event ON runtime_events;
DROP VIEW runtime_logical CASCADE;
DROP TABLE runtime_fact, runtime_layout, runtime_change CASCADE;
DROP INDEX runtime_writer_key;
ALTER TABLE runtime_authority DROP COLUMN ledger_format;
"""
)


def owner(pool):
    """The private configuration of the schema owner: a database and nothing else."""
    path = pool.root / f"owner-{uuid.uuid4().hex}.json"
    path.touch(mode=0o600)
    path.write_text(json.dumps({"database": pool.cfg["database"]}))
    return path


def migrator(pool, *options):
    return subprocess.Popen(
        [pool.host, "--role", "migrate", *options],
        env={**os.environ, "DEVDESK_CLUSTER_CONFIG": str(owner(pool))},
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def refused(pool, role, code, advice):
    """The process ends at once, names the reason and says what to run."""
    try:
        process = pool.start(role)
    except AssertionError as error:
        assert "startup failed" in str(error), error
        process = pool.processes[-1]
    assert process.wait(timeout=20) != 0
    log = max(pool.out.glob(f"{role}-*.log"), key=lambda p: p.stat().st_mtime)
    text = log.read_text()
    assert code in text and advice in text, text


def halted(pool):
    for process in pool.processes:
        stop(process)


def steps(args):
    """A database from before the version table is taken in and goes on version by version."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        assert pool.sql(VERSIONS) == LISTED
        kept = pool.submit("plain before")
        before = pool.settled(kept)
        for shape in (OLDEST, OLDER):
            halted(pool)
            pool.sql(shape)
            assert pool.sql(TABLES) == ("0" if shape is OLDEST else "1")
            for role in ("control", "runtime"):
                refused(pool, role, "schema_outdated", "--role migrate")
            # Bootstrap creates tables. It never upgrades them behind the owner's back.
            pool.fresh = True
            refused(pool, "control", "schema_outdated", "--role migrate")
            pool.fresh = False
            assert pool.migrate("--status") == {"version": 0, "supported": CURRENT}
            report = pool.migrate()
            assert (report["from"], report["steps"]) == (0, ALL), report
            assert pool.migrate()["steps"] == []
            pool.start("control")
            pool.start("runtime")
            assert pool.rpc("get", request_id=kept) == before
            assert pool.settled(pool.submit("steps 2"))["status"] == "completed"


def interrupted(args):
    """Killed between two versions, the next run continues with the one that is missing."""
    with scene(args) as pool:
        pool.start("control")
        halted(pool)
        pool.sql(OLDEST)
        # Version 1 has nothing left to do here. Version 2 needs a trigger on the events.
        reader = subprocess.Popen(
            ["docker", "exec", "-i", pool.database]
            + "psql -X -U postgres -Atq -v ON_ERROR_STOP=1".split(),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        reader.stdin.write(
            "BEGIN; LOCK TABLE runtime_events IN SHARE MODE; SELECT 'held';\n"
        )
        reader.stdin.flush()
        assert reader.stdout.readline().strip() == "held"
        first = migrator(pool)
        waiting = """SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid=l.relation
            WHERE NOT granted AND relname='runtime_events'"""
        until(lambda: pool.sql(waiting) == "1", 20)
        # A second operator waits for the first instead of working beside it.
        second = migrator(pool)
        time.sleep(1)
        assert second.poll() is None
        first.send_signal(signal.SIGKILL)
        first.wait(timeout=10)
        reader.stdin.write("COMMIT;\n")
        reader.stdin.close()
        reader.wait(timeout=10)
        out, err = second.communicate(timeout=60)
        assert second.returncode == 0, err
        report = json.loads(out)
        assert (report["from"], report["steps"]) == (1, ALL[1:]), report
        assert pool.sql(VERSIONS) == LISTED
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("plain after"))["status"] == "completed"


def broken(args):
    """A step that fails leaves nothing behind, and a busy table ends the run with its name."""
    with scene(args) as pool:
        pool.start("control")
        halted(pool)
        pool.sql(OLDEST)
        # An index of the same name that would not fence a change of the writer.
        pool.sql("CREATE UNIQUE INDEX runtime_writer_key ON runtime_authority(scope)")
        failed = migrator(pool)
        _, err = failed.communicate(timeout=60)
        assert failed.returncode != 0 and "schema_step_failed" in err, err
        assert "invalid writer index" in err, err
        assert pool.sql(VERSIONS) == "1" and pool.sql(TABLES) == "0"
        pool.sql("DROP INDEX runtime_writer_key")
        assert pool.migrate()["steps"] == ALL[1:]


def accounts(args):
    """Only the owner migrates. The account of the services keeps its rights over upgrades."""
    with scene(args) as pool:
        pool.start("control")
        halted(pool)
        secret = secrets.token_hex(16)
        pool.sql(f"CREATE ROLE service LOGIN PASSWORD '{secret}'")
        everything = pool.cfg["database"]
        assert pool.migrate("--application", "service")["applications"] == ["service"]
        limited = f"postgresql://service:{secret}@" + everything.split("@")[1]
        pool.cfg["database"] = limited
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("steps 2"))["status"] == "completed"
        denied = migrator(pool)
        _, err = denied.communicate(timeout=30)
        assert denied.returncode != 0 and "schema_owner_required" in err, err
        halted(pool)
        pool.sql(OLDEST)
        refused(pool, "control", "schema_outdated", "--role migrate")
        # The tables of version 2 are new. The account that wrote before may use them as well.
        pool.cfg["database"] = everything
        assert pool.migrate()["applications"] == ["service"]
        pool.cfg["database"] = limited
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("steps 2"))["status"] == "completed"


def newer(args):
    """A program does not touch the tables of a later release, and says which one it needs."""
    with scene(args) as pool:
        pool.start("control")
        halted(pool)
        pool.sql("INSERT INTO runtime_schema(version,name) VALUES(99,'later release')")
        for role in ("control", "runtime"):
            refused(pool, role, "schema_newer", "version 99")
        late = migrator(pool)
        _, err = late.communicate(timeout=30)
        assert late.returncode != 0 and "schema_newer" in err, err
        assert pool.sql(VERSIONS) == LISTED + ",99"
        pool.sql("DELETE FROM runtime_schema WHERE version=99")
        pool.start("control")


if __name__ == "__main__":
    main(
        __doc__,
        {
            "steps": steps,
            "interrupted": interrupted,
            "broken": broken,
            "accounts": accounts,
            "newer": newer,
        },
    )
