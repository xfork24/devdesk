"""What a target may do while an order is open: renew its certificate, be away, be slow.

The order follows the target's signed receipts. Its own ledger judges every case.
"""

import base64
import json
import os
import signal
import time

import runtime_saga
from domain_runtime import until
from runtime_pool import stop
from runtime_saga import Order, adapter, db, declarations, fault, pool_sql
from runtime_saga_scenes import cancel, main, owned, refunds

# How long the stock is held. An order gets through in this time on a busy machine as well, and
# the cases that are about the end of the reservation wait for it.
HOLD_S = 30


def declared():
    rules = declarations()
    rules["reserve"]["saga"]["reservation_ms"] = HOLD_S * 1000
    return rules


def package(directory, manifest):
    runtime_saga.package(directory, manifest)
    manifest["services"][0]["transactions"] = declared()


def options(pool, target, **values):
    """What this target is started or certified with, on top of what the whole run needs."""
    (pool.root / target / "options.json").write_text(
        json.dumps({**pool.target_options, **values})
    )


def reissue(pool, target, **values):
    """The target signs a new certificate, with its next key when `rotate` says so."""
    binding = pool.root / target / "binding.json"
    before = binding.read_text()
    options(pool, target, **values)
    pool.targets[target].process.send_signal(signal.SIGHUP)
    until(lambda: binding.read_text() != before)
    return json.loads(binding.read_text())


def adopt(pool, target, route):
    """The operator gives the new route to every process."""
    pool.cfg["saga_targets"] = dict(pool.cfg["saga_targets"], **{target: route})
    for process in pool.peers + pool.adapters:
        stop(process)
    pool.adapters = []
    pool.peers = [pool.start("control"), pool.start("runtime")]


def charges(order):
    return db(
        order.pool,
        "bank",
        "select units from postings where subject=? and action='charge'",
        order.order,
    )


def answered(order, key):
    """The bank's signed reply to a charge that nobody has received."""
    until(lambda: (order.pool.root / "bank" / f"{key}.json").exists())
    return json.loads((order.pool.root / "bank" / f"{key}.json").read_text())


def in_flight(pool):
    """The bank has charged and answered; the adapter that asked is gone."""
    order = Order(pool)
    order.approve("reserve")
    order.wait()
    lost = fault(pool, "charge", lose=True)
    key = order.approve("charge")
    reply = answered(order, key)
    for process in pool.adapters:
        process.kill()
        process.wait(timeout=10)
    pool.adapters = []
    lost.unlink()
    return order, key, reply


def renewal(pool):
    """AT-18: the bank renews its certificate and its key while a charge is in flight."""
    order, key, reply = in_flight(pool)
    # Another merchant account of the same bank is not a renewal.
    stranger = reissue(pool, "bank", account="other")
    adopt(pool, "bank", stranger)
    order.actor.url = pool.url
    evidence = {"op": "submit_evidence", "envelope": reply}
    order.actor.post("observer", evidence, "binding_changed")
    adopt(pool, "bank", reissue(pool, "bank", rotate=1))
    order.actor.url = pool.url
    assert order.snapshot()["status"] == "blocked"
    order.actor.post("observer", evidence)
    assert order.actor.post("observer", evidence)["replay"]
    pool.adapters = [adapter(pool), adapter(pool)]
    order.approve("record")
    order.approve("confirm")
    result = order.result("completed")
    assert charges(order) == [(10000,)]
    assert result["arrivals"][key] == [("execute", 1)], result["arrivals"][key]
    return {"arrivals": result["arrivals"], "postings": result["postings"]}


def renewed_refund(pool):
    """The refund goes out under the new key and returns the entry of the old one."""
    order, _, reply = in_flight(pool)
    adopt(pool, "bank", reissue(pool, "bank", rotate=2))
    order.actor.url = pool.url
    order.actor.post("observer", {"op": "submit_evidence", "envelope": reply})
    pool.adapters = [adapter(pool), adapter(pool)]
    cancel(order)
    for action in ("refund", "refund", "release"):
        order.approve(action)
    order.result("cancelled")
    original = json.loads(
        db(
            pool,
            "bank",
            "select result from postings where action='charge' and subject=?",
            order.order,
        )[0][0]
    )["receipt"]
    assert refunds(order) == [(4000, original), (6000, original)]
    return {"refunds": refunds(order)}


def unreadable(pool):
    """A signed receipt whose body is damaged is kept with the reason. The next answer counts."""
    order = Order(pool)
    order.approve("reserve")
    order.wait()
    fault(pool, "charge", garble=True, once=True)
    order.approve("charge")
    order.approve("record")
    kept = pool_sql(
        pool,
        "SELECT body->>'error' FROM runtime_record WHERE kind='saga_inbox' "
        f"AND body->>'request'='{order.actor.id}' AND body ? 'error'",
    )
    assert kept == "body_mismatch", kept
    order.approve("confirm")
    order.result("completed")
    assert charges(order) == [(10000,)]
    return {"kept": kept}


def valid_until(route):
    return json.loads(base64.b64decode(route["proof"]))["valid_until"]


def store_clock(pool):
    """The clock by which the deployment judges a certificate, in milliseconds."""
    return float(pool_sql(pool, "SELECT extract(epoch FROM clock_timestamp()) * 1000"))


def expired_certificate(pool):
    """The certificate runs out while an approved step waits. Nothing is sent under it, the order
    names the operator, and it goes on by itself once the certificate is renewed."""
    for process in pool.adapters:
        stop(process)
    pool.adapters = []
    order = Order(pool, atomic=True)
    key = order.approve("adjust")
    # Only the start of the processes has to fit into the life of this certificate.
    route = reissue(pool, "stock", valid_ms=20_000)
    adopt(pool, "stock", route)
    order.actor.url = pool.url
    until(lambda: store_clock(pool) > valid_until(route), 60)
    pool.adapters = [adapter(pool)]
    step = order.wait()
    assert (step["op"], step["reason"]) == ("review", "unproven_target"), step
    handling = owned(order, "resume", "cancel")
    assert (handling["responsible"], handling["retrying"]) == ("operator", True), (
        handling
    )
    assert db(pool, "stock", "select op from arrival where key=?", key) == []
    adopt(pool, "stock", reissue(pool, "stock"))
    order.actor.url = pool.url
    pool.adapters = [adapter(pool)]
    until(lambda: db(pool, "stock", "select op from arrival where key=?", key))
    order.result("failed")
    return {"handling": handling}


def outage(pool):
    """AT-19: the bank charges, the answer is lost and the bank stays away longer than the
    quick questions last. Somebody is told, nobody has to act, and nothing is charged twice.

    DEVDESK_OUTAGE_SECONDS=600 is what the acceptance asks for."""
    seconds = int(os.environ.get("DEVDESK_OUTAGE_SECONDS", HOLD_S))
    deadline = int(time.time() + seconds + 600) * 1000
    order = Order(pool, deadline=deadline)
    order.approve("reserve")
    order.wait()
    fault(pool, "charge", lose=True, once=True)
    key = order.approve("charge")
    until(lambda: charges(order))
    pool.targets["bank"].crash()
    away = time.monotonic()
    step = order.wait(escalated=True)
    assert (step["op"], step["reason"]) == ("probe", "outcome_unconfirmed"), step
    handling = owned(order, "submit_evidence", "extend_probes", "cancel")
    assert "outcome_unconfirmed" in pool.rpc("health", "admin")["alerts"]
    events = len(pool.rpc("events", "admin", request_id=order.actor.id))
    time.sleep(seconds)
    assert order.snapshot()["status"] == "blocked"
    quiet = len(pool.rpc("events", "admin", request_id=order.actor.id))
    assert quiet == events, "every question of a long outage is on the timeline"
    pool.targets["bank"].start()
    away = time.monotonic() - away
    assert away >= seconds, away
    # The hold of the stock has run out meanwhile, so the order is undone as the contract says.
    result = finish(order)
    assert charges(order) == [(10000,)]
    assert result["arrivals"][key][0] == ("execute", 1)
    assert all(op == "query" for op, _ in result["arrivals"][key][1:])
    print(f"the bank was away for {away:.0f}s", flush=True)
    return {
        "away_seconds": round(away),
        "handling": handling,
        "arrivals": result["arrivals"][key],
        "status": result["status"],
    }


def shipped(pool, **what):
    """An order up to its last step, the confirmation of the stock, which the target applies."""
    order = Order(pool)
    for action in ("reserve", "charge", "record"):
        order.approve(action)
    order.wait()
    fault(pool, "confirm", **what)
    key = order.approve("confirm")
    [(until_ms,)] = db(
        pool, "stock", "select until_ms from holds where subject=?", order.order
    )
    until(lambda: held(order) == ["confirmed"])
    return order, key, until_ms / 1000


def held(order):
    return [
        state
        for (state,) in db(
            order.pool, "stock", "select state from holds where subject=?", order.order
        )
    ]


def completed(order, key):
    """The order went through once. Nothing was undone."""
    result = order.result("completed")
    assert sorted(action for action, _ in result["postings"]) == [
        "charge",
        "confirm",
        "record",
        "reserve",
    ], result["postings"]
    assert result["arrivals"][key][0] == ("execute", 1)
    return {"postings": result["postings"], "arrivals": result["arrivals"][key]}


def late_confirmation(pool):
    """AT-20: the confirmation took effect in time, its receipt comes after the reservation
    would have run out."""
    order, key, until_s = shipped(pool, lose=True, once=True)
    pool.targets["stock"].crash()
    time.sleep(max(0, until_s - time.time()) + 0.5)
    assert order.snapshot()["status"] == "blocked"
    pool.targets["stock"].start()
    return completed(order, key)


def confirmation_without_body(pool):
    """AT-20: a receipt without its body is a fact already. The body is waited for."""
    order, key, until_s = shipped(pool, withhold_body=True)
    step = order.wait(escalated=True)
    assert (step["op"], step["reason"]) == ("probe", "result_missing"), step
    time.sleep(max(0, until_s - time.time()) + 0.5)
    assert order.snapshot()["status"] == "blocked"
    (pool.root / "stock" / "confirm.fault").unlink()
    return completed(order, key)


def finish(order):
    """Approves whatever comes next, in either direction, until the order has ended."""
    while (step := order.wait())["op"] == "approve":
        view = order.actor.command("approver", "audit", key=step["key"])["audit"]
        order.approve(view["payload"]["action"])
    return order.result(step["op"])


CASES = {
    "expired_certificate": expired_certificate,
    "outage": outage,
    "late_confirmation": late_confirmation,
    "confirmation_without_body": confirmation_without_body,
    "renewal": renewal,
    "renewed_refund": renewed_refund,
    "unreadable": unreadable,
}

if __name__ == "__main__":
    main(__doc__, "targets", CASES, change=package, declared=declared())
