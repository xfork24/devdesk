"""What a signed contract can express beyond one order that runs through once.

Refunds after the sale is over, two ways to pay, a batch in which one item is refused, another
generation of a business. The target's own ledger judges every case.
"""

import subprocess
import time

from domain_runtime import ROOT, until
from runtime_pool import crash, stop
from runtime_saga import Order, adapter, declarations, fault, pool_sql
from runtime_saga_scenes import entry, main, owned, refunds, resolve
from runtime_transactions_http import uid

HANDLER = """
handlers["intake-register.register"] = ({ input, state, receipt }) => {
  const n = state?.step ?? 0;
  if (n > 0 && !receipt.items.every((i) => i.refused || i.result_digest)) throw Error("missing body");
  const plan = input.plan ?? [{ operation: "reserve", units: 1 }, { operation: "charge", units: input.amount },
    { operation: "record", units: 1 }, { operation: "confirm", units: input.amount }];
  if (n === plan.length)
    return { state: { done: true }, effect: { kind: "complete", files: [], result: { order: input.order } } };
  const { operation, action, items, until, ...one } = plan[n];
  while (Date.now() < (until ?? 0));
  const item = ({ key = input.order, units, ...payload }) => ({ key, units, expires_at: input.deadline,
    payload: { action: action ?? operation, order: input.order, amount: units, ...payload } });
  return { state: { step: n + 1 }, effect: { kind: "transaction", operation,
    ...(items ? { items: items.map(item) } : item(one)) } };
};
"""


def contract():
    """The sale of runtime_saga.py and, as an operation of its own, a refund of an ended sale."""
    declared = declarations()
    # How long the stock is held is not the subject here.
    declared["reserve"]["saga"]["reservation_ms"] = 120000
    declared["refund"] = {
        "target": "bank",
        "currency": "CNY",
        "mode": "irreversible",
        "key_namespace": "sales.refund",
        "batch": "single",
        "max_attempts": 3,
        "result_required": True,
        "business_key": {"input_pointer": "/refund/id", "payload_pointer": "/refund"},
        "payload_schema": {
            "type": "object",
            "required": ["action", "refund", "amount"],
            "properties": {
                "action": {"const": "refund"},
                "refund": {"type": "string"},
                "amount": {"type": "integer", "minimum": 1},
            },
        },
        "saga": {
            "version": 2,
            "action": "refund",
            "owner": "refund-team",
            "depends_on": [],
            "failure": "manual",
            "accepts_residual": True,
            "original_pointer": "/refund/receipt",
            "total_pointer": "/refund/amount",
        },
    }
    return declared


def package(directory, manifest):
    service = manifest["services"][0]
    service["transactions"] = contract()
    service["input_schema"] = {
        "type": "object",
        "required": ["order", "deadline", "amount"],
        "properties": {
            "order": {"type": "string"},
            "deadline": {"type": "integer"},
            "amount": {"type": "integer"},
            "atomic": {"type": "boolean"},
            "plan": {"type": "array"},
            "refund": {"type": "object"},
        },
    }
    with (directory / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


def step(operation, units=1, **more):
    return {"operation": operation, "units": units, **more}


SALE = [step("reserve"), step("charge", 10000), step("record"), step("confirm", 10000)]


def sold(pool):
    """A completed sale, and the bank's number of its charge."""
    sale = Order(pool, plan=SALE)
    for action in ("reserve", "charge", "record", "confirm"):
        sale.approve(action)
    sale.result("completed")
    return sale


def refund(pool, sale, units, number=None, receipt=None):
    """A request that pays back a part of a sale that is over."""
    number = number or uid()
    return Order(
        pool,
        order=sale.order,
        plan=[step("refund", units, key=number, refund=number)],
        refund={"id": number, "receipt": receipt or entry(sale), "amount": units},
    )


def ended(order):
    """How the request ended, without the balance check of a whole sale."""
    step = order.wait()
    return step["op"], (step.get("error") or {}).get("code")


def split(pool, request):
    """Moves the ledger to layout 2, where a command reads only its own part of it."""
    for process in pool.peers + pool.adapters:
        stop(process)
    scope = pool_sql(
        pool,
        f"SELECT scope FROM runtime_record WHERE kind='request' AND key='{request}'",
    )
    source = f"{pool.database}:/tmp/runtime"
    subprocess.run(["docker", "cp", str(ROOT / "sql/runtime"), source], check=True)
    for script in ("002", "backfill", "activate"):
        command = f"psql -X -U postgres -v ON_ERROR_STOP=1 -v scope={scope} -f /tmp/runtime/{script}.sql"
        subprocess.run(
            ["docker", "exec", pool.database, *command.split()],
            check=True,
            capture_output=True,
        )
    pool.peers = [pool.start("control"), pool.start("runtime")]
    pool.adapters = [adapter(pool), adapter(pool)]


def later_refunds(pool):
    """AT-21: two refunds after the sale, one asked for twice at once. Together they never
    exceed the charge, each has its own approval, and all name the original entry."""
    sale = sold(pool)
    original = entry(sale)
    first = refund(pool, sale, 3000)
    assert first.wait()["op"] == "approve" and refunds(sale) == []
    view = first.actor.command("approver", "audit", key=first.wait()["key"])["audit"]
    assert view["original"] == {
        "key": sale.approvals["charge"][0],
        "request": sale.actor.id,
        "receipt": original,
        "applied": 10000,
        "refundable": 7000,
    }, view["original"]
    first.approve("refund")
    assert ended(first) == ("completed", None)
    # 5000 and 4000 ask at the same time for the 7000 that are left.
    rivals = [refund(pool, sale, 5000), refund(pool, sale, 4000)]
    outcome = [rival.wait() for rival in rivals]
    assert sorted(step["op"] for step in outcome) == ["approve", "failed"], outcome
    [loser] = [step for step in outcome if step["op"] == "failed"]
    assert loser["error"]["code"] == "insufficient_capacity", loser
    [winner] = [r for r, step in zip(rivals, outcome) if step["op"] == "approve"]
    # The larger ledger reads only what a command needs. The shared balance is part of that.
    split(pool, sale.actor.id)
    for order in (sale, winner):
        order.actor.url = pool.url
    winner.approve("refund")
    assert ended(winner) == ("completed", None)
    rest = 7000 - winner.data["refund"]["amount"]
    assert ended(refund(pool, sale, rest + 1)) == ("failed", "insufficient_capacity")
    last = refund(pool, sale, rest)
    last.approve("refund")
    assert ended(last) == ("completed", None)
    # The same refund number under another request is the same business, not a second refund.
    again = refund(pool, sale, rest, number=last.data["refund"]["id"])
    status, code = ended(again)
    assert status == "failed" and code in (
        "idempotency_conflict",
        "business_key_reserved",
    ), code
    paid = refunds(sale)
    assert sum(units for units, _ in paid) == 10000 and len(paid) == 3, paid
    assert {receipt for _, receipt in paid} == {original}
    return {"refunds": paid, "refused": code}


def refused_later_refund(pool):
    """A refund the bank declines gives its share back. An open sale is undone, not refunded."""
    sale = sold(pool)
    declined = refund(pool, sale, 6000)
    declined.wait()
    fault(pool, "refund", reject=True, once=True)
    declined.approve("refund")
    assert ended(declined)[0] == "failed"
    whole = refund(pool, sale, 10000)
    whole.approve("refund")
    assert ended(whole) == ("completed", None)
    assert refunds(sale) == [(10000, entry(sale))]
    assert ended(refund(pool, sale, 1)) == ("failed", "insufficient_capacity")
    assert ended(refund(pool, sale, 1, receipt=uid())) == (
        "failed",
        "original_not_found",
    )
    open_sale = Order(pool, plan=SALE)
    for action in ("reserve", "charge"):
        open_sale.approve(action)
    open_sale.wait()
    assert ended(refund(pool, open_sale, 1)) == ("failed", "original_unsettled")
    for action in ("record", "confirm"):
        open_sale.approve(action)
    open_sale.result("completed")
    return {"refunds": refunds(sale)}


def working(order, since):
    status, epoch = pool_sql(
        order.pool,
        "SELECT body->>'status', body->>'epoch' FROM runtime_record "
        f"WHERE kind='request' AND key='{order.actor.id}'",
    ).split("|")
    return status == "running" and int(epoch) > since and int(epoch)


def lost_nodes(pool):
    """AT-22: nodes keep dying in the step after the charge until the platform gives up. The
    order then names the operator, who has it undone."""
    pool.cfg["retry_limit"] = 1
    pool.reset()
    busy = int(time.time() * 1000) + 3600_000
    plan = [step("reserve"), step("charge", 10000), step("record", until=busy)]
    order = Order(pool, plan=plan)
    order.approve("reserve")
    order.approve("charge")
    epoch = 0
    for _ in range(2):
        # The next node has to have taken the step over before it dies as well.
        epoch = until(lambda since=epoch: working(order, since))
        crash(pool.peers[1])
        pool.peers[1] = pool.start("runtime")
    handling = owned(order, "resume", "cancel")
    assert handling["code"] == "lease_losses_exhausted", handling
    step_next = order.snapshot()["saga_next"]
    assert (step_next["op"], step_next["owner"]) == ("review", "operator"), step_next
    assert "transaction_blocked" in pool.rpc("health", "admin")["alerts"]
    resolve(order, "cancel")
    for action in ("refund", "refund", "release"):
        order.approve(action)
    assert ended(order)[0] == "cancelled"
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    del pool.cfg["retry_limit"]
    return {"handling": handling}


CASES = {
    "lost_nodes": lost_nodes,
    "later_refunds": later_refunds,
    "refused_later_refund": refused_later_refund,
}

if __name__ == "__main__":
    main(__doc__, "contract", CASES, change=package, declared=contract())
