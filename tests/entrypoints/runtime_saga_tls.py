"""AT-27: the money cases again as in production: over HTTPS with an authority of the company,
and with the questions a target gets that declares no schedule of its own.

The keys and certificates are made for the run and never leave its directory.
"""

import time

import runtime_saga_contract as contract
from domain_runtime import until
from runtime_pool import stop
from runtime_saga import Order, adapter, certificates, db, fault
from runtime_saga_scenes import main
from runtime_saga_settlement import refused_refund
from runtime_saga_targets import (
    charges,
    confirmation_without_body,
    late_confirmation,
    options,
    outage,
    renewal,
)


def declared():
    rules = contract.contract()
    # Longer than the first question, which comes after 5.5 seconds.
    rules["reserve"]["saga"]["reservation_ms"] = 45000
    # As in runtime_saga.py, whose cases run here.
    rules["charge"]["saga"]["undo_parts"] = [4000, 6000]
    return rules


def package(directory, manifest):
    contract.package(directory, manifest)
    manifest["services"][0]["transactions"] = declared()


def crashes(pool):
    """AT-04: an adapter dies with the answer, Control and Runtime are replaced, and the last
    receipt comes late. One order goes through all of it, once."""
    order = Order(pool)
    order.approve("reserve")
    order.wait()
    lost = fault(pool, "charge", lose=True)
    charged = order.approve("charge")
    until(lambda: charges(order))
    for process in pool.adapters:
        process.kill()
        process.wait(timeout=10)
    lost.unlink()
    for process in pool.peers:
        stop(process)
    pool.peers = [pool.start("control"), pool.start("runtime")]
    pool.adapters = [adapter(pool), adapter(pool)]
    order.actor.url = pool.url
    order.approve("record")
    order.wait()
    fault(pool, "confirm", lose=True, once=True)
    order.approve("confirm")
    done = order.result("completed")
    assert charges(order) == [(10000,)]
    sent = [op for op, _ in done["arrivals"][charged]]
    assert sent.count("execute") == 1, sent
    return {"arrivals": done["arrivals"], "postings": done["postings"]}


def stranger(pool):
    """A server with a certificate of somebody else gets neither the order nor the credential."""
    tls = certificates(pool.root / f"other-{pool.cfg['namespace']}")
    sales = pool.targets["sales"]
    sales.crash()
    options(pool, "sales", tls=tls)
    sales.start()
    time.sleep(1)
    order = Order(pool)
    for action in ("reserve", "charge"):
        order.approve(action)
    key = order.approve("record")
    step = until(
        lambda: (
            (order.snapshot()["saga_next"] or {}).get("trouble")
            and order.snapshot()["saga_next"]
        ),
        30,
    )
    assert step["trouble"]["code"] == "target_io", step
    assert db(pool, "sales", "select op from arrival where key=?", key) == []
    sales.crash()
    options(pool, "sales")
    sales.start()
    order.approve("confirm")
    order.result("completed")
    assert db(pool, "sales", "select units from postings where key=?", key) == [(1,)]
    return {"trouble": step["trouble"]}


CASES = {
    "crashes": crashes,
    "later_refunds": contract.later_refunds,
    "refused_refund": refused_refund,
    "renewal": renewal,
    "outage": outage,
    "late_confirmation": late_confirmation,
    "confirmation_without_body": confirmation_without_body,
    "stranger": stranger,
}

if __name__ == "__main__":
    # The quick questions alone take 54 seconds.
    Order.patience = 150
    main(__doc__, "tls", CASES, change=package, declared=declared(), tls=True)
