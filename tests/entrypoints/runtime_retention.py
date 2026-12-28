"""M3.5: a history that ends. Finished requests are reduced to a signed archive, files nobody uses
go, and everything that still matters stays: open work, evidence, the way back."""

import base64
import hashlib
import json
import os
import runpy
import subprocess
import tempfile
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path

from domain_runtime import ROOT, infrastructure, until
from runtime_pool import crash, post, stop
from runtime_idle import question
from runtime_saga import pool_sql
from runtime_scenes import main, scene
from runtime_semantics import stateful
from runtime_tools_kit import STOCK, Round, balances, deployment, provisioned

AUDIT = runpy.run_path(str(ROOT / "scripts/domain/retention.py"))
WINDOW = 3000


def policy(revision=1, seed=None, **windows):
    windows = {"finished_ms": WINDOW, "repeat_ms": WINDOW, **windows}
    key = seed or base64.b64encode(os.urandom(32)).decode()
    return {"revision": revision, "signing_key": key, **windows}


def refused(code, act):
    try:
        act()
    except AssertionError as error:
        assert code in str(error), error
    else:
        raise AssertionError(f"{code} was expected")


def one(pool, query):
    return json.loads(pool.sql(f"SELECT coalesce(to_jsonb(({query})),'null')"))


def scope(pool):
    return pool.sql("SELECT scope FROM runtime_authority")


def reduced(pool, rid):
    return one(
        pool,
        f"SELECT body->'compacted' FROM runtime_record WHERE kind='archive' AND key='{rid}'",
    )


def gone(pool, *requests, seconds=60):
    for rid in requests:
        until(lambda rid=rid: reduced(pool, rid), seconds)
        assert one(
            pool, f"SELECT count(*) FROM runtime_events WHERE request_id='{rid}'"
        ) == 0


def psql(pool):
    return [*"docker exec -i".split(), pool.database, *"psql -U postgres".split()]


def audited(pool):
    """The audit of the operator, with every document read from the object store."""
    key = one(
        pool,
        """SELECT policy->'public_key' FROM runtime_retention_policy
           ORDER BY revision DESC LIMIT 1""",
    )
    assert pool.sql("SELECT count(*) FROM runtime_drift") == "0"
    return AUDIT["audit"](scope(pool), [key], psql(pool), pool.cfg)


def records(pool, rid):
    """The records that were filed with a reduced request, by kind."""
    entry = pool.rpc("archive", "admin", request_id=rid, document="records")
    data = json.loads(base64.b64decode(entry["content_base64"]))
    assert data["request_id"] == rid
    return {r["kind"]: r["body"] for r in data["records"]}


def confirm(pool, rid):
    """The answer to the question of a request."""
    q = pool.rpc("get", request_id=rid)["interaction"]
    pool.rpc(
        "respond",
        "reviewer",
        request_id=rid,
        command_id=uuid.uuid4().hex,
        interaction_id=q["interaction_id"],
        revision=q["revision"],
        answer={},
        action="confirm",
    )


def feed(pool, cursor, role="requester"):
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen

    query = "&".join(f"{k}={v}" for k, v in {**pool.scope, "cursor": cursor}.items())
    request = Request(
        f"{pool.url}/service/feed?{query}",
        headers={"Authorization": "Bearer " + pool.tokens[role]},
    )
    try:
        return json.load(urlopen(request, timeout=30))
    except HTTPError as error:
        return json.load(error)["error"]


def basic(args):
    """Nothing goes without a policy. With one, an ended request becomes its archive, and callers
    learn that instead of a gap."""
    with scene(args, change=stateful) as pool:
        control = pool.start("control")
        runtime = pool.start("runtime")
        early = feed(pool, 0)
        plain = pool.submit("plain")
        steps = pool.submit("steps 40")
        file = pool.upload()
        read = pool.submit("read 1", files=[file])
        waiting = question(pool)
        for rid in (plain, steps, read):
            assert pool.settled(rid)["status"] == "completed"
        # A worker that dies leaves a lost lease behind, which has to stay counted.
        lost = pool.submit("slow 1500")
        until(lambda: pool.row(lost)["status"] == "running")
        crash(runtime)
        runtime = pool.start("runtime")
        assert pool.settled(lost)["status"] == "completed"
        losses = pool.rpc("health", "admin")["progress"]["lease_losses"]
        assert losses >= 1
        before = {rid: pool.archive(rid) for rid in (plain, steps, read, lost)}
        whole = one(
            pool,
            f"""SELECT jsonb_agg(jsonb_set(event,'{{checkpoint}}',checkpoint) ORDER BY revision)
                FROM runtime_history WHERE request_id='{steps}'""",
        )
        assert before[steps]["events"] == whole
        cursor = feed(pool, 0)["next_cursor"]
        time.sleep(2 * WINDOW / 1000)
        assert pool.sql("SELECT count(*) FROM runtime_retention") == "0"
        assert len(pool.timeline(plain)) == len(before[plain]["events"])

        stop(control)
        pool.cfg["retention"] = policy()
        # Two of them want to do the same work.
        pool.start("control")
        original = pool.url
        control = pool.start("control")
        gone(pool, plain, steps, read, lost)
        for rid, document in before.items():
            assert pool.archive(rid) == document
            kinds = records(pool, rid)
            assert kinds["request"]["id"] == rid and "submission" in kinds
            for method in ("get", "events", "cancel"):
                extra = {"command_id": "x"} if method == "cancel" else {}
                refused(
                    "request_archived",
                    lambda m=method, r=rid, e=extra: pool.rpc(m, request_id=r, **e),
                )
            refused("denied", lambda r=rid: pool.rpc("get", "approver", request_id=r))
        assert "external_fact" in records(pool, read), records(pool, read).keys()
        assert reduced(pool, read)["objects"], "the files of an archive are known"

        # A reader that missed something is told so, and a new one begins where nothing is missing.
        assert feed(pool, cursor)["data"]["code"] == "resync_required"
        begin = feed(pool, 0)
        assert begin["compacted_through"] > 0 and "compacted_through" not in early
        listed = pool.rpc("requests")
        assert [i["request_id"] for i in listed["items"]] == [waiting]
        assert "items" in feed(pool, listed["feed_cursor"])

        # What was open goes on, but a removed request still owns its key.
        confirm(pool, waiting)
        assert pool.settled(waiting)["status"] == "completed"
        gone(pool, waiting)
        assert "command" in records(pool, waiting)
        key = uuid.uuid4().hex
        ask = {"input": {"title": "plain"}, "request_key": key}
        def submit_at(url):
            payload = {"method": "service.submit", "params": dict(pool.scope, **ask)}
            return post(url, pool.tokens["requester"], "/rpc", payload)["result"]["request_id"]

        with ThreadPoolExecutor(max_workers=2) as workers:
            first, repeated = workers.map(submit_at, (original, pool.url))
            assert repeated == first == pool.rpc("submit", **ask)["request_id"]
            gone(pool, first)
            # Replaying through either Control after the receipt expired must not create an order.
            list(workers.map(lambda url: refused("idempotency_conflict", lambda: submit_at(url)),
                             (original, pool.url)))
        refused("idempotency_conflict",
                lambda: pool.rpc("submit", request_key=key, input={"title": "different"}))
        assert pool.rpc("submit", **dict(ask, request_key=uuid.uuid4().hex))["request_id"] != first

        health = pool.rpc("health", "admin")
        assert health["progress"]["lease_losses"] >= losses
        assert health["retention"]["requests"] >= 6 and not health["retention"]["held"]
        result = audited(pool)
        assert result["requests"] >= 6 and result["documents_read"]
        tampered(pool, steps)


def agents(args):
    """The writes of an agent keep a request whole until each of them is carried out or taken back.
    Its receipts and the account of its turns go with it, and not before."""
    left = {
        "undo": {"status": "failed", "undo": {"stock": {"units": 1}}},
        "approved": {"round": {"calls": {"a": {"state": "committed"}, "b": {"state": "approved"}}}},
        "pending": {"round": {"calls": {"a": {"state": "pending"}}}},
        "turn": {"round": {"model_reservation": "slot"}},
    }
    # What a completed request wrote is never taken back, so its inverse holds nothing.
    over = {"undo": {"stock": 1}, "round": {"calls": {"a": {"state": "committed"}, "b": {"state": "rejected"}}}}
    with scene(args) as pool:
        control = pool.start("control")
        pool.start("runtime")
        done = {name: pool.submit("plain") for name in (*left, "over")}
        for name, rid in done.items():
            assert pool.settled(rid)["status"] == "completed"
            pool.archive(rid)
            body = json.dumps(left.get(name, over))
            pool.edit(f"""UPDATE runtime_record SET body=body||'{body}'
                WHERE kind='request' AND key='{rid}'""")
            for kind in ("tool_command", "agent_command", "agent_delivery", "agent_cost"):
                named = json.dumps({"request": rid, "request_id": rid})
                pool.edit(f"""INSERT INTO runtime_record(scope,kind,key,body,request)
                    VALUES('{scope(pool)}','{kind}','{kind}-{rid}','{named}','{rid}')""")
        stop(control)
        pool.cfg["retention"] = policy()
        pool.start("control")
        gone(pool, done.pop("over"))

        def named():
            held = pool.rpc("health", "admin")["retention"]["oldest_held"]
            return {h["request_id"]: h["code"] for h in held}

        until(lambda: named() == dict.fromkeys(done.values(), "agent_open"), 60)
        for rid in done.values():
            assert one(pool, f"SELECT count(*) FROM runtime_record WHERE request='{rid}'") >= 4
            pool.edit(f"""UPDATE runtime_record SET body=body||'{json.dumps(over | {"undo": None})}'
                WHERE kind='request' AND key='{rid}'""")
        gone(pool, *done.values())
        for rid in done.values():
            kinds = records(pool, rid)
            assert {"tool_command", "agent_command", "agent_delivery", "agent_cost"} <= set(kinds)
            assert one(pool, f"SELECT count(*) FROM runtime_record WHERE key LIKE '%-{rid}'") == 0
        audited(pool)


def written(args):
    """The same with an agent that really wrote. It is over once the request is completed or
    what it wrote was taken back."""
    with deployment(args, retention=policy()) as pool:
        provisioned(pool)
        idle, back, kept = (Round(pool, name) for name in ("idle", "back", "kept"))
        for work in (back, kept):
            work.issue("stock.bolt", 1)
            work.approve()
            assert work.issue("stock.bolt", 1)["status"] == "committed"
        idle.deliver()
        kept.deliver()
        about = {"request_id": back.id, "command_id": uuid.uuid4().hex}
        pool.rpc("cancel", **about)
        plan = pool.rpc("agent.review_rollback", "compensator", **about)
        undo = {"digest": plan["digest"], **about}
        done = pool.rpc("agent.rollback", "compensator", **undo)
        gone(pool, idle.id, back.id)
        assert {"agent_command", "agent_delivery"} <= set(records(pool, idle.id))
        # The receipts went together with their request, and nothing can be taken back twice.
        filed = records(pool, back.id)
        assert {"request", "tool_command", "agent_command", "rollback"} <= set(filed), filed.keys()
        assert filed["rollback"]["result"] == done
        refused("stale", lambda: pool.rpc("agent.rollback", "compensator", **undo))
        assert balances(pool) == {**STOCK, "stock.bolt": STOCK["stock.bolt"] - 1, "issued": 1}

        gone(pool, kept.id)
        assert {"request", "tool_command"} <= set(records(pool, kept.id))
        assert balances(pool)["stock.bolt"] == STOCK["stock.bolt"] - 1
        audited(pool)


def tampered(pool, rid):
    """The audit notices what was changed behind its back."""
    where = f"WHERE kind='archive' AND key='{rid}'"
    old = pool.sql(f"SELECT body FROM runtime_record {where}")
    for change in (
        """jsonb_set(body,'{compacted,events}','1')""",
        """jsonb_set(body,'{sha256}',to_jsonb(repeat('0',64)))""",
    ):
        pool.edit(f"UPDATE runtime_record SET body={change} {where}")
        try:
            audited(pool)
        except ValueError as error:
            assert str(error) in ("history_incomplete", "statement_differs"), error
        else:
            raise AssertionError("the audit did not notice")
        pool.edit(f"UPDATE runtime_record SET body=$old${old}$old$ {where}")
    audited(pool)


def script(pool, name, **values):
    """An operator script of the runtime schema, as the owner runs it."""
    source = f"{pool.database}:/tmp/runtime"
    subprocess.run(["docker", "cp", str(ROOT / "sql/runtime"), source], check=True)
    values = {"scope": scope(pool), **values}
    options = [part for k, v in values.items() for part in ("-v", f"{k}={v}")]
    command = [*psql(pool), "-XAtq", "-v", "ON_ERROR_STOP=1", *options]
    done = subprocess.run(
        [*command, "-f", f"/tmp/runtime/{name}.sql"], capture_output=True, text=True
    )
    return done.stdout.strip()


def rotated(args):
    """A new epoch begins on a reduced history, and not on one with a hole in it."""
    for layout in (1, 2):
        with scene(args, retention=policy()) as pool:
            control = pool.start("control")
            suffix = ""
            if layout == 2:
                stop(control)
                script(pool, "backfill")
                script(pool, "activate")
                assert pool.sql("SELECT phase FROM runtime_layout") == "active"
                suffix = "_v2"
                control = pool.start("control")
            runtime = pool.start("runtime")
            old = [pool.submit(f"steps {n}") for n in range(4)]
            gone(pool, *old)
            fresh = pool.submit("steps 5")
            pool.settled(fresh)
            waiting = pool.submit("slow 100")
            pool.settled(waiting)
            cursor = feed(pool, 0)["next_cursor"]
            for process in (control, runtime):
                stop(process)
            pool.sql("UPDATE runtime_authority SET enabled=false")
            before = pool.cfg["generation"]
            after = uuid.uuid4().hex

            def rotate(generation=after, old=before):
                return script(
                    pool,
                    "rotate" + suffix,
                    source_digest=script(pool, "witness" + suffix),
                    old_generation=old,
                    new_generation=generation,
                    watermark=pool.sql("SELECT cursor FROM runtime_authority"),
                )

            # Without one event, or without one statement, there is no proof.
            for hole in (
                f"DELETE FROM runtime_events WHERE request_id='{fresh}' AND revision=2",
                f"DELETE FROM runtime_record WHERE kind='archive' AND key='{old[0]}'",
                "UPDATE runtime_retention SET events=events-1",
            ):
                pool.sql("CREATE TABLE kept_r AS TABLE runtime_record; "
                         "CREATE TABLE kept_e AS TABLE runtime_events; "
                         "CREATE TABLE kept_t AS TABLE runtime_retention;" + hole)
                assert rotate() == "", hole
                pool.sql("""SET session_replication_role=replica;
                    TRUNCATE runtime_record, runtime_events, runtime_retention;
                    INSERT INTO runtime_record SELECT * FROM kept_r;
                    INSERT INTO runtime_events SELECT * FROM kept_e;
                    INSERT INTO runtime_retention SELECT * FROM kept_t;
                    DROP TABLE kept_r, kept_e, kept_t""")
            assert rotate() == after
            pool.cfg["generation"] = after
            pool.start("control")
            pool.start("runtime")
            assert feed(pool, cursor)["data"]["code"] == "resync_required"
            assert feed(pool, 0)["next_cursor"] > cursor
            assert pool.archive(old[3])["events"][-1]["type"] == "request.completed"
            # The chain goes on over the change of the epoch.
            gone(pool, fresh, waiting)
            pool.submit("plain")
            assert audited(pool)["requests"] >= 6
            print(f"  layout {layout} OK", flush=True)


def interrupted(args):
    """The process dies before or after each step that writes. Nothing is lost and nothing is
    done twice."""
    from runtime_saga_faults import Proxy

    settings = {"retention": policy(objects_ms=2000)}
    with scene(args, change=stateful, **settings) as pool:
        gate = Proxy(pool)
        direct = pool.cfg["database"]
        control = pool.start("control")
        pool.start("runtime")
        documents = {}
        for phase, before in (
            ("runtime_records", True),
            ("runtime_statement", True),
            ("runtime_compact", True),
            ("runtime_compact", False),
            ("runtime_retire", True),
            ("runtime_retire", False),
            ("runtime_sweep", True),
            ("runtime_sweep", False),
        ):
            file = pool.upload()
            unused = pool.upload()
            rid = pool.submit("read 1", files=[file])
            assert pool.settled(rid)["status"] == "completed"
            documents[rid] = pool.archive(rid)
            stop(control)
            gate.arm(phase, before=before)
            pool.cfg["database"] = gate.dsn
            control = pool.start("control")
            until(lambda: gate.phase is None, 60)
            crash(control)
            pool.cfg["database"] = direct
            control = pool.start("control")
            gone(pool, rid)
            for name, document in documents.items():
                assert pool.archive(name) == document, (phase, before)
            audited(pool)
            until(lambda: not uploads(pool, unused), 60)
            print(f"  {phase} {'before' if before else 'after'} OK", flush=True)
        numbers = pool.sql(
            """SELECT count(*)=max(n) AND count(DISTINCT n)=count(*) FROM (SELECT
               (body#>>'{compacted,number}')::int n FROM runtime_record WHERE body?'compacted') x"""
        )
        assert numbers == "t"


def uploads(pool, file):
    return one(
        pool,
        f"SELECT count(*) FROM runtime_record WHERE kind='upload' AND body->>'file_id'='{file}'",
    )


def stored(pool):
    """The digests of the bytes that are in the object store."""
    home = pool.root / "minio/runtime" / scope(pool)
    return {path.name for path in home.iterdir()}


def files(args):
    """A file somebody uses stays, also with a reduced request. One that nobody took goes, and a
    request that takes it at the last moment either gets it or is told."""
    window = 2000
    with scene(args, change=stateful, retention=policy(objects_ms=window)) as pool:
        pool.start("control")
        pool.start("runtime")
        taken = pool.upload()
        rid = pool.submit("read 1", files=[taken])
        pool.settled(rid)
        digest = one(
            pool,
            f"SELECT body#>'{{reference,sha256}}' FROM runtime_record WHERE kind='upload' AND body->>'file_id'='{taken}'",
        )
        accepted, late = [], 0
        for n in range(12):
            file = pool.upload()
            time.sleep((window + 250 * (n - 4)) / 1000)
            try:
                accepted.append(pool.submit("read 1", files=[file]))
            except AssertionError as error:
                assert "denied" in str(error), error
                late += 1
        assert accepted and late, (len(accepted), late)
        gone(pool, rid, *accepted)
        for request in accepted:
            assert reduced(pool, request)["status"] == "completed", request
        # The records of the upload and of the bytes go after one more window.
        until(
            lambda: pool.sql(
                """SELECT count(*) FROM runtime_record WHERE kind='object.gc'
                   OR kind='object' AND body->>'state'<>'pinned'"""
            )
            == "0",
            60,
        )
        assert digest in reduced(pool, rid)["objects"]
        pinned = json.loads(
            pool.sql(
                """SELECT json_agg(body->>'physical') FROM runtime_record
                   WHERE kind='object' AND body->>'state'='pinned'"""
            )
        )
        assert stored(pool) == set(pinned), "bytes without a record or the other way round"
        audited(pool)
        print(f"  {len(accepted)} taken in time, {late} too late", flush=True)


def delegated(args):
    """A child is reduced while its parent is away. The parent still gets the answer, once."""
    import runtime_directory as directory

    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="devdesk-retention-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        homes = [root / "first", root / "second"]
        for home in homes:
            home.mkdir()
        (_, near), (name, far) = [
            stack.enter_context(infrastructure(home)) for home in homes
        ]
        far = {**far, "retention": policy()}
        parent, child = directory.peers(stack, root, near, args, "outbox", far)
        child.database = name
        child.sql = lambda text: pool_sql(child, text)
        control = parent.start("control")
        parent.start("runtime")
        rid = parent.rpc("submit", input={"title": "transfer"}, request_key="one")
        rid = rid["request_id"]
        parent.public_wait(rid, "waiting_child")
        until(lambda: child.rpc("health", "admin")["active"] == 1)
        stop(control)
        child.start("runtime")
        [inner] = until(
            lambda: json.loads(
                child.sql(
                    """SELECT coalesce(json_agg(key),'[]') FROM runtime_record
                       WHERE kind='archive' AND body?'compacted'"""
                )
            ),
            60,
        )
        answer = one(child, "SELECT body->'answer' FROM runtime_record WHERE kind='delegate_in'")
        assert answer["request_id"] == inner and answer["status"] == "completed"
        parent.start("control")
        assert parent.wait(rid, "completed")["result"]["title"] == "transfer"
        types = [e["type"] for e in parent.archive(rid)["events"]]
        assert types.count("delegation.accepted") == 1, types
        assert child.sql("SELECT cursor FROM runtime_authority") == str(
            child.rpc("health", "admin")["retention"]["events"]
        ), "the child did not run twice"


TABLES = ("runtime_record", "runtime_events", "runtime_change", "runtime_fact")
WAVES, WAVE = 6, 60


def size(pool):
    """Bytes of the rows that are there, and bytes on disk once dead rows can be used again."""
    pool.sql("VACUUM")
    rows, disk = {}, {}
    for table in TABLES:
        rows[table] = int(
            pool.sql(f"SELECT coalesce(sum(pg_column_size(t.*)),0) FROM {table} t")
        )
        parts = f"SELECT '{table}'::regclass relid UNION SELECT relid FROM pg_partition_tree('{table}')"
        disk[table] = int(
            pool.sql(f"SELECT sum(pg_total_relation_size(relid)) FROM ({parts}) p")
        )
    return rows, disk


def growth(args):
    """How much each request leaves behind in the database, wave after wave. Also runs with a
    program from before the policy, which ignores it."""
    report = {}
    for layout in (1, 2):
        with scene(args, retention=policy(), parallel_requests=4) as pool:
            control = pool.start("control")
            able = pool.sql("SELECT to_regclass('runtime_retention') IS NOT NULL") == "t"
            if layout == 2:
                stop(control)
                script(pool, "backfill")
                script(pool, "activate")
                pool.start("control")
            pool.start("runtime")
            pool.sql("ALTER SYSTEM SET autovacuum=off; SELECT pg_reload_conf()")
            waves, (rows, disk) = [], size(pool)
            for _ in range(WAVES):
                requests = [pool.submit("steps 10") for _ in range(WAVE)]
                busy = "SELECT count(*) FROM runtime_record WHERE kind='archive' AND"
                left = "NOT body?'compacted'" if able else "NOT body?'sha256'"
                last = requests[-1]
                until(lambda: pool.row(last)["status"] == "completed" if not able else reduced(pool, last), 120)
                until(lambda: pool.sql(f"{busy} {left}") == "0", 120)
                after = size(pool)
                waves.append(
                    {
                        "rows": round(sum(after[0].values()) - sum(rows.values())) // WAVE,
                        "disk": round(sum(after[1].values()) - sum(disk.values())) // WAVE,
                        **{t[8:]: (after[0][t] - rows[t]) // WAVE for t in TABLES},
                    }
                )
                rows, disk = after
                print(f"  layout {layout}: bytes for each request {waves[-1]}", flush=True)
            report[layout] = waves
            if able:
                first, end = waves[1]["rows"], waves[-1]["rows"]
                assert abs(end - first) < 0.1 * first, "what a request leaves is constant"
                assert waves[-1]["events"] == 0, waves[-1]
    (args.out / "growth.json").write_text(json.dumps(report, indent=2))


CASES = {
    "basic": basic,
    "growth": growth,
    "delegated": delegated,
    "agents": agents,
    "written": written,
    "rotated": rotated,
    "interrupted": interrupted,
    "files": files,
}

if __name__ == "__main__":
    main(__doc__, CASES)
