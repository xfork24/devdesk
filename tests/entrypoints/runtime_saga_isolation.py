"""What one target, one clock or one damaged order does to the others: nothing.

AT-05, AT-24 and AT-26, each judged by the entries of the targets themselves.
"""

import json
import time

import runtime_saga_contract as contract
import runtime_saga_payment as payment
from domain_runtime import until
from runtime_saga import Order, db, fault, pool_sql
from runtime_saga_scenes import cancel, main
from runtime_saga_targets import adopt, options, reissue
from runtime_transactions_http import uid

SALE = [
    contract.step("reserve"),
    contract.step("cash", 4000, action="charge"),
    contract.step("card", 6000, action="charge"),
    contract.step("record"),
    contract.step("confirm", 10000),
]


def declared():
    rules = payment.declared()
    rules["note"] = payment.variant(rules["record"], "note", depends_on=[])
    return rules


def package(directory, manifest):
    payment.package(directory, manifest)
    manifest["services"][0]["transactions"] = declared()


def note(pool):
    return Order(pool, plan=[contract.step("note", action="record")])


def latency(pool, count=6):
    """How long the healthy target waits for each of `count` approved operations, in seconds."""
    waits = []
    for _ in range(count):
        order = note(pool)
        order.wait()
        approved = time.monotonic()
        order.approve("record")
        until(lambda order=order: payment.books(pool, order.order), 60)
        waits.append(round(time.monotonic() - approved, 2))
        order.wait()
    return waits


HANG_MS = 12000


def hanging_target(pool):
    """AT-24: the bank takes every connection and answers none for a while. What goes to the
    sales department leaves as fast as before, and the bank never gets more than it can take."""
    adopt(pool, "bank", reissue(pool, "bank", capabilities=BOUNDED))
    pool.adapters = [contract.adapter(pool), contract.adapter(pool)]
    before = latency(pool)
    slow = fault(pool, "charge", delay=HANG_MS)
    held = [payment.batch(pool, "many", [uid()], 1000) for _ in range(5)]
    for order in held:
        order.wait()
        order.approve("charge")
    # The first ones hang by now.
    until(lambda: db(pool, "bank", "select 1 from visits where open>0"))
    during = latency(pool)
    assert max(during) < HANG_MS / 2000, (before, during)

    def told():
        """The orders that wait for the bank say so."""
        steps = [order.snapshot()["saga_next"] for order in held]
        return [step for step in steps if (step.get("trouble") or {}).get("code")]

    [step, *_] = until(told)
    assert step["trouble"]["target"] == "bank" and step["key"], step
    slow.unlink()
    for order in held:
        assert contract.ended(order) == ("completed", None)
        assert [
            units for units, _ in payment.charges(order, order.data["orders"][0])
        ] == [1000]
    peak = db(pool, "bank", "select max(open) from visits")[0][0]
    assert peak <= BOUNDED["traffic"]["concurrency"], peak
    return {"before": before, "during": during, "peak": peak}


BOUNDED = {"traffic": {"concurrency": 2, "interval_ms": 50}}


def attempts(pool, order):
    """(action, attempt) of every execution the targets saw for this order."""
    seen = []
    for name in ("bank", "stock", "sales"):
        seen += db(
            pool,
            name,
            "select a.action,a.attempt from arrival a where a.op='execute' and exists "
            "(select 1 from postings p where p.key=a.key and p.subject=?) order by a.rowid",
            order.order,
        )
    return sorted(seen)


def store_clock(pool, seconds):
    """Moves the clock every node takes its time from, against the nodes and the targets."""
    shifted = f"""
      CREATE SCHEMA IF NOT EXISTS shifted;
      CREATE OR REPLACE FUNCTION shifted.clock_timestamp() RETURNS timestamptz LANGUAGE sql
        VOLATILE AS $$ SELECT pg_catalog.clock_timestamp() + interval '{seconds} seconds' $$;
      ALTER DATABASE {database(pool)} SET search_path = public, shifted, pg_catalog;"""
    plain = f"ALTER DATABASE {database(pool)} RESET search_path"
    pool_sql(pool, shifted if seconds else plain)
    pool.reset()


def database(pool):
    return pool_sql(pool, "SELECT quote_ident(current_database())")


def skewed_clocks(pool):
    """AT-26: three seconds between a target, the nodes and the store, in every direction.
    Each operation takes effect at its first attempt."""
    report = {}

    def sale(label):
        start = time.monotonic_ns()
        trace = {
            "skew": label,
            "plan": SALE,
            "started_ms": time.time_ns() // 1000000,
            "events": [],
        }

        def record(stage):
            trace["events"].append([stage, (time.monotonic_ns() - start) // 1000000])

        try:
            order = Order(pool, plan=SALE, cash=4000, card=6000)
            trace.update(order=order.order, request_id=order.actor.id)
            record("submitted")
            for action in ("reserve", "charge", "charge", "record", "confirm"):
                record("before " + action)
                order.approve(action)
                record("after " + action)
            order.result("completed")
            seen = attempts(pool, order)
            trace["attempts"] = seen
            assert [attempt for _, attempt in seen] == [1] * 5, (label, seen)
            report[label] = seen
            record("verified")
        finally:
            record("end")
            with (pool.out / "clock-events.jsonl").open("a") as log:
                print(json.dumps(trace), file=log)

    try:
        for skew in (3000, -3000):
            for name in ("bank", "stock", "sales"):
                options(pool, name, skew_ms=skew)
            sale(f"targets {skew} ms")
        for name in ("bank", "stock", "sales"):
            options(pool, name)
        for seconds in (3, -3):
            store_clock(pool, seconds)
            sale(f"store {seconds} s")
    finally:
        store_clock(pool, 0)
    return report


WINDOW_MS = 12000


def lapsed_history(pool):
    """AT-05: the bank has charged, but its lagging copy knows nothing of it once the key may
    have been forgotten. That is no proof, and nothing is sent to another account either."""
    pool.cfg["transaction_targets"]["many"]["idempotency_window_ms"] = WINDOW_MS
    pool.reset()
    order = payment.batch(pool, "many", [uid()], 1000)
    started = time.monotonic()
    subject = order.data["orders"][0]
    order.wait()
    fault(pool, "charge", lose=True)
    order.approve("charge")
    until(lambda: payment.charges(order, subject))
    time.sleep(max(0, WINDOW_MS / 1000 + 1 - (time.monotonic() - started)))
    lagging = fault(pool, "charge", stale=True)
    queries = "select count(*) from arrival where action='charge' and op='query'"
    [(asked,)] = db(pool, "bank", queries)
    until(
        lambda: (
            db(pool, "bank", queries)[0][0] >= asked + 3
            or order.snapshot()["status"] != "blocked"
        )
    )
    view = order.snapshot()
    assert (view["status"], view["saga_next"]["op"]) == ("blocked", "probe"), view
    # Another account of the bank cannot settle it, and gets no charge of its own.
    route = pool.cfg["saga_targets"]["bank"]
    adopt(pool, "bank", reissue(pool, "bank", account="other"))
    order.actor.url = pool.url
    pool.adapters = [contract.adapter(pool), contract.adapter(pool)]
    until(lambda: order.snapshot()["saga_next"]["reason"] == "binding_changed")
    options(pool, "bank")
    adopt(pool, "bank", route)
    order.actor.url = pool.url
    lagging.unlink()
    pool.adapters = [contract.adapter(pool), contract.adapter(pool)]
    # The obstacle is looked at again after a pause.
    until(lambda: order.snapshot()["status"] == "completed", 60)
    assert [units for units, _ in payment.charges(order, subject)] == [1000]
    sent = "select count(*) from arrival where action='charge' and op='execute'"
    assert db(
        pool,
        "bank",
        sent + " and key in (select key from postings where subject=?)",
        subject,
    ) == [(1,)]
    pool.cfg["transaction_targets"]["many"]["idempotency_window_ms"] = 7200000
    return {"charges": payment.charges(order, subject)}


def lapsed_permits(pool):
    """Permits that nobody used in time are no attempts at the business."""
    order = Order(pool, plan=[contract.step("note", action="record")])
    order.wait()
    for process in pool.adapters:
        (process.home / "permit").touch()
    key = order.approve("record")
    lapsed = f"""SELECT count(*) FROM runtime_events WHERE request_id='{order.actor.id}'
      AND event->>'type'='saga.close_permit'"""
    until(lambda: int(pool_sql(pool, lapsed)) >= 4, 120)
    for process in pool.adapters:
        (process.home / "permit").unlink()
    assert contract.ended(order) == ("completed", None)
    assert db(pool, "sales", "select units from postings where key=?", key) == [(1,)]
    return {"lapsed": int(pool_sql(pool, lapsed))}


def damaged_order(pool):
    """An order whose record cannot be read names the operator. The next one goes on."""
    broken = note(pool)
    broken.wait()
    held = f"""UPDATE runtime_record SET body=jsonb_set(body,'{{saga_order}}','["{"0" * 64}"]')
      WHERE kind='request' AND key='{broken.actor.id}';
      UPDATE runtime_record SET due=1 WHERE kind='saga_outbox' AND key='{broken.actor.id}'"""
    good = pool_sql(
        pool,
        f"SELECT body->>'saga_order' FROM runtime_record WHERE key='{broken.actor.id}' AND kind='request'",
    )
    pool_sql(pool, held)
    until(lambda: broken.snapshot()["saga_next"]["op"] == "review")
    step = broken.snapshot()["saga_next"]
    assert (step["owner"], step["reason"]) == ("operator", "not_found"), step
    assert max(latency(pool, 3)) < 10
    mended = f"""UPDATE runtime_record SET body=jsonb_set(body,'{{saga_order}}','{good}')
      WHERE kind='request' AND key='{broken.actor.id}'"""
    pool_sql(pool, mended)
    until(lambda: broken.snapshot()["saga_next"]["op"] == "approve", 90)
    cancel(broken)
    assert contract.ended(broken)[0] == "cancelled"
    return {"review": step}


CASES = {
    "hanging_target": hanging_target,
    "skewed_clocks": skewed_clocks,
    "lapsed_history": lapsed_history,
    "lapsed_permits": lapsed_permits,
    "damaged_order": damaged_order,
}

if __name__ == "__main__":
    main(__doc__, "isolation", CASES, change=package, declared=declared())
