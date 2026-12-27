"""How a stopped order ends when its money cannot simply go back.

A refund that is refused or expires is replaced by a new one with its own approval. An amount
that stays with the target needs a named person. The target's own ledger judges every case.
"""

from runtime_saga import db, fault
from runtime_saga_scenes import entry, main, owned, paid, refunds, resolve


def refused_refund(pool):
    """AT-17: the bank declines one refund. A new approval returns the money once."""
    order = paid(pool)
    order.wait()
    fault(pool, "refund", reject=True, once=True)
    refused = order.approve("refund")
    step = order.wait()
    assert (step["op"], step["reason"]) == ("review", "undo_refused"), step
    handling = owned(order, "replace_undo", "accept_residual")
    assert refunds(order) == [], "a declined refund moves nothing"
    resolve(order, "replace_undo", key=order.approvals["charge"][0], units=4000)
    assert order.approve("refund") != refused
    # The rest is another decision: after a refusal nothing is planned by itself.
    step = order.wait()
    assert (step["op"], step["remaining"]) == ("review", 6000), step
    resolve(order, "replace_undo", key=order.approvals["charge"][0])
    order.approve("refund")
    order.approve("release")
    order.result("cancelled")
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    return {"handling": handling, "refunds": refunds(order)}


def late_approval(pool):
    """AT-17 and AT-03: nobody approves the refund in time, or its approver refuses it."""
    order = paid(pool)
    step = order.wait()
    order.actor.command(
        "approver",
        "reject",
        key=step["key"],
        digest=step["digest"],
        attempt=step["attempt"],
        reason="wrong amount",
    )
    step = order.wait()
    assert (step["op"], step["reason"]) == ("review", "undo_refused"), step
    resolve(order, "replace_undo", key=order.approvals["charge"][0], units=10000)
    # One refund over the whole amount, instead of the two parts the contract plans.
    order.approve("refund")
    order.approve("release")
    order.result("cancelled")
    assert refunds(order) == [(10000, entry(order))]
    return {"refunds": refunds(order)}


def residual(pool):
    """A fee keeps a part with the bank. A named person closes the order with it."""
    order = paid(pool)
    charge = order.approvals["charge"][0]
    order.wait()
    db(
        pool,
        "bank",
        "update account set fee=100,manual_refunds=500 where key=?",
        charge,
    )
    order.approve("refund")
    order.approve("refund")
    assert order.wait()["reason"] == "undo_refused"
    resolve(order, "replace_undo", key=charge, units=5400)
    order.approve("refund")
    step = order.wait()
    assert step["op"] == "review" and step["residual"] == 600, step
    items = [{"key": charge, "units": 700}]
    resolve(
        order,
        "accept_residual",
        expected="residual_mismatch",
        items=items,
        responsible="lin",
    )
    items[0]["units"] = 600
    resolve(order, "accept_residual", items=items, responsible="lin")
    order.approve("release")
    end = order.wait()
    view = order.snapshot()
    assert end["op"] == "failed" and view["error"]["code"] == "closed_with_residual", (
        view
    )
    [left] = view["settlement"]["items"]
    assert (left["units"], left["returned"], left["responsible"]) == (
        600,
        9400,
        "lin",
    ), left
    assert refunds(order) == [(4000, entry(order)), (5400, entry(order))]
    return {"settlement": view["settlement"], "refunds": refunds(order)}


CASES = {
    "refused_refund": refused_refund,
    "late_approval": late_approval,
    "residual": residual,
}


if __name__ == "__main__":
    main(__doc__, "settlement", CASES)
