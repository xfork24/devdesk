"""Orders that are stopped while something irreversible, unknown or contested is on its way.

AT-06, AT-07, AT-12 to AT-16. The targets' own ledgers say what was sent, charged and given back.
"""

import json
import threading
import time

import runtime_saga_contract as contract
import runtime_saga_payment as payment
from domain_runtime import until
from runtime_saga import Order, adapter, db, declarations, fault
from runtime_saga_scenes import cancel, entry, main, owned, refunds, resolve
from runtime_saga_targets import adopt, reissue
from runtime_transactions_http import uid

CHILD = "intake-register.settle"
HANDLER = """
const alone = handlers["intake-register.register"];
handlers["intake-register.settle"] = alone;
handlers["intake-register.register"] = (args) => {
  const { child, ...input } = args.input;
  if (!child) return alone(args);
  // Private child failures are delivered to the parent. Re-emitting "call"
  // here would observe the same failed child forever.
  if (args.state?.asked) {
    if (args.receipt?.status !== "failed" || !args.receipt.error_code)
      throw new Error("expected a refused private operation");
    throw Object.assign(new Error("private operation refused"), {code: args.receipt.error_code});
  }
  return { state: { asked: true }, effect: { kind: "call", call_key: "pay", call_revision: 1,
    service: "intake-register.settle", version: 1, input,
    interaction_mode: "none", budget: 1 } };
};
"""


def declared():
    """Next to the sale: a payment that is followed by a delivery nobody can undo."""
    rules = payment.declared()
    rules["confirm"]["saga"]["hold"] = "reserve"
    plain = declarations()
    del plain["charge"]["saga"]["hold"], plain["charge"]["saga"]["undo_parts"]
    rules["pay"] = payment.variant(plain["charge"], "pay", depends_on=[])
    # Nothing is left for a second attempt that counts.
    rules["once"] = payment.variant(rules["pay"], "once")
    rules["once"]["max_attempts"] = 1
    ship = payment.variant(plain["record"], "ship", action="ship", depends_on=["pay"])
    ship.update(mode="irreversible", key_namespace="sales.ship")
    ship["payload_schema"]["properties"]["action"] = {"const": "ship"}
    del ship["compensation"], ship["saga"]["undo"], ship["saga"]["leg"]
    ship["saga"].update(failure="manual", accepts_residual=True)
    rules["ship"] = ship
    # The race for the reservation is about the moment it runs out.
    rules["brief"] = payment.variant(rules["reserve"], "brief", reservation_ms=5000)
    rules["take"] = payment.variant(
        rules["confirm"], "take", depends_on=["brief"], hold="brief"
    )
    return rules


def package(directory, manifest):
    payment.package(directory, manifest)
    service = manifest["services"][0]
    service["transactions"] = declared()
    service["input_schema"]["properties"]["child"] = {"type": "boolean"}
    service["dependencies"] = [{"service": CHILD, "version": 1}]
    child = {**service, "id": CHILD, "handler": CHILD, "internal": True}
    del child["dependencies"]
    manifest["services"].append(child)
    manifest["runtime"]["handlers"][CHILD] = {}
    with (directory / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


PAID = contract.step("pay", 10000, action="charge")
SHIP = contract.step("ship")


def shipments(order):
    query = "select units from postings where subject=? and action='ship'"
    return db(order.pool, "sales", query, order.order)


def arrivals(pool, target, key):
    query = "select op,attempt from arrival where key=? order by rowid"
    return db(pool, target, query, key)


def ready_to_ship(pool):
    order = Order(pool, plan=[PAID, SHIP])
    order.approve("charge")
    order.wait()
    return order


def refunded(order):
    """Nothing was sent, and the whole payment went back on its own entry."""
    order.approve("refund")
    assert contract.ended(order)[0] == "cancelled"
    assert shipments(order) == [] and refunds(order) == [(10000, entry(order))]


def stopped_before_delivery(pool):
    """AT-07 and AT-14: cancelled before anybody approved the delivery, and cancelled between
    its permit and the call."""
    early = ready_to_ship(pool)
    cancel(early)
    refunded(early)
    late = ready_to_ship(pool)
    for process in pool.adapters:
        (process.home / "dispatch").touch()
    key = late.approve("ship")
    until(lambda: any((p.home / "dispatch.ready").exists() for p in pool.adapters))
    cancel(late)
    for process in pool.adapters:
        (process.home / "dispatch").unlink()
    refunded(late)
    asked = arrivals(pool, "sales", key)
    assert asked and all(op == "query" for op, _ in asked), asked
    return {"asked": asked}


def stopped_after_delivery(pool):
    """AT-07 and AT-14: the goods are on their way, the receipt is lost, then the order is
    cancelled. Nothing is reported as undone; a named person closes what cannot come back."""
    order = ready_to_ship(pool)
    lost = fault(pool, "ship", lose=True)
    key = order.approve("ship")
    until(lambda: shipments(order))
    cancel(order)
    assert order.snapshot()["status"] == "cancelling"
    lost.unlink()
    step = order.wait()
    assert (step["op"], step["reason"], step["residual"]) == (
        "review",
        "irreversible",
        1,
    ), step
    handling = owned(order, "accept_residual")
    pay = order.approvals["charge"][0]
    resolve(
        order,
        "accept_residual",
        responsible="delivery-team",
        items=[{"key": key, "units": 1}, {"key": pay, "units": 10000}],
    )
    assert contract.ended(order) == ("failed", "closed_with_residual")
    left = {item["key"]: item for item in order.snapshot()["settlement"]["items"]}
    assert left[key]["responsible"] == "delivery-team"
    assert shipments(order) == [(1,)] and refunds(order) == []
    assert arrivals(pool, "sales", key)[0] == ("execute", 1)
    assert all(op == "query" for op, _ in arrivals(pool, "sales", key)[1:])
    return {"handling": handling, "left": sorted(left)}


def reservation_races(pool):
    """AT-12: the cancellation comes before the reservation; then a confirmation, a
    cancellation and the end of the reservation meet, in changing order."""
    never = Order(pool, plan=[contract.step("brief", action="reserve")])
    never.wait()
    cancel(never)
    assert contract.ended(never)[0] == "cancelled"
    query = "select count(*) from arrival where op='execute'"
    assert db(pool, "stock", query) == [(0,)]
    ends = []
    # When the rivals start, before the reservation runs out, and how much later the
    # cancellation is than the approval of the confirmation. All in seconds.
    # The first round leaves a busy machine enough time to finish before the cancellation.
    for offset, lag in (
        (-8, 7),
        (-1.5, 0.6),
        (-1, 0),
        (-0.5, 0.2),
        (-0.2, 0.1),
        (0, 0),
        (-1, -0.1),
    ):
        order = Order(
            pool,
            plan=[
                contract.step("brief", action="reserve"),
                contract.step("take", 10000, action="confirm"),
            ],
        )
        order.approve("reserve")
        order.wait()
        [(until_ms,)] = db(
            pool, "stock", "select until_ms from holds where subject=?", order.order
        )
        time.sleep(max(0, until_ms / 1000 + offset - time.time()))
        rival = threading.Thread(target=attempt, args=(order, cancel, max(0, lag)))
        rival.start()
        attempt(order, lambda o: o.approve("confirm"), max(0, -lag))
        rival.join()
        ends.append(settled(order))
    assert ["completed", "confirmed"] in ends and len(ends) > 1, ends
    assert any(status != "completed" for status, _ in ends), ends
    return {"ends": ends}


def attempt(order, act, lag=0):
    """One of the rivals. The one that comes too late is told so."""
    time.sleep(lag)
    try:
        act(order)
    except AssertionError:
        pass


def settled(order):
    """Ends the order whichever way it went. Its state and the stock agree."""

    def over():
        view = order.snapshot()
        if view["status"] in ("completed", "cancelled", "failed"):
            return view["status"]
        step = view["saga_next"] or {}
        if step.get("op") == "approve":
            audit = order.actor.command("approver", "audit", key=step["key"])["audit"]
            attempt(order, lambda o: o.approve(audit["payload"]["action"]))
        return None

    status = until(over, 60)
    query = "select state from holds where subject=?"
    [(state,)] = db(order.pool, "stock", query, order.order)
    wanted = ("confirmed",) if status == "completed" else ("released", "expired")
    if state == "held":
        # Nobody has to give back a reservation that has already run out.
        query = "select until_ms from holds where subject=?"
        [(until_ms,)] = db(order.pool, "stock", query, order.order)
        assert status != "completed" and until_ms < time.time() * 1000 + 1000
    else:
        assert state in wanted, (status, state)
    return [status, state]


def late_negative(pool):
    """AT-15: the proof that the first attempt never happened comes again while the second one
    is under way. It frees nothing."""
    order = Order(pool, plan=[PAID, SHIP])
    order.wait()
    fault(pool, "charge", negative=True, once=True)
    key = order.approve("charge")
    reply = pool.root / "bank" / f"{key}.json"
    until(reply.exists)
    first = json.loads(reply.read_text())
    hidden = fault(pool, "charge", lose=True, no_close=True)
    until(lambda: ("execute", 2) in arrivals(pool, "bank", key))
    charge = "select units from postings where key=?"
    until(lambda: db(pool, "bank", charge, key))
    order.actor.post("observer", {"op": "submit_evidence", "envelope": first})
    step = order.snapshot()["saga_next"]
    assert (step["op"], step["attempt"]) == ("probe", 2), step
    hidden.unlink()
    order.approve("ship")
    assert contract.ended(order) == ("completed", None)
    assert db(pool, "bank", charge, key) == [(10000,)]
    sent = [n for op, n in arrivals(pool, "bank", key) if op == "execute"]
    assert sent == [1, 2], sent
    return {"arrivals": arrivals(pool, "bank", key)}


def never_sent(pool):
    """The Adapter is held up between the permit and the call until it may not send any more. The
    contract allows one attempt. Its target proves that nothing came, so there is another one."""
    probe = {"after_ms": 10_000, "pauses_ms": [500], "idle_ms": 1000}
    adopt(pool, "bank", reissue(pool, "bank", capabilities={"probe": probe}))
    pool.adapters = [adapter(pool), adapter(pool)]
    order = Order(pool, plan=[contract.step("once", 10000, action="charge")])
    order.wait()
    for process in pool.adapters:
        (process.home / "dispatch").touch()
    key = order.approve("charge")
    until(lambda: any((p.home / "dispatch.ready").exists() for p in pool.adapters))
    # The right to send ends one lease after the permit, the first question comes after ten.
    time.sleep(pool.cfg["lease_ms"] / 1000 + 0.1)
    for process in pool.adapters:
        (process.home / "dispatch").unlink()
    trouble = until(lambda: order.snapshot()["saga_next"].get("trouble"))
    assert trouble["code"] == "stale_lease", trouble
    assert arrivals(pool, "bank", key) == []
    assert contract.ended(order) == ("completed", None)
    assert arrivals(pool, "bank", key) == [("query", 1), ("execute", 2)]
    audit = order.actor.command("approver", "audit", key=key)["audit"]
    first, second = audit["attempts"]
    assert (first["state"], second["state"]) == ("not_applied", "applied"), audit
    assert first["unsent"] and "unsent" not in second, audit
    return {"arrivals": arrivals(pool, "bank", key)}


def mixed_batch(pool):
    """AT-16: the reservation took effect and its receipt is lost. Then a batch of three: one
    succeeds, one does not take effect at first, of one nobody knows."""
    order = Order(pool, plan=payment_plan(), cash=4000, card=6000)
    order.wait()
    fault(pool, "reserve", lose=True, once=True)
    reserved = order.approve("reserve")
    for action in ("charge", "charge", "record", "confirm"):
        order.approve(action)
    order.result("completed")
    assert arrivals(pool, "stock", reserved)[0] == ("execute", 1)
    assert [op for op, _ in arrivals(pool, "stock", reserved)].count("execute") == 1
    orders = [uid() for _ in range(3)]
    many = payment.batch(pool, "many", orders, 1000)
    keys = {}
    for number in range(3):
        _, subject = payment.subject_of(many)
        if number == 1:
            fault(pool, "charge", negative=True, once=True)
        if number == 2:
            fault(pool, "charge", lose=True, once=True)
        keys[number] = many.approve("charge")
    assert contract.ended(many) == ("completed", None)
    for subject in orders:
        assert [units for units, _ in payment.charges(many, subject)] == [1000]
    sent = {
        n: [a for op, a in arrivals(pool, "bank", key) if op == "execute"]
        for n, key in keys.items()
    }
    assert sent == {0: [1], 1: [1, 2], 2: [1]}, sent
    return {"attempts": sent}


def payment_plan():
    return [
        contract.step("reserve"),
        contract.step("cash", 4000, action="charge"),
        contract.step("card", 6000, action="charge"),
        contract.step("record"),
        contract.step("confirm", 10000),
    ]


def nested_order(pool):
    """AT-06 and AT-13: an internal service cannot own a business operation today. It is
    refused before anything is planned, whatever happens to its parent, and an order that
    changes the same stock at the time is not touched."""
    pool.cfg["internal_services"] = {CHILD: {"version": 1}}
    pool.reset()
    other = Order(pool, plan=payment_plan(), cash=4000, card=6000)
    other.approve("reserve")
    parents = [Order(pool, plan=[PAID, SHIP], child=True) for _ in range(2)]
    cancel(parents[1])
    ends = [until(lambda p=p: refusal(p)) for p in parents]
    denied = "nested_effect_denied"
    assert ends[0] == denied and ends[1] in (denied, "cancelled"), ends
    for parent in parents:
        if parent.snapshot()["status"] not in ("cancelled", "failed"):
            cancel(parent)
        until(lambda p=parent: p.snapshot()["status"] in ("cancelled", "failed"))
        for target in ("bank", "sales", "stock"):
            query = "select count(*) from postings where subject=?"
            assert db(pool, target, query, parent.order) == [(0,)]
    for action in ("charge", "charge", "record", "confirm"):
        other.approve(action)
    other.result("completed")
    del pool.cfg["internal_services"]
    return {"parents": ends}


def refusal(order):
    view = order.snapshot()
    if view["status"] == "cancelled":
        return "cancelled"
    error = view["error"] or view["last_step_error"] or {}
    if error.get("code") == "domain_handler_rejected":
        assert view["status"] == "failed" and error.get("handler_code"), view
        return error["handler_code"]
    return error.get("code")


CASES = {
    "stopped_before_delivery": stopped_before_delivery,
    "stopped_after_delivery": stopped_after_delivery,
    "reservation_races": reservation_races,
    "late_negative": late_negative,
    "never_sent": never_sent,
    "mixed_batch": mixed_batch,
    "nested_order": nested_order,
}

if __name__ == "__main__":
    main(__doc__, "orders", CASES, change=package, declared=declared())
