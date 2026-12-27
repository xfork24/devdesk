"""A deployment without work writes nothing, and a notice that gets lost costs only time."""

import contextlib
import json
import threading
import time
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import runtime_saga_contract as contract
from domain_runtime import until
from runtime_saga import Order, deployment, pool_sql
from runtime_scenes import main, scene
from runtime_semantics import stateful

QUIET = 20
# Asking for this takes no transaction number itself.
WRITERS = "SELECT pg_snapshot_xmax(pg_current_snapshot())"
WRITTEN = """SELECT coalesce(string_agg(kind||' '||left(key,40),', '),'')
    FROM runtime_record WHERE xmin::text::bigint>={first}"""
WAITING = """SELECT count(*) FROM pg_stat_activity
    WHERE application_name='devdesk notices' AND query LIKE 'LISTEN%'"""


@contextlib.contextmanager
def subscriber(pool, path, **query):
    """A client that reads a stream until the scene ends. Yields what arrived, with its time."""
    url = f"{pool.url}{path}?{urlencode(dict(pool.scope, **query))}"
    asked = Request(
        url, headers={"Authorization": f"Bearer {pool.tokens['requester']}"}
    )
    found, stop = [], threading.Event()

    def read():
        with (
            contextlib.suppress(OSError, ValueError),
            urlopen(asked, timeout=60) as answer,
        ):
            for line in answer:
                if line.startswith(b"data:"):
                    found.append((time.time(), json.loads(line[5:])))
                if stop.is_set():
                    return

    thread = threading.Thread(target=read, daemon=True)
    thread.start()
    yield found
    stop.set()


def question(pool):
    """A request that waits for a person."""
    rid = pool.submit("ask card", interaction_mode="interactive")
    until(lambda: pool.row(rid)["status"] == "waiting_interaction")
    return rid


def count(sql, title, limit):
    # Once a minute the database refreshes its own statistics, a transaction for each table.
    sql("ALTER SYSTEM SET autovacuum=off")
    sql("SELECT pg_reload_conf()")
    time.sleep(1)
    first = int(sql(WRITERS))
    time.sleep(QUIET)
    written = int(sql(WRITERS)) - first
    what = sql(WRITTEN.format(first=first))
    print(f"{written} writing transactions in {QUIET}s{title}: {what}", flush=True)
    assert written <= limit, (written, what)


def quiet(args):
    """Only the word of each node that it is alive is written while there is nothing to do."""
    old = set(args.out.glob("control-*.log"))
    webhook = {"url": "https://receiver.example.test/hook", "secret": "s" * 32}
    with scene(args, change=stateful, webhook=webhook) as pool:
        for role in ("control", "control", "runtime", "runtime"):
            pool.start(role)
        done = pool.submit("plain")
        assert pool.settled(done)["status"] == "completed"
        pool.archive(done)
        # A request that waits for a person keeps its subscriber.
        rid = question(pool)
        with subscriber(pool, "/service/events", request_id=rid, cursor=0) as events:
            until(lambda: events)
            time.sleep(3)
            # Nobody answers at this address, and trying again is no idle work.
            pool.edit("UPDATE runtime_record SET due=NULL WHERE kind='webhook'")
            time.sleep(1)
            # Each Runtime reports every 15 seconds.
            count(pool.sql, "", 6)
    # Both Controls heard of the finished request, and one of them archived it.
    for log in set(args.out.glob("control-*.log")) - old:
        assert "archive_changed" not in log.read_text(), log


def adapter(args):
    """So does a deployment with an adapter, while an order waits for its approval."""
    # This contract holds the stock for two minutes, so that nothing expires meanwhile.
    with deployment(args, contract.package, contract.contract()) as pool:
        pool.reset()
        Order(pool).wait()
        time.sleep(3)
        count(lambda text: pool_sql(pool, text), " with an adapter", 6)


def prompt(args):
    """Work is taken up when it arrives, not at the next scan."""
    with scene(args) as pool:
        pool.start("control")
        pool.start("runtime")
        pool.settled(pool.submit("plain warm"))
        until(lambda: pool.sql(WAITING) == "2")
        waits = []
        for n in range(8):
            time.sleep(0.4)
            rid = pool.submit(f"plain {n}")
            assert pool.settled(rid)["status"] == "completed"
            at = {e["type"]: e["time_ms"] for e in pool.timeline(rid)}
            waits.append(at["request.started"] - at["request.accepted"])
        print(f"claimed after {sorted(waits)} ms", flush=True)
        assert sorted(waits)[len(waits) // 2] < 1000, waits


def lost(args):
    """Every connection that carries notices is cut, again and again. The work goes on."""
    with scene(args, change=stateful) as pool:
        pool.start("control")
        pool.start("runtime")
        pool.settled(pool.submit("plain warm"))
        until(lambda: pool.sql(WAITING) == "2")
        stop = threading.Event()
        cut = []

        def cutter():
            while not stop.is_set():
                cut.append(
                    int(
                        pool.sql(
                            """SELECT count(pg_terminate_backend(pid)) FROM pg_stat_activity
                               WHERE application_name='devdesk notices'"""
                        )
                    )
                )

        thread = threading.Thread(target=cutter)
        thread.start()
        try:
            for n in range(5):
                rid = pool.submit(f"steps {n + 1}")
                assert pool.settled(rid, 30)["status"] == "completed"
                pool.archive(rid)
        finally:
            stop.set()
            thread.join()
        assert sum(cut) > 5, cut
        # Work that nobody announced is found by the next scan.
        rid = question(pool)
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"status":"queued","scheduled_for":0}}',
                due=0 WHERE kind='request' AND key='{rid}'"""
        )
        until(
            lambda: "request.started" in [e["type"] for e in pool.timeline(rid)[3:]], 10
        )
        # The listeners come back by themselves.
        until(lambda: pool.sql(WAITING) == "2", 15)


if __name__ == "__main__":
    main(__doc__, {"quiet": quiet, "adapter": adapter, "prompt": prompt, "lost": lost})
