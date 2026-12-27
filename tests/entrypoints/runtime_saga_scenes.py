"""What the Saga scenarios share: an order's decisions and the independent ledger of its target."""

import argparse
import json
import time
from pathlib import Path

from domain_runtime import ROOT, until
from runtime_saga import Order, db, deployment, pool_sql
from runtime_transactions_http import uid


def cancel(order):
    order.pool.rpc("cancel", request_id=order.actor.id, command_id=uid())


def paid(pool):
    """An order that is charged, then cancelled, and waits for its first refund."""
    order = Order(pool)
    for action in ("reserve", "charge"):
        order.approve(action)
    order.wait()
    cancel(order)
    return order


def resolve(order, action, reason="checked with the bank", expected=None, **detail):
    """An administrator's decision. A step the platform took meanwhile makes it read again."""
    command = uid()

    def attempt():
        params = {
            "request_id": order.actor.id,
            "revision": order.snapshot()["revision"],
            "action": action,
            "reason": reason,
            "command_id": command,
            **detail,
        }
        try:
            receipt = order.pool.rpc("resolve", "admin", **params)
        except AssertionError as error:
            if '"stale"' in str(error):
                return None
            assert expected and expected in str(error), error
            return {"refused": expected}
        assert expected is None, receipt
        return receipt

    return until(attempt)


def refunds(order):
    """(units, original entry) of each refund in the bank's own ledger."""
    return db(
        order.pool,
        "bank",
        "select units,original from postings where subject=? and action='refund' order by rowid",
        order.order,
    )


def entry(order):
    """The bank's number for the original charge."""
    [(receipt,)] = db(
        order.pool,
        "bank",
        "select receipt from postings where subject=? and action='charge'",
        order.order,
    )
    return receipt


def owned(order, *moves):
    """The order names its next actions and who may take them."""
    handling = until(lambda: order.snapshot().get("handling"))
    offered = {move["action"] for move in handling["actions"]}
    assert set(moves) <= offered, (moves, handling)
    assert handling["responsible"] and handling["message"], handling
    return handling


def slots(pool):
    """Requests that still occupy a place in the service's queue."""
    return int(
        pool_sql(
            pool,
            "SELECT count(*) FROM runtime_record WHERE kind='request' "
            "AND body->>'status' NOT IN ('completed','failed','cancelled')",
        )
    )


def main(description, name, cases, **settings):
    """`script [case...] --host H --out D`; without names every case runs."""
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("cases", nargs="*", choices=[[], *cases], default=[])
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    report = {}
    with deployment(args, **settings) as pool:
        for case in args.cases or cases:
            pool.reset()
            started = time.monotonic()
            report[case] = cases[case](pool)
            assert slots(pool) == 0, f"{case}: an ended order keeps its place"
            print(f"{case}: OK {time.monotonic() - started:.0f}s", flush=True)
    (args.out / f"{name}.json").write_text(json.dumps(report, indent=2))
