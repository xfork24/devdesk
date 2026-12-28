"""How a stopped order ends when its money cannot simply go back.

A refund that is refused or expires is replaced by a new one with its own approval. An amount
that stays with the target needs a named person. The target's own ledger judges every case.
"""

import json
import secrets

from domain_runtime import until
from runtime_pool import stop
from runtime_saga import Order, adapter, db, fault
from runtime_saga_scenes import cancel, entry, main, owned, paid, refunds, resolve
from runtime_transactions_http import uid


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


def second_approver(pool):
    """AT-03: the approver loses the permission before the charge has left. Another person
    approves the same operation, and it is charged once."""
    token = secrets.token_hex(24)
    pool.cfg["tokens"][token] = {"principal": "deputy", "role": "approver"}
    pool.reset()
    order = Order(pool)
    order.actor.tokens["approver"] = pool.tokens["approver"]
    order.approve("reserve")
    order.wait()
    for process in pool.adapters:
        stop(process)
    key = order.approve("charge")
    revoke = {
        "principal": "approver",
        "role": "approver",
        "expected_epoch": 1,
        "command_id": uid(),
    }
    order.actor.post(
        "admin",
        {"method": "service.access.revoke", "params": dict(pool.scope, **revoke)},
        rpc=True,
    )
    pool.adapters = [adapter(pool), adapter(pool)]
    until(lambda: (order.snapshot()["saga_next"] or {}).get("op") == "approve")
    assert charged(order) == []
    order.actor.tokens["approver"] = token
    assert order.approve("charge") == key
    order.approve("record")
    order.approve("confirm")
    order.result("completed")
    history = order.actor.command("observer", "audit", key=key)["audit"]["history"]
    voided = [note["detail"] for note in history if note["kind"] == "approval_void"]
    assert [note["approver"] for note in voided] == ["approver"], history
    assert charged(order) == [(10000,)]
    del pool.cfg["tokens"][token]
    return {"voided": voided}


def charged(order):
    return db(
        order.pool,
        "bank",
        "select units from postings where subject=? and action='charge'",
        order.order,
    )


def revoked_package(pool):
    """AT-22: the package is withdrawn after the charge. The order says why it stands still and
    an administrator ends it, although no node may run its handler any more."""
    withdrawn = pool.root / "withdrawals.json"
    withdrawn.touch(mode=0o600)
    withdrawn.write_text(json.dumps({"version": 1}))
    pool.cfg["withdrawals_file"] = str(withdrawn)
    pool.reset()
    order = Order(pool)
    for action in ("reserve", "charge"):
        order.approve(action)
    order.wait()
    withdrawn.write_text(json.dumps({"version": 1, "digests": [pool.cfg["digest"]]}))
    step = order.wait()
    if step["op"] == "approve" and step["direction"] == "forward":
        order.actor.command(
            "approver",
            "approve",
            key=step["key"],
            digest=step["digest"],
            until=order.data["deadline"],
            expected_error="recovery_only",
        )
        owned(order, "cancel")
        cancel(order)
    for action in ("refund", "refund", "release"):
        order.approve(action)
    end = order.wait()
    assert end["op"] in ("cancelled", "failed"), end
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    del pool.cfg["withdrawals_file"]
    return {"ended": end["op"], "refunds": refunds(order)}


CASES = {
    "refused_refund": refused_refund,
    "late_approval": late_approval,
    "residual": residual,
    "second_approver": second_approver,
    "revoked_package": revoked_package,
}


if __name__ == "__main__":
    main(__doc__, "settlement", CASES)
