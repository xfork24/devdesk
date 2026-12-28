"""Versions of the runtime schema: step by step, resumed after a kill, refused when unknown."""

import json
import os
import re
import runpy
import secrets
import signal
import subprocess
import time
import uuid
from pathlib import Path

import runtime_retention as retention
from domain_runtime import ROOT, until
from runtime_idle import question
from runtime_pool import stop
from runtime_registry import OPEN, managed
from runtime_scenes import main, scene
from runtime_semantics import stateful

ALL = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
CURRENT = ALL[-1]
LISTED = ",".join(map(str, ALL))
VERSIONS = "SELECT string_agg(version::text,',' ORDER BY version) FROM runtime_schema"
TABLES = "SELECT count(*) FROM pg_class WHERE relname IN ('runtime_layout','runtime_handover')"
SCRIPTS = ROOT / "sql/runtime"


def former(version, name):
    """A function or a view as an earlier version defined it."""
    text = (SCRIPTS / f"00{version}.sql").read_text()
    found = re.search(
        rf"^CREATE (?:OR REPLACE )?(FUNCTION {name}\b.*?\$\$.*?\$\$;|VIEW {name}\b.*?;)$",
        text,
        re.M | re.S,
    )
    return "CREATE OR REPLACE " + found[1] + "\n"


# Version 11 taken back: every account reads every scope, and functions with the rights of the owner
# do not ask who calls.
BEFORE_11 = """
DO $$
DECLARE r record;
BEGIN
 FOR r IN SELECT schemaname,tablename,policyname FROM pg_policies WHERE tablename LIKE 'runtime\\_%' LOOP
  EXECUTE format('DROP POLICY %I ON %I',r.policyname,r.tablename);
 END LOOP;
 FOR r IN SELECT oid::regclass name FROM pg_class WHERE relrowsecurity AND relname LIKE 'runtime\\_%' LOOP
  EXECUTE format('ALTER TABLE %s DISABLE ROW LEVEL SECURITY',r.name);
 END LOOP;
 FOR r IN SELECT p.oid::regprocedure name,replace(p.proname,'_do_','_') was,
  pg_get_function_identity_arguments(p.oid) args FROM pg_proc p WHERE p.proname LIKE 'runtime\\_do\\_%' LOOP
  EXECUTE format('DROP FUNCTION %I(%s)',r.was,r.args);
  EXECUTE format('ALTER FUNCTION %s SECURITY DEFINER',r.name);
  EXECUTE format('ALTER FUNCTION %s RENAME TO %I',r.name,r.was);
 END LOOP;
END $$;
ALTER VIEW runtime_logical RESET (security_invoker);
ALTER VIEW runtime_history RESET (security_invoker);
ALTER VIEW runtime_recount RESET (security_invoker);
ALTER VIEW runtime_drift RESET (security_invoker);
ALTER TABLE runtime_authority DROP COLUMN bell;
DROP FUNCTION runtime_aged, runtime_evidence_page, runtime_messages_of, runtime_audits, runtime_search,
 runtime_rules, runtime_occupy, runtime_group_differs, runtime_usage, runtime_members, runtime_private,
 runtime_settled_by_control, runtime_standing, runtime_require, runtime_mine, runtime_declared, runtime_owner,
 runtime_caller;
DROP TABLE runtime_account;
DELETE FROM runtime_schema WHERE version=11;
"""
# Version 10 taken back: nothing else refers to the terms of the writer.
BEFORE_10 = (
    BEFORE_11
    + """
DROP TABLE runtime_term;
DROP FUNCTION runtime_timeline, runtime_ended, runtime_last_term, runtime_open_term, runtime_refuse_term;
ALTER TABLE runtime_handover DROP COLUMN seal;
DROP FUNCTION runtime_sealed, runtime_seal, runtime_rows;
DELETE FROM runtime_schema WHERE version=10;
"""
)
# Version 9 taken back: nobody can look up who decided what.
BEFORE_9 = (
    BEFORE_10
    + """
DELETE FROM runtime_record WHERE kind IN ('audit','alert','alert_notice');
DROP INDEX runtime_audit, runtime_audit_kind, runtime_audit_actor, runtime_audit_request,
 runtime_dead;
DROP FUNCTION runtime_forget_notes;
DELETE FROM runtime_schema WHERE version=9;
"""
)
# Version 8 taken back: the rules are gone, and the pins of the file with them. A file may then
# say anything, because the digests of version 7 are not made up again here.
BEFORE_8 = (
    BEFORE_9
    + """
DROP TABLE runtime_policy;
ALTER TABLE runtime_authority DROP COLUMN policy;
DROP FUNCTION runtime_set_policy, runtime_never_in_force, runtime_enter;
DELETE FROM runtime_record WHERE kind='replica' OR kind='meta'
 AND key IN ('coordination','release_policy','control_policy','control_basis');
DELETE FROM runtime_schema WHERE version=8;
"""
    + former(4, "runtime_enter")
    + former(6, "runtime_forget_nodes")
)
# Version 7 taken back: every event has its whole checkpoint, as versions 1 to 6 kept it.
BEFORE_7 = (
    BEFORE_8
    + """
CREATE TABLE whole AS SELECT scope,cursor,checkpoint FROM runtime_history;
DROP VIEW runtime_history;
UPDATE runtime_events e SET checkpoint=w.checkpoint FROM whole w
 WHERE w.scope=e.scope AND w.cursor=e.cursor AND e.base IS NOT NULL;
DROP TABLE whole, runtime_retention, runtime_retention_policy;
DROP INDEX runtime_dependent, runtime_accepted, runtime_inbound, runtime_whole, runtime_unproven,
 runtime_held_back;
DROP TRIGGER runtime_count_compacted ON runtime_record;
DROP FUNCTION runtime_diff, runtime_apply, runtime_link, runtime_declare, runtime_settled,
 runtime_entries, runtime_held, runtime_stays, runtime_going, runtime_records, runtime_statement,
 runtime_compact, runtime_continuous, runtime_unreferenced, runtime_retire, runtime_sweep;
ALTER TABLE runtime_events DROP COLUMN base, DROP COLUMN owner;
ALTER TABLE runtime_record DROP COLUMN request;
UPDATE runtime_record SET body=body-'ended_at' WHERE kind='archive';
DELETE FROM runtime_schema WHERE version=7;
"""
    + former(2, "runtime_log_change")
    + former(4, "runtime_publish")
    + former(5, "runtime_losses")
    + former(5, "runtime_recount")
    + """CREATE TRIGGER runtime_change_event AFTER INSERT OR UPDATE OR DELETE ON runtime_events
 FOR EACH ROW EXECUTE FUNCTION runtime_log_change('event');
"""
)
# Version 6 taken back: the registry is one record again, as version 5 kept it.
BEFORE_6 = """
UPDATE runtime_record m SET body=m.body||(SELECT jsonb_object_agg(key,value)
 FROM jsonb_each(jsonb_build_object(
 'manifests',(SELECT jsonb_object_agg(key,body->'manifest') FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='release' AND r.body?'manifest'),
 'published',(SELECT jsonb_object_agg(key,body->'published') FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='release' AND r.body?'published'),
 'decisions',(SELECT jsonb_object_agg(key,body) FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='release_decision'),
 'pins',(SELECT jsonb_object_agg(key,jsonb_build_object('release_id',body->'release_id',
    'revision',body->'release_revision')) FROM runtime_record r WHERE r.scope=m.scope
   AND r.kind='request' AND r.body->>'status' NOT IN ('completed','failed','cancelled')),
 'nodes',(SELECT jsonb_object_agg(key,body-'registration'-'fault'-'left') FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='node'),
 'evidence_ids',(SELECT jsonb_object_agg(key,(body->>'pos')::int-1) FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='release_evidence'),
 'evidence',(SELECT jsonb_agg(body-ARRAY['pos','position','position_pos','position_chain']
    ORDER BY (body->>'pos')::int) FROM runtime_record r
   WHERE r.scope=m.scope AND r.kind='release_evidence'),
 'positions',(SELECT jsonb_object_agg(position,jsonb_build_object('source',position,'evidence',items))
   FROM (SELECT body->>'position' position,jsonb_agg(body-ARRAY['pos','position','position_pos',
      'position_chain']||jsonb_build_object('chain',body->'position_chain')
      ORDER BY (body->>'position_pos')::int) items FROM runtime_record r
     WHERE r.scope=m.scope AND r.kind='release_evidence' GROUP BY 1) feeds))) WHERE value<>'null')
 WHERE m.kind='meta' AND m.key='release';
DELETE FROM runtime_record WHERE kind IN ('release','release_decision','release_evidence',
 'release_feed','node');
DROP INDEX runtime_bound, runtime_evidence, runtime_evidence_position;
DROP FUNCTION runtime_remove_node, runtime_forget_nodes;
DELETE FROM runtime_schema WHERE version=6;
"""
# What the releases before the version table left behind: their tables without the later ones.
OLDER = (
    BEFORE_7
    + """
DROP INDEX runtime_bound, runtime_evidence, runtime_evidence_position;
DROP FUNCTION runtime_remove_node, runtime_forget_nodes;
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
)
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


def registry(args):
    """Version 6 takes the registry of a deployment apart that is in the middle of its work.
    `DEVDESK_SCHEMA5_HOST`: a Host that still writes version 5 instead of an imitation."""
    with managed(args, change=stateful) as (pool, releases):
        host, old_host = pool.host, os.environ.get("DEVDESK_SCHEMA5_HOST")
        pool.host = Path(old_host) if old_host else host
        pool.start("control")
        runtime = pool.start("runtime")
        old = releases.first()
        for n in range(70):
            pool.submit(f"plain {n}")
        until(lambda: pool.sql(OPEN) == "0", 120)
        waiting = pool.submit("ask card", interaction_mode="interactive")
        question = pool.wait(waiting, "waiting_interaction")["interaction"]
        new = releases.stage("revision")
        releases.ready(new)
        releases.promote(new)
        stop(runtime)
        queued = pool.submit("plain queued")
        first = releases.manage("evidence")
        before = releases.manage("status")
        halted(pool)
        if not old_host:
            pool.sql(BEFORE_7 + BEFORE_6)
        assert "pins" in pool.sql("SELECT body FROM runtime_record WHERE key='release'")
        report = pool.migrate(host=host)
        assert (report["from"], report["steps"]) == (5, ALL[5:]), report
        pool.host = host
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(queued)["release_id"] == new
        answer = dict(interaction_id=question["interaction_id"], answer={}, action="confirm")
        pool.rpc(
            "respond",
            "reviewer",
            request_id=waiting,
            command_id=uuid.uuid4().hex,
            revision=question["revision"],
            **answer,
        )
        assert pool.settled(waiting)["release_id"] == old
        after = releases.manage("status")
        for name in ("revision", "active", "decisions", "manifests", "source"):
            assert after[name] == before[name], name
        # The feeds go on where they were. No reader has to start again.
        assert releases.manage("evidence") == first
        assert len(first["items"]) == 64
        rest = releases.manage(
            "evidence",
            after=64,
            source=first["source"],
            previous=first["items"][-1]["chain"],
        )
        assert rest["next_cursor"] == after["evidence_cursor"] == 72
        assert len({i["id"] for i in first["items"] + rest["items"]}) == 72


def bounded(args):
    """Version 7 takes over events with whole checkpoints and records without their request. All of
    them can be reduced afterwards. `DEVDESK_SCHEMA6_HOST`: a Host that still writes version 6."""
    old_host = os.environ.get("DEVDESK_SCHEMA6_HOST")
    for layout in (1, 2):
        with scene(args, change=stateful) as pool:
            host = pool.host
            pool.host = Path(old_host) if old_host else host
            control = pool.start("control")
            if layout == 2:
                stop(control)
                retention.script(pool, "backfill")
                retention.script(pool, "activate")
                pool.start("control")
            pool.start("runtime")
            done = [pool.submit(title) for title in ("steps 20", "keep kept", "steps 3")]
            answered = question(pool)
            waiting = pool.submit("ask later", interaction_mode="interactive")
            pool.wait(waiting, "waiting_interaction")
            retention.confirm(pool, answered)
            done.append(answered)
            for rid in done:
                ended = pool.settled(rid)
                assert ended["status"] == "completed", ended
            documents = {rid: pool.archive(rid) for rid in done}
            halted(pool)
            if not old_host:
                pool.sql(BEFORE_7)
            report = pool.migrate(host=host)
            assert (report["from"], report["steps"]) == (6, ALL[6:]), report
            pool.host = host
            pool.cfg["retention"] = retention.policy()
            pool.start("control")
            pool.start("runtime")
            # An open request goes on with whole and changed checkpoints in one history.
            retention.confirm(pool, waiting)
            assert pool.settled(waiting)["status"] == "completed"
            documents[waiting] = pool.archive(waiting)
            retention.gone(pool, *documents)
            for rid, document in documents.items():
                assert pool.archive(rid) == document
            assert retention.audited(pool)["requests"] == len(documents)


def rules(args):
    """Version 8 takes over the values the deployment works with, and only from a file that has
    them. `DEVDESK_SCHEMA7_HOST`: a Host that still writes version 7."""
    old_host = os.environ.get("DEVDESK_SCHEMA7_HOST")
    settings = {"concurrency": 5, "limits": {"tenant": {"queue": 20}}}
    with managed(args, control_policy={"version": 1}, **settings) as (pool, releases):
        host = pool.host
        pool.host = Path(old_host) if old_host else host
        pool.start("control")
        pool.start("runtime")
        old = releases.first()
        rid = pool.submit("plain")
        assert pool.settled(rid)["status"] == "completed"
        halted(pool)
        path = pool.root / "signed-policy.json"
        path.touch(mode=0o600)
        path.write_text(json.dumps(pool.cfg))
        catalog = runpy.run_path(str(ROOT / "scripts/domain/catalog.py"))
        if not old_host:
            scheduler = {"concurrency": 5, "queue_limit": 1000, "retry_limit": 8}
            pins = {
                "scheduler": scheduler,
                "control_policy": catalog["policy_digest"](pool.cfg),
            }
            for key, body in pins.items():
                pool.sql(
                    f"""{BEFORE_8 if key == "scheduler" else ""}
                    INSERT INTO runtime_record(scope,kind,key,body)
                     SELECT scope,'meta','{key}','{json.dumps(body)}' FROM runtime_authority"""
                )
        # What was decided before is found where the new decisions are.
        command = {"op": "promote", "reason": "from before"}
        for kind, body in {
            "admission_audit": {"at": 5, "actor": "admin", "paused": True, "revision": 1},
            "release_audit": {"at": 6, "principal": "admin", "command": command},
        }.items():
            pool.sql(
                f"""INSERT INTO runtime_record(scope,kind,key,body)
                 SELECT scope,'{kind}','old','{json.dumps(body)}' FROM runtime_authority"""
            )
        report = pool.migrate(host=host)
        assert (report["from"], report["steps"]) == (7, ALL[7:]), report
        pool.host = host
        # A Runtime waits for the first Control, and a file with other values is refused.
        waiting = pool.start("runtime")
        for code, field, wrong in (
            ("scheduler_policy_mismatch", "concurrency", 6),
            ("control_policy_drift", "agents", {"clerk": {}}),
        ):
            before = pool.cfg.pop(field, None)
            pool.cfg[field] = wrong
            refused(pool, "control", code, code)
            del pool.cfg[field]
            if before is not None:
                pool.cfg[field] = before
        assert waiting.poll() is None
        assert pool.sql("SELECT policy FROM runtime_authority") == "0"
        pool.start("control")
        shown = pool.rpc("policy", "admin")
        assert shown["revision"] == 1 and shown["credentials_from"] == "store"
        assert shown["values"]["concurrency"] == 5
        assert shown["values"]["limits"] == settings["limits"]
        assert len(shown["credentials"]) == len(pool.tokens)
        earlier = pool.rpc("audit", "admin", until=7)["items"]
        assert [(r["kind"], r["action"], r["actor"], r.get("reason")) for r in earlier] == [
            ("release", "promote", "admin", "from before"),
            ("admission", "pause", "admin", None),
        ], earlier
        # The releases of before still count, and so do the requests.
        releases.ready(old)
        assert pool.rpc("get", request_id=rid)["status"] == "completed"
        assert pool.settled(pool.submit("plain"))["status"] == "completed"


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
            "registry": registry,
            "bounded": bounded,
            "rules": rules,
        },
    )
