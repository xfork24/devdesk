"""Two sides that want the same thing at once, 20 times in each order (AT-02, AT-10, AT-12).

Who begins is decided by the round, not by luck: one side acts, the other follows after a short lag,
then the other way round, then both leave the same barrier. The entries of the target decide.

The targets keep the default pauses of the protocol. The other suites declare a first question after
600 ms, which also ends the right to send: a slow disk then loses one permit after the other.
"""

import threading
import time

import runtime_saga_contract as contract
from domain_runtime import until
from runtime_saga import Order, db, fault
from runtime_saga_orders import attempt, settled
from runtime_saga_orders import declared as orders
from runtime_saga_scenes import cancel, entry, main, refunds
from runtime_transactions_http import uid

ROUNDS = 20
# Seconds between the first and the second side.
ORDERS = {"first": (0, 0.03), "second": (0.03, 0), "together": (0, 0)}


def declared():
    """The sale and its later refunds, and a reservation that runs out during the case."""
    short = {name: rule for name, rule in orders().items() if name in ("brief", "take")}
    return contract.contract() | short


def package(directory, manifest):
    contract.package(directory, manifest)
    manifest["services"][0]["transactions"] = declared()


def race(*sides):
    """Runs the sides from one barrier, each with its own lag, and returns what they said."""
    barrier, said = threading.Barrier(len(sides)), [None] * len(sides)

    def run(n, act, lag):
        barrier.wait()
        time.sleep(lag)
        try:
            said[n] = act()
        except AssertionError as error:
            said[n] = error

    threads = [
        threading.Thread(target=run, args=(n, act, lag))
        for n, (act, lag) in enumerate(sides)
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return said


def last_item(pool):
    """AT-02: two orders are approved for the last item. One gets it, and the other none of it."""
    wins = {}
    for name, lags in ORDERS.items():
        pool.reset()
        wins[name] = [0, 0]
        for n in range(ROUNDS):
            orders = [
                Order(
                    pool,
                    plan=[contract.step("reserve"), contract.step("charge", 10000)],
                )
                for _ in range(2)
            ]
            for order in orders:
                order.wait()
            said = race(
                *(
                    (lambda o=o: o.approve("reserve"), lag)
                    for o, lag in zip(orders, lags)
                )
            )

            def decided(order):
                """Refused, or asking for the approval of what comes after the reservation."""
                view = order.snapshot()
                step = view["saga_next"] or {}
                later = (
                    step.get("op") == "approve"
                    and step["key"] not in order.approvals["reserve"]
                )
                return view["status"] == "failed" or later

            for order in orders:
                try:
                    until(lambda o=order: decided(o), 90)
                except AssertionError:
                    print(
                        name,
                        n,
                        "undecided",
                        said,
                        [o.snapshot() for o in orders],
                        flush=True,
                    )
                    raise
            held = [
                db(pool, "stock", "select state from holds where subject=?", o.order)
                for o in orders
            ]
            got = [i for i, rows in enumerate(held) if rows == [("held",)]]
            assert len(got) == 1 and held[1 - got[0]] == [], held
            winner, loser = orders[got[0]], orders[1 - got[0]]
            assert loser.snapshot()["status"] == "failed", loser.snapshot()
            assert db(
                pool,
                "stock",
                "select count(*) from postings where subject=?",
                loser.order,
            ) == [(0,)]
            wins[name][got[0]] += 1
            cancel(winner)
            winner.approve("release")
            end = winner.wait()
            assert end["op"] == "cancelled", (end, winner.events, winner.snapshot())
    # The one that began was served first often enough to say that both orders really happened.
    assert wins["first"][0] and wins["second"][1], wins
    return wins


def balance(pool):
    """AT-10: 7000 and 7000 of a charge of 10000. One of them goes back, whoever asks first."""
    wins = {}
    for name, lags in ORDERS.items():
        pool.reset()
        wins[name] = [0, 0]
        for _ in range(ROUNDS):
            sale = contract.sold(pool)
            original = entry(sale)
            rivals = race(
                *(
                    (lambda: contract.refund(pool, sale, 7000, receipt=original), lag)
                    for lag in lags
                )
            )
            steps = [rival.wait() for rival in rivals]
            ops = [step["op"] for step in steps]
            assert sorted(ops) == ["approve", "failed"], steps
            winner = ops.index("approve")
            assert steps[1 - winner]["error"]["code"] == "insufficient_capacity", steps
            rivals[winner].approve("refund")
            assert contract.ended(rivals[winner]) == ("completed", None)
            assert refunds(sale) == [(7000, original)], refunds(sale)
            wins[name][winner] += 1
    return wins


def unknown_part(pool):
    """AT-10: 4000 went back and nobody knows about the other 6000. Not a single unit is left."""
    sale = contract.sold(pool)
    known = contract.refund(pool, sale, 4000)
    known.approve("refund")
    assert contract.ended(known) == ("completed", None)
    held = fault(pool, "refund", processing=True, no_close=True)
    unknown = contract.refund(pool, sale, 6000)
    unknown.approve("refund")
    until(lambda: (unknown.snapshot()["saga_next"] or {}).get("op") == "probe", 90)
    assert contract.ended(contract.refund(pool, sale, 1)) == (
        "failed",
        "insufficient_capacity",
    )
    held.unlink()

    def over():
        view = unknown.snapshot()
        step = view["saga_next"] or {}
        if step.get("op") == "approve":
            attempt(unknown, lambda o: o.approve("refund"))
        return view["status"] in ("completed", "failed") and view["status"]

    status = until(over, 180)
    back = [units for units, _ in refunds(sale)]
    assert back == ([4000, 6000] if status == "completed" else [4000]), (status, back)
    return {"refunds": back, "status": status}


def reservation(pool):
    """AT-12: a confirmation, a cancellation and the end of the reservation, each first in turn."""
    ends = {}
    # How long before its end the rivals start, the lag of the confirmation, that of the cancellation.
    for name, (offset, confirm, stop) in {
        "confirmed first": (-4, 0, 0.4),
        "cancelled first": (-4, 0.1, 0),
        "expired first": (0.05, 0, 0),
        "all at once": (-0.15, 0, 0),
    }.items():
        ends[name] = {}
        for _ in range(ROUNDS):
            plan = [
                contract.step("brief", action="reserve"),
                contract.step("take", 10000, action="confirm"),
            ]
            order = Order(pool, plan=plan)
            order.approve("reserve")
            order.wait()
            [(until_ms,)] = db(
                pool, "stock", "select until_ms from holds where subject=?", order.order
            )
            time.sleep(max(0, until_ms / 1000 + offset - time.time()))
            race(
                (lambda o=order: attempt(o, lambda x: x.approve("confirm")), confirm),
                (lambda o=order: attempt(o, cancel), stop),
            )
            status, state = settled(order)
            ends[name][f"{status}/{state}"] = ends[name].get(f"{status}/{state}", 0) + 1
    assert "completed/confirmed" in ends["confirmed first"], ends
    assert not any(end.startswith("completed") for end in ends["cancelled first"]), ends
    assert not any(end.startswith("completed") for end in ends["expired first"]), ends
    return ends


CASES = {
    "last_item": last_item,
    "balance": balance,
    "unknown_part": unknown_part,
    "reservation": reservation,
}

if __name__ == "__main__":
    main(__doc__, "rivals", CASES, change=package, declared=declared(), tls=True)
