"""AH-07, AH-09: the primary of the database dies while requests keep coming, and Patroni replaces
it. Nothing that was confirmed to a caller is missing, the old primary confirms nothing any more,
and without a standby nothing is confirmed at all.

  python3 tests/entrypoints/runtime_failover.py crash --rounds 3 --host H --out D

The clients keep their own list of what was confirmed to them, outside of the system. Every
scenario has a database of its own: three servers under Patroni with its default times.
"""

import argparse
import collections
import contextlib
import copy
import json
import secrets
import shlex
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import runtime_patroni as patroni
import runtime_invariants
import runtime_saga as saga
from domain_runtime import ROOT, until
from runtime_clients import ask, refused, said
from runtime_members import get
from runtime_pool import crash as gone
from runtime_pool import stop
from runtime_receipts import Signers
from runtime_scenes import Scene

# What the plan agreed on, from the crash to the next confirmation.
AGREED = 120
ACCOUNT = "runtime_application"
REFUSED = "database.term_refused"


@contextlib.contextmanager
def deployment(args, prefix="pg-", **settings):
    """Control and Runtime with an account of their own on a database under Patroni."""
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="devdesk-failover-") as tmp:
        root = Path(tmp)
        with (
            patroni.infrastructure(root, prefix=prefix) as (database, cfg),
            # A step that is under way when the primary dies has time until the next one is there.
            Scene(root, "", cfg, args, **{"lease_ms": 120000, **settings}) as pool,
        ):
            pool.servers = database
            pool.sql = database.sql
            pool.cfg["durability"] = database.durability()
            limited(pool)
            yield pool


def limited(pool):
    """The owner makes the tables. The services get an account that may do less."""
    stop(pool.start("control"))
    pool.processes.clear()
    pool.sql(
        f"CREATE ROLE {ACCOUNT} LOGIN PASSWORD '{pool.servers.secret}'; GRANT pg_monitor TO {ACCOUNT}"
    )
    pool.migrate("--application", ACCOUNT)
    pool.cfg["database"] = pool.servers.address(ACCOUNT)


class Callers:
    """Clients that submit without a pause, each request under its own key until it is confirmed.
    `confirmed` holds what the answers said, with the time of each answer."""

    def __init__(self, pool, urls, count=4):
        self.pool, self.urls = pool, urls
        self.confirmed, self.unsure, self.codes = {}, set(), set()
        self.asked = 0
        self.lock = threading.Lock()
        self.done = threading.Event()
        self.threads = [
            threading.Thread(target=self.run, args=(n,), daemon=True)
            for n in range(count)
        ]

    def __enter__(self):
        for thread in self.threads:
            thread.start()
        return self

    def __exit__(self, *_):
        self.done.set()
        for thread in self.threads:
            thread.join(120)
            assert not thread.is_alive()

    def run(self, number):
        # Each caller has its own view of the deployment, as `pool.url` changes.
        mine = copy.copy(self.pool)
        turn = number
        while not self.done.is_set():
            key = uuid.uuid4().hex
            title = "steps 2 " + key
            with self.lock:
                self.asked += 1
            while True:
                mine.url = self.urls[turn % len(self.urls)]
                try:
                    status, headers, body = ask(
                        mine, "submit", input={"title": title}, request_key=key
                    )
                except OSError as error:
                    status, body = None, {"error": {"data": {"code": repr(error)}}}
                if status == 200:
                    with self.lock:
                        self.confirmed[key] = (
                            time.monotonic(),
                            body["result"]["request_id"],
                            title,
                        )
                        self.unsure.discard(key)
                    break
                with self.lock:
                    self.unsure.add(key)
                    self.codes.add(body["error"]["data"]["code"])
                turn += 1
                # Do not crowd out the next administrative probe while the
                # queue drains. Keep the original request key across retries.
                backoff = 0.25
                if status in (429, 503) and "Retry-After" in headers:
                    backoff = max(backoff, int(headers["Retry-After"]))
                if self.done.wait(backoff):
                    return
            self.done.wait(0.4)

    def before(self, moment):
        with self.lock:
            return {k: v for k, v in self.confirmed.items() if v[0] < moment}

    def next(self, moment, seconds=AGREED + 60):
        """Seconds until the first request that was asked for after this moment is confirmed."""

        def answered():
            with self.lock:
                later = [v[0] for v in self.confirmed.values() if v[0] > moment]
            return min(later, default=None)

        return until(answered, seconds) - moment


def kept(pool, confirmed):
    """Every confirmed request is there with the content it was confirmed with."""
    rows = json.loads(
        pool.sql(
            "SELECT coalesce(jsonb_object_agg(r.key,r.body#>>'{input,title}'),'{}')"
            " FROM runtime_record r WHERE kind='request'"
        )
    )
    missing = [k for k, (_, rid, title) in confirmed.items() if rows.get(rid) != title]
    assert not missing, (len(missing), missing[:5])
    return len(confirmed)


def finished(pool, confirmed):
    """All of them end, each step and each event exactly once. However many there are: only
    a minute without any progress is too long."""
    ids = {rid for _, rid, _ in confirmed.values()}
    assert len(ids) == len(confirmed) > 0

    def remaining():
        rows = pool.sql(
            "SELECT coalesce(json_agg(key),'[]') FROM runtime_record"
            " WHERE kind='request' AND body->>'status'<>'completed'"
        )
        return len(ids.intersection(json.loads(rows)))

    left = remaining()
    while left:
        left = until(lambda left=left: (n := remaining()) < left and [n], 60)[0]
    completed = json.loads(
        pool.sql(
            "SELECT coalesce(json_agg(request_id),'[]') FROM runtime_events"
            " WHERE event->>'type'='request.completed'"
        )
    )
    assert len(set(completed)) == len(completed), "duplicate completion events"
    assert ids.issubset(completed), "missing completion events"
    kept(pool, confirmed)
    scope = pool.sql("SELECT scope FROM runtime_authority")
    assert pool.sql(f"SELECT runtime_continuous('{scope}')") == "t"
    assert pool.sql("SELECT count(*) FROM runtime_drift") == "0"
    # The same from outside, with what the callers wrote down and the bytes in the store.
    facts = runtime_invariants.load(
        pool.sql,
        store={k: pool.cfg[k] for k in ("bucket", "access", "secret")},
        clients=[
            {"key": key, "id": rid, "input": {"title": title}}
            for key, (_, rid, title) in confirmed.items()
        ],
    )
    found = runtime_invariants.violations(facts)
    print("invariants:", json.dumps(runtime_invariants.counted(facts)), found, flush=True)
    assert not found, found


def machine(pool):
    """The whole machine with its Patroni."""
    lost = pool.servers.leader()
    lost.kill()
    return lost


def waiting(pool):
    """The machine, while commits wait for a standby that does not answer."""
    lost = pool.servers.leader()
    standby = pool.servers.named(pool.servers.standbys()[0])
    receiver = standby.sql("SELECT pid FROM pg_stat_wal_receiver")
    standby.exec("kill", "-STOP", receiver)
    stuck = "SELECT count(*) FROM pg_stat_activity WHERE wait_event='SyncRep'"
    until(lambda: int(lost.sql(stuck)) > 0, 10)
    lost.kill()
    standby.exec("kill", "-CONT", receiver)
    return lost


def server(pool):
    """Only PostgreSQL. Its Patroni lives and decides whether to start it again."""
    lost = pool.servers.leader()
    lost.exec("sh", "-c", "kill -9 $(head -1 /var/lib/postgresql/data/node/postmaster.pid)")
    return None


MOMENTS = {"machine": machine, "waiting": waiting, "server": server}


def callers_who_leave(pool, count):
    """Principals with a right of their own, one for each crash."""
    names = [f"leaver{n}" for n in range(count)]
    for name in names:
        pool.tokens[name] = secrets.token_hex(24)
        pool.cfg["tokens"][pool.tokens[name]] = {"principal": name, "role": "requester"}
    return names


def asks(pool, name, url):
    pool.url = url
    return ask(
        pool,
        "submit",
        name,
        input={"title": "steps 2 " + name},
        request_key="of-" + name,
    )


def acknowledged(call, stage):
    """Outside the fault window, retry only explicit backpressure with the same key."""
    deadline = time.monotonic() + 60
    while True:
        answer = call()
        if answer[0] == 200:
            return answer[2]["result"]
        if answer[0] == 429:
            data = answer[2]["error"]["data"]
            assert data["code"] == "queue_full" and data["retryable"] is True, data
            assert data["outcome"] == "not_applied", data
        else:
            data = refused(answer)
        delay = int(answer[1]["Retry-After"])
        print("retry", stage, data["code"], delay, flush=True)
        assert 0 < delay and time.monotonic() + delay < deadline, (stage, data)
        time.sleep(delay)


def withdraw(pool, name, url):
    """A right that is taken away right before the crash stays away."""
    acknowledged(lambda: asks(pool, name, url), name)
    more = dict(principal=name, expected_epoch=1, command_id=uuid.uuid4().hex)
    admin = copy.copy(pool)
    admin.scope = dict(pool.scope, role="requester", **more)
    result = acknowledged(lambda: ask(admin, "access.revoke", "admin"), "revoke")
    assert result["epoch"] == 2, result


def crash(args):
    """AH-07 with I6: the primary dies again and again under load, each time at another moment."""
    report = []
    with deployment(args) as pool:
        leavers = callers_who_leave(pool, args.rounds)
        urls = []
        for _ in range(2):
            pool.start("control")
            urls.append(pool.url)
            pool.start("runtime")
        generation = pool.sql("SELECT generation FROM runtime_authority")
        with Callers(pool, urls) as callers:
            for number in range(args.rounds):
                name = args.moment or list(MOMENTS)[number % len(MOMENTS)]
                seen = len(callers.confirmed)
                until(lambda seen=seen: len(callers.confirmed) > seen + 20, 60)
                withdraw(pool, leavers[number], urls[0])
                timeline = pool.servers.leader().state()["timeline"]
                lost = MOMENTS[name](pool)
                moment = time.monotonic()
                before = callers.before(moment)
                took = callers.next(moment + 0.5) + 0.5
                until(lambda: all(get(u + "/health")[0] == 200 for u in urls), 30)
                after = pool.servers.settled()
                row = {
                    "moment": name,
                    "seconds": round(took, 1),
                    "confirmed_before": kept(pool, before),
                    "timelines": [timeline, after.state()["timeline"]],
                    "primary": after.name,
                }
                print(json.dumps(row), flush=True)
                report.append(row)
                assert took < AGREED, row
                refusals = [asks(pool, leavers[number], url)[0] for url in urls]
                assert refusals == [403, 403], refusals
                if lost:
                    lost.back()
                    until(lambda lost=lost: lost.state().get("role") == "replica", 120)
        # Check the original confirmations before any recovery submission.
        before_drain = kept(pool, callers.confirmed)
        assert before_drain + len(callers.unsure) == callers.asked
        pool.url = urls[0]
        for key in sorted(callers.unsure):
            title = "steps 2 " + key
            receipt = acknowledged(
                lambda key=key, title=title: ask(
                    pool, "submit", input={"title": title}, request_key=key
                ),
                "drain",
            )
            callers.confirmed[key] = (time.monotonic(), receipt["request_id"], title)
            callers.unsure.remove(key)
        total = kept(pool, callers.confirmed)
        assert total == callers.asked == len({r[1] for r in callers.confirmed.values()})
        # Each revocation probe submitted exactly one additional request.
        rows = "SELECT count(*) FROM runtime_record WHERE kind='request'"
        assert int(pool.sql(rows)) == total + args.rounds
        finished(pool, callers.confirmed)
        assert pool.sql("SELECT generation FROM runtime_authority") == generation
        terms = pool.sql(
            "SELECT string_agg(timeline::text,',' ORDER BY timeline) FROM runtime_term"
        )
        current = str(pool.servers.leader().state()["timeline"])
        assert terms.split(",")[-1] == current, (terms, current)
        assert all(p.poll() is None for p in pool.processes)
        health = pool.rpc("health", "admin")
        assert health["database"]["mode"] == "managed", health["database"]
        assert not {"durability_off", "manager_unreachable"} & set(health["alerts"])
        told(pool, terms.split(","))
        busiest = calm(pool)
        summary = {
            "rounds": report,
            "confirmed_before_drain": before_drain,
            "reconciled": total - before_drain,
            "confirmed": total,
            "lost": 0,
            "asked": callers.asked,
            "unsure_at_the_end": len(callers.unsure),
            "answers_meanwhile": sorted(callers.codes),
            "terms": terms,
            "failed_claims_per_second": busiest,
        }
        print(json.dumps(summary), flush=True)
        (args.out / "crash.json").write_text(json.dumps(summary, indent=2))


def told(pool, terms):
    """The log has every change with its proof, and an alert says that the manager is paused."""
    control = pool.processes[0]
    opened = events(pool, control, "database.term")
    assert [str(row["timeline"]) for row in opened] == terms, opened
    assert opened[-1]["proof"]["held"] and opened[-1]["node"], opened[-1]
    assert events(pool, control, "database.unconfirmed")
    assert events(pool, control, "database.confirmed")
    pool.servers.change(pause=True)

    def paused():
        details = pool.rpc("health", "admin")["alert_details"]
        return next((d for d in details if d["alert"] == "manager_paused"), None)

    detail = until(paused, 60)
    pool.servers.change(pause=False)
    assert detail["reason"] == "pause" and detail["node"], detail
    print(json.dumps([opened[-1], detail]), flush=True)


def stale(args):
    """The Patroni of the primary stands still. Its PostgreSQL lives on, reachable and unaware,
    while another server takes over. Whoever still talks to it gets nothing confirmed."""
    with deployment(args) as pool:
        old = pool.servers.leader()
        everywhere = pool.cfg["database"]
        pool.start("control")
        new_url = pool.url
        # These know only the server that will be replaced.
        pool.cfg["database"] = pool.servers.address(ACCOUNT, nodes=[old])
        behind = [pool.start("control"), pool.start("runtime")]
        old_url = pool.url
        pool.cfg["database"] = everywhere
        rid = pool.submit("plain")
        pool.settled(rid)
        old.freeze()
        moment = time.monotonic()
        try:
            until(lambda: (n := pool.servers.leader()) and n is not old, 90)
            taken = time.monotonic() - moment
            # The old server is still open for writing, and says so.
            assert old.sql("SELECT pg_is_in_recovery()") == "f"
            before = int(old.sql("SELECT cursor FROM runtime_authority"))
            pool.url = old_url
            asked = [
                {"input": {"title": f"plain {n}"}, "request_key": uuid.uuid4().hex}
                for n in range(4)
            ]
            with ThreadPoolExecutor(5) as many:
                writes = [many.submit(ask, pool, "submit", **one) for one in asked]
                read = many.submit(ask, pool, "get", request_id=rid)
                codes = {refused(one.result())["code"] for one in [*writes, read]}
            assert get(old_url + "/health")[0] == 503
            pool.url = new_url
            until(lambda: get(new_url + "/health")[0] == 200, 60)
            back = time.monotonic() - moment
            pool.start("runtime")
            first = [pool.rpc("submit", **one)["request_id"] for one in asked]
            for one in first:
                assert pool.settled(one)["status"] == "completed"
            local = int(old.sql("SELECT cursor FROM runtime_authority")) - before
        finally:
            old.freeze(False)
        # It finds out, follows the new primary, and what only it had is gone.
        until(lambda: old.state().get("role") == "replica", 120)
        assert all(p.poll() is None for p in behind)
        pool.url = old_url
        assert get(old_url + "/health")[0] == 503
        pool.url = new_url
        again = [pool.rpc("submit", **one)["request_id"] for one in asked]
        assert again == first
        count = pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'")
        assert count == "5", count
        print(
            f"replaced after {taken:.1f}s, confirmed again after {back:.1f}s. The old primary"
            f" answered {sorted(codes)} and had written {local} events for itself",
            flush=True,
        )


def standby(args):
    """AH-09: no standby is left for a while. Nothing is confirmed, everybody is told, and it goes
    on by itself. The same when the manager is allowed to stop waiting for one."""
    with deployment(args) as pool:
        pool.start("control")
        runtime = pool.start("runtime")
        # A successful submit proves Control is ready, even if Runtime hasn't
        # opened this service yet. Observe a completed job before the outage.
        assert pool.settled(pool.submit("plain"))["status"] == "completed"
        with Callers(pool, [pool.url]) as callers:
            for strict in (True, False):
                pool.servers.change(synchronous_mode_strict=strict)
                until(lambda: len(callers.confirmed) > 20, 60)
                leader = pool.servers.leader()
                others = [n for n in pool.servers.nodes if n is not leader]
                for node in others:
                    node.kill()
                # What a standby confirmed before it died may still be on its way to the caller.
                time.sleep(2)
                moment = time.monotonic()
                names = "SHOW synchronous_standby_names"
                until(lambda: leader.sql(names) == ("*" if strict else ""), 60)
                until(lambda: get(pool.url + "/health")[0] == 503, 15)
                time.sleep(max(0, args.gone - (time.monotonic() - moment)))
                health = get(pool.url + "/health")
                assert health[0] == 503, health
                assert health[2]["reason"] == "standby_unavailable", health
                late = len(callers.confirmed) - len(callers.before(moment))
                assert late == 0, late
                alone = int(leader.sql("SELECT count(*) FROM pg_stat_activity"))
                assert alone < 90, alone
                begun = time.monotonic()
                for node in others:
                    node.back()
                took = callers.next(begun)
                pool.servers.settled()
                alerts = until(lambda: pool.rpc("health", "admin"), 30)["alerts"]
                print(
                    f"strict={strict}: nothing confirmed for {begun - moment:.0f}s, "
                    f"again {took:.1f}s after the standbys started, {alone} connections",
                    flush=True,
                )
                if not strict:
                    until(
                        lambda: (
                            "manager_not_strict" in pool.rpc("health", "admin")["alerts"]
                        ),
                        30,
                    )
                else:
                    assert "manager_not_strict" not in alerts, alerts
        kept(pool, callers.confirmed)
        finished(pool, callers.confirmed)
        assert events(pool, runtime, "database.unconfirmed", "standby_unavailable")
        assert events(pool, runtime, "database.confirmed")


def cold(args):
    """Nobody was there when the primary changed. Whoever starts afterwards has the manager as its
    only witness, and stays closed without it."""
    with deployment(args) as pool:
        pool.start("control")
        rid = pool.submit("plain")
        for process in pool.processes:
            stop(process)
        old = pool.servers.leader()
        old.kill()
        until(lambda: (n := pool.servers.leader()) and n is not old, 90)
        pool.servers.settled()
        right = pool.cfg["durability"]
        manager = right["manager"]
        deaf = [f"http://127.0.0.1:{patroni.port()}"]
        for wrong in (
            dict(manager, members=deaf),
            dict(manager, cluster="another"),
            # Only members that do not run the primary answer.
            dict(
                manager,
                members=[
                    n.api for n in pool.servers.nodes if n is not pool.servers.leader()
                ],
            ),
        ):
            pool.cfg["durability"] = dict(right, manager=wrong)
            process = closed(pool, "failover_unproven")
            print(events(pool, process, REFUSED, "failover_unproven")[-1], flush=True)
            stop(process)
        assert pool.sql("SELECT max(timeline) FROM runtime_term") == "1"
        # The scope is pinned to this manager, so another one is no way around the proof.
        pool.cfg["durability"] = right
        control = pool.start("control")
        print(events(pool, control, "database.term")[-1], flush=True)
        # Now the term is known, and the manager may be away for a while.
        pool.cfg["durability"] = dict(right, manager=dict(manager, members=deaf))
        pool.start("runtime")
        assert pool.settled(rid)["status"] == "completed"
        assert pool.sql("SELECT max(timeline) FROM runtime_term") == "2"


def calm(pool):
    """A Runtime that cannot claim asks again after a pause, not as fast as it is refused."""
    busiest = 0
    for process in pool.processes:
        times = [r["time"][:19] for r in events(pool, process, "claim.failed")]
        busiest = max(busiest, *collections.Counter(times).values(), 0)
    assert busiest <= 20, f"{busiest} failed claims of one process in one second"
    return busiest


def closed(pool, reason):
    """Starts a Control that does not become ready, for this reason."""
    with contextlib.suppress(AssertionError):
        pool.start("control")
    process = pool.processes[-1]
    assert process.poll() is None, said(pool, process)
    status, _, body = get(pool.url + "/health")
    assert status == 503 and body["reason"] == reason, (status, body)
    return process


def events(pool, process, name, code=None):
    """What a process has logged under this name."""
    rows = [json.loads(line) for line in said(pool, process).splitlines()]
    return [r for r in rows if r["event"] == name and code in (None, r.get("code"))]


def adopt(args):
    """A deployment that named its timeline and its standby itself is given to the manager. Its
    generation stays, and nothing but the right server can be taken over this way."""
    with deployment(args, prefix="pg") as pool:
        managed = pool.cfg["durability"]
        pool.sql(
            "DELETE FROM runtime_record WHERE kind='writer_pin'; DELETE FROM runtime_term"
        )
        pinned = {
            "system_id": managed["system_id"],
            "timeline": "00000001",
            "standby": pool.sql("SHOW synchronous_standby_names"),
        }
        pool.cfg["durability"] = pinned
        control = pool.start("control")
        worker = pool.start("runtime")
        rid = pool.submit("plain")
        pool.settled(rid)
        for process in (worker, control):
            stop(process)
        pool.cfg["durability"] = managed
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("plain"))["status"] == "completed"
        # There is no way back without a new generation.
        pool.cfg["durability"] = pinned
        with contextlib.suppress(AssertionError):
            pool.start("control")
        assert "writer_pin_changed" in said(pool, pool.processes[-1])


def lost(args):
    """People switch synchronous replication off, and a standby that is behind takes over. The
    processes that saw more close the database for everybody, also for those that start later."""
    with deployment(args) as pool:
        pool.start("control")
        control = pool.processes[-1]
        old = pool.servers.leader()
        sync = pool.servers.named(pool.servers.standbys()[0])
        behind = next(n for n in pool.servers.nodes if n not in (old, sync))
        behind.kill()
        kept_ = [pool.submit("plain") for _ in range(10)]
        until(lambda: get(pool.url + "/health")[0] == 200)
        # Nobody minds how far behind the next primary is.
        pool.servers.change(synchronous_mode=False, maximum_lag_on_failover=1 << 30)
        until(lambda: old.sql("SHOW synchronous_standby_names") == "", 60)
        time.sleep(12)
        sync.kill()
        old.kill()
        behind.back()
        until(behind.leads, 120)
        pool.servers.change(synchronous_mode=True)
        sync.back()
        pool.servers.settled(150)
        gone_ = until(lambda: events(pool, control, REFUSED, "confirmed_records_lost"), 60)
        print(gone_[-1], flush=True)
        here = int(pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'"))
        assert here < len(kept_), here
        assert pool.sql("SELECT bool_or(enabled) FROM runtime_authority") == "f"
        why = json.loads(
            pool.sql("SELECT refused FROM runtime_term WHERE refused IS NOT NULL")
        )
        assert why["held"] and why["ended"], why
        gone(control)
        stop(closed(pool, "confirmed_records_lost"))
        print(f"{len(kept_) - here} confirmed requests are missing, {why}", flush=True)
        decided(pool, old)
        assert pool.sql("SELECT count(*) FROM runtime_term WHERE refused IS NOT NULL") == "0"
        pool.start("control")
        pool.start("runtime")
        assert pool.settled(pool.submit("plain"))["status"] == "completed"


def fenced(pool, identity, *more):
    """The first receipt, as the tool makes it from what the manager says."""
    config, wanted = pool.root / "manager.json", pool.root / "identity.json"
    config.write_text(json.dumps({"durability": pool.cfg["durability"]}))
    wanted.write_text(json.dumps(identity))
    tool = [sys.executable, "-B", ROOT / "scripts/domain/fencing.py", config, wanted]
    psql = shlex.join(pool.servers.leader().psql())
    done = subprocess.run(
        [*tool, "--psql", psql, *more], capture_output=True, text=True, check=False
    )
    return (json.loads(done.stdout), None) if done.returncode == 0 else (None, done.stderr)


def decided(pool, dead):
    """People list what is missing and settle it. Then five signatures open a new generation."""
    leader = pool.servers.leader()
    patroni.docker("cp", str(ROOT / "sql/runtime"), leader.container + ":/tmp/runtime")
    scope, prior, cursor = leader.sql(
        "SELECT scope,generation,cursor FROM runtime_authority"
    ).split("|")
    witness = [*leader.psql(), "-Atq", "-v", f"scope={scope}"]
    identity = {
        "scope": scope,
        "ticket": uuid.uuid4().hex,
        "prior": prior,
        "successor": uuid.uuid4().hex,
        "standby": pool.servers.standbys()[0],
        "system": pool.cfg["durability"]["system_id"],
        "database": "postgres",
        "timeline": f"{leader.state()['timeline']:08X}",
        "digest": patroni.docker(*witness[1:], "-f", "/tmp/runtime/witness.sql"),
        "layout": 1,
        "cursor": int(cursor),
        "mode": "reduced",
    }
    # Nobody knows whether a member that does not answer still runs.
    receipt, why = fenced(pool, identity, "--adapters-stopped")
    assert receipt is None and "old_primary_off" in why, why
    receipt, why = fenced(pool, identity, "--switched-off", dead.api)
    assert receipt is None and why.endswith("not shown: egress_off\n"), why
    receipt, why = fenced(
        pool, identity, "--adapters-stopped", "--switched-off", dead.api
    )
    assert receipt, why
    signers = Signers(pool.root, leader.psql())
    signers.apply(receipt)
    for step in range(2, 6):
        seal = f"SELECT rotated_digest FROM runtime_handover WHERE ticket='{identity['ticket']}'"
        more = {"final_digest": leader.sql(seal)} if step == 5 else {}
        signers.apply(signers.receipt(identity, step, **more))
    pool.cfg["generation"] = identity["successor"]


def order(args):
    """The adapter has sent a charge and its answer is lost, then the primary dies. The target is
    asked before anything is repeated, and the money moves once."""
    saga.infrastructure = named_like_before
    with saga.deployment(args, saga.patient, saga.unhurried()) as pool:
        pool.sql = pool.servers.sql
        pool.cfg.update(
            database=pool.servers.address(),
            durability=pool.servers.durability(),
            lease_ms=120000,
        )
        pool.reset()
        saga.Order.patience = AGREED + 60
        business = saga.Order(pool, deadline=int(time.time() + 1500) * 1000)
        business.approve("reserve")
        business.wait()
        # The target charges and says nothing, again and again.
        fault = saga.fault(pool, "charge", lose=True)
        key = business.approve("charge")
        arrivals = "select op from arrival where key=? order by rowid"
        until(lambda: saga.db(pool, "bank", arrivals, key), 30)
        dead = pool.servers.leader()
        dead.kill()
        moment = time.monotonic()
        fault.unlink(missing_ok=True)
        until(lambda: get(pool.url + "/health")[0] == 200, AGREED)
        took = time.monotonic() - moment
        for action in ("record", "confirm"):
            business.approve(action)
        done = business.result("completed")
        ops = [op for op, *_ in done["arrivals"][key]]
        assert ops.count("execute") == 1, ops
        assert [list(p) for p in done["postings"]].count(["charge", 10000]) == 1, done
        print(f"back after {took:.1f}s, the bank was asked {ops}", flush=True)


@contextlib.contextmanager
def named_like_before(root):
    """For the kit of the sagas, which asks the database by the name of its container."""
    with patroni.infrastructure(root) as (database, cfg):
        saga.pool_sql = lambda pool, text: database.sql(text)
        kept_fixture = saga.fixture

        def fixture(pool, *more):
            pool.servers = database
            kept_fixture(pool, *more)

        saga.fixture = fixture
        try:
            # The gate of the kit takes one address.
            yield "", dict(cfg, database=database.address(nodes=[database.leader()]))
        finally:
            saga.fixture = kept_fixture


CASES = {
    "crash": crash,
    "stale": stale,
    "standby": standby,
    "cold": cold,
    "adopt": adopt,
    "lost": lost,
    "order": order,
}


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("cases", nargs="*", choices=[[], *CASES], default=[])
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument(
        "--rounds", type=int, default=3, help="how often the primary dies in `crash`"
    )
    parser.add_argument("--moment", choices=[*MOMENTS], help="always at this moment")
    parser.add_argument(
        "--gone", type=int, default=30, help="seconds without a standby in `standby`"
    )
    args = parser.parse_args()
    for name in args.cases or CASES:
        CASES[name](args)
        print(f"{name}: OK", flush=True)


if __name__ == "__main__":
    main()
