"""What a ledger still needs is never removed: an operation without an end, a dispute, and the
original entry that a later refund names. Both layouts of the ledger."""

import json

from domain_runtime import until
from runtime_retention import gone, one, policy, reduced, refused
from runtime_saga import pool_sql
from runtime_saga_contract import (
    SALE,
    contract,
    ended,
    package,
    refund,
    refunds,
    sold,
    split,
)
from runtime_saga import Order
from runtime_saga_scenes import cancel, main

HELD = 4  # Windows that pass without anything being removed.


def held(pool, code, *requests):
    """The report names each of these requests and why it stays."""

    def named():
        found = pool.rpc("health", "admin")["retention"]["oldest_held"]
        codes = {h["request_id"]: h["code"] for h in found}
        return all(codes.get(rid) == code for rid in requests)

    until(named, 60)
    for rid in requests:
        assert one(pool, f"SELECT count(*) FROM runtime_events WHERE request_id='{rid}'") > 0
        assert reduced(pool, rid) is None


def operation(pool, key, change, layout):
    """Changes one entry of the ledger behind the back of the service."""
    scope = pool_sql(pool, f"""SELECT scope FROM runtime_record WHERE kind='request'
        AND key=(SELECT owner FROM (SELECT body->>'owner' owner FROM runtime_f_operations
          WHERE key='{key}' UNION SELECT body#>>'{{operations,{key},owner}}' FROM runtime_record
          WHERE kind='meta' AND key='transactions') o WHERE owner IS NOT NULL)""")
    if layout == 2:
        done = f"""UPDATE runtime_fact SET body=body||'{json.dumps(change)}'
            WHERE scope='{scope}' AND bucket='operations' AND key='{key}'"""
    else:
        done = f"""UPDATE runtime_record SET body=jsonb_set(body,'{{operations,{key}}}',
            body#>'{{operations,{key}}}'||'{json.dumps(change)}')
            WHERE scope='{scope}' AND kind='meta' AND key='transactions'"""
    pool_sql(pool, done)


def kept(pool, layout):
    pool.cfg["retention"] = policy(finished_ms=6000, repeat_ms=6000)
    pool.reset()
    pool.sql = lambda text: pool_sql(pool, text)
    sale, other = sold(pool), sold(pool)
    if layout == 2:
        split(pool, sale.actor.id)
        for order in (sale, other):
            order.actor.url = pool.url
    # As if the bank had never answered about one of the charges.
    [charge] = other.approvals["charge"]
    operation(pool, charge, {"stage": "sent"}, layout)
    waiting = Order(pool, plan=SALE)
    for action in ("reserve", "charge"):
        waiting.approve(action)
    waiting.wait()
    gone(pool, sale.actor.id)
    held(pool, "operation_open", other.actor.id)
    # The record of the sale stays, and with it what recognizes a repeated submission of it. Its
    # events are in the archive.
    assert pool.rpc("get", request_id=sale.actor.id)["status"] == "completed"
    known = f"""SELECT count(*) FROM runtime_record WHERE kind='submission'
        AND body#>>'{{receipt,request_id}}'='{sale.actor.id}'"""
    assert pool_sql(pool, known) == "1"
    refused("request_archived", lambda: pool.rpc("events", request_id=sale.actor.id))
    archived = pool.archive(sale.actor.id)["events"]
    assert [e["revision"] for e in archived] == list(range(1, len(archived) + 1))

    # Money of a reduced sale can still be paid back, and never more than was charged.
    back = refund(pool, sale, 4000)
    back.approve("refund")
    assert ended(back) == ("completed", None)
    assert ended(refund(pool, sale, 6001)) == ("failed", "insufficient_capacity")
    rest = refund(pool, sale, 6000)
    rest.approve("refund")
    assert ended(rest) == ("completed", None)
    assert sorted(units for units, _ in refunds(sale)) == [4000, 6000]
    gone(pool, back.actor.id, rest.actor.id)

    # The order that is still open goes on, also after the epoch of everything around it.
    cancel(waiting)
    for action in ("refund", "refund", "release"):
        waiting.approve(action)
    assert ended(waiting)[0] == "cancelled"

    operation(pool, charge, {"stage": "applied"}, layout)
    pool_sql(
        pool,
        f"""UPDATE runtime_record SET body=body||'{{"tx_discrepancy":true}}'
            WHERE kind='request' AND key='{other.actor.id}'""",
    )
    held(pool, "disputed", other.actor.id)
    pool_sql(
        pool,
        f"""UPDATE runtime_record SET body=body-'tx_discrepancy'
            WHERE kind='request' AND key='{other.actor.id}'""",
    )
    gone(pool, other.actor.id, waiting.actor.id)
    health = pool.rpc("health", "admin")["retention"]
    assert not health["held"], health
    assert pool_sql(pool, "SELECT count(*) FROM runtime_drift") == "0"
    scopes = f"SELECT bool_and(runtime_continuous(scope)) FROM runtime_authority"
    assert pool_sql(pool, scopes) == "t"
    return {"requests": health["requests"], "events": health["events"]}


CASES = {
    "layout1": lambda pool: kept(pool, 1),
    "layout2": lambda pool: kept(pool, 2),
}

if __name__ == "__main__":
    main(__doc__, "retention-ledger", CASES, change=package, declared=contract())
