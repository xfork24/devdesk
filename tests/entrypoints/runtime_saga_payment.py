"""AT-23: one order paid in two ways, and a batch of orders in which some are refused.

The signed contract declares both. The bank's own ledger judges what was taken from whom.
"""

import copy

import runtime_saga_contract as contract
from runtime_saga import Order, db, declarations, fault
from runtime_saga_scenes import cancel, main, refunds, resolve
from runtime_transactions_http import uid


def variant(rule, name, **saga):
    """The same action once more: with a leg, business keys and a predecessor list of its own."""
    other = copy.deepcopy(rule)
    other["key_namespace"] += "." + name
    other["saga"].update(leg=name, **saga)
    return other


def declared():
    rules = declarations()
    rules["reserve"]["saga"]["reservation_ms"] = 120000
    charge, record = rules["charge"], rules["record"]
    del charge["saga"]["undo_parts"]
    split = {
        "reserve": rules["reserve"],
        "cash": variant(charge, "cash", total_pointer="/cash"),
        "card": variant(charge, "card", total_pointer="/card", depends_on=["reserve"]),
        "record": record,
        "confirm": rules["confirm"],
    }
    record["saga"]["depends_on"] = ["cash", "card"]
    split["confirm"]["saga"]["depends_on"] = ["reserve", "cash", "card", "record"]
    # Two charges have no single one that the confirmation could consume.
    del split["confirm"]["saga"]["consumes"]
    del charge["saga"]["hold"]
    batch = {
        "business_key": {"input_pointer": "/orders", "payload_pointer": "/order"},
        "batch": "independent",
    }
    for name, refused in (("many", "continue"), ("strict", "stop")):
        split[name] = (
            variant(
                charge,
                name,
                depends_on=[],
                total_pointer="/amount",
                on_refused=refused,
                business_attempts=2,
            )
            | batch
        )
    split["book"] = (
        variant(record, "book", depends_on=["many"], total_pointer="/amount") | batch
    )
    return split


def package(directory, manifest):
    contract.package(directory, manifest)
    service = manifest["services"][0]
    service["transactions"] = declared()
    service["input_schema"]["properties"].update(
        cash={"type": "integer"},
        card={"type": "integer"},
        orders={"type": "array", "items": {"type": "string"}},
    )


def split_payment(pool):
    """Both ways to pay are charged once, and both go back on their own entry."""

    def order(**extra):
        plan = [
            contract.step("reserve"),
            contract.step("cash", 4000, action="charge"),
            contract.step("card", 6000, action="charge"),
            contract.step("record"),
            contract.step("confirm", 10000),
        ]
        return Order(pool, plan=plan, cash=4000, card=6000, **extra)

    sale = order()
    sale.approve("reserve")
    # The answer about the first one is lost. It is found again, not charged again.
    sale.wait()
    fault(pool, "charge", lose=True, once=True)
    for action in ("charge", "charge", "record", "confirm"):
        sale.approve(action)
    done = sale.result("completed")
    assert done["postings"].count(("charge", 4000)) == 1
    assert done["postings"].count(("charge", 6000)) == 1
    again = order(order=sale.order)
    assert contract.ended(again)[0] == "failed"
    undone = order()
    for action in ("reserve", "charge", "charge"):
        undone.approve(action)
    undone.wait()
    cancel(undone)
    for action in ("refund", "refund", "release"):
        undone.approve(action)
    undone.result("cancelled")
    entries = dict(charges(undone))
    assert sorted(refunds(undone)) == sorted(
        (units, receipt) for units, receipt in entries.items()
    )
    return {"sale": done["postings"], "undone": refunds(undone)}


def charges(order, subject=None):
    return db(
        order.pool,
        "bank",
        "select units,receipt from postings where subject=? and action='charge' order by rowid",
        subject or order.order,
    )


def books(pool, subject):
    return db(pool, "sales", "select state from orders where subject=?", subject)


def lines(orders, units=1000):
    return [{"key": key, "order": key, "units": units} for key in orders]


def batch(pool, operation, orders, units, then=()):
    items = lines(orders, units)
    plan = [{"operation": operation, "action": "charge", "items": items}, *then]
    return Order(pool, plan=plan, orders=orders, amount=units * len(orders))


def subject_of(order):
    """The approval the batch waits for now, and whose order it is."""
    step = order.wait()
    assert step["op"] == "approve", step
    view = order.actor.command("approver", "audit", key=step["key"])["audit"]
    return step, view["payload"]["order"]


def go_through(order, refused=(), declined=()):
    """Answers each item of a batch once: the bank refuses some, the approver declines others."""
    count = len(order.data["orders"])
    keys = {}
    for _ in range(count):
        step, subject = subject_of(order)
        keys[subject] = step["key"]
        if subject in declined:
            order.actor.command(
                "approver",
                "reject",
                key=step["key"],
                digest=step["digest"],
                attempt=0,
                reason="over the limit",
            )
            continue
        if subject in refused:
            fault(order.pool, "charge", reject=True, once=True)
        order.approve("charge")
        if order.wait()["op"] != "approve":
            break
    return keys


def partly_refused(pool):
    """The bank refuses one order and the approver another. The other two are charged and booked."""
    orders = [uid() for _ in range(4)]
    kept = [orders[0], orders[3]]
    book = {
        "operation": "book",
        "action": "record",
        "items": lines(kept),
    }
    many = batch(pool, "many", orders, 1000, [book])
    go_through(many, refused=orders[1:2], declined=orders[2:3])
    for _ in kept:
        many.approve("record")
    assert contract.ended(many) == ("completed", None)
    for key in orders:
        taken = [units for units, _ in charges(many, key)]
        assert taken == ([1000] if key in kept else []), (key, taken)
        assert books(pool, key) == ([("active",)] if key in kept else [])
    # A handler that books a refused order all the same is stopped, and its charges go back.
    others = [uid() for _ in range(2)]
    wrong = dict(book, items=lines(others))
    careless = batch(pool, "many", others, 1000, [wrong])
    go_through(careless, refused=others[1:])
    careless.approve("refund")
    assert contract.ended(careless) == ("failed", "incomplete_batch")
    assert [units for units, _ in charges(careless, others[0])] == [1000]
    return {"charged": kept}


def stopped_and_tried_again(pool):
    """Without that declaration one refusal ends the whole batch. Then every order may be tried
    once more, each after a decision of its own, and nobody is ever charged twice at a time."""
    orders = [uid(), uid()]
    first = batch(pool, "strict", orders, 1000)
    keys = go_through(first, refused=orders[1:])
    first.approve("refund")
    assert contract.ended(first)[0] == "failed"
    # The same orders under a new request are the same business.
    assert contract.ended(batch(pool, "strict", orders, 1000))[0] == "failed"
    allow = {"reason": "the customer has raised the limit", "action": "allow_attempt"}
    for key in keys.values():
        granted = resolve(first, key=key, **allow)
        assert granted["allowed"] == [{"operation": "strict", "attempt": 2}], granted
        resolve(first, key=key, expected="attempt_superseded", **allow)
    second = batch(pool, "strict", orders, 1000)
    keys = go_through(second)
    assert contract.ended(second) == ("completed", None)
    resolve(second, key=keys[orders[0]], expected="not_ended", **allow)
    assert [units for units, _ in charges(second, orders[0])] == [1000, 1000]
    assert [units for units, _ in charges(second, orders[1])] == [1000]
    original = charges(second, orders[0])[0][1]
    paid_back = db(
        pool,
        "bank",
        "select units,original from postings where subject=? and action='refund'",
        orders[0],
    )
    assert paid_back == [(1000, original)], paid_back
    # The declared number of attempts is used up.
    third = batch(pool, "strict", [uid()], 1000)
    [key] = go_through(third, refused=third.data["orders"]).values()
    assert contract.ended(third)[0] == "failed"
    resolve(third, key=key, **allow)
    last = batch(pool, "strict", third.data["orders"], 1000)
    [key] = go_through(last, refused=last.data["orders"]).values()
    assert contract.ended(last)[0] == "failed"
    resolve(last, key=key, expected="attempts_exhausted", **allow)
    assert charges(last, last.data["orders"][0]) == []
    return {"tried again": orders}


CASES = {
    "split_payment": split_payment,
    "partly_refused": partly_refused,
    "stopped_and_tried_again": stopped_and_tried_again,
}

if __name__ == "__main__":
    main(__doc__, "payment", CASES, change=package, declared=declared())
