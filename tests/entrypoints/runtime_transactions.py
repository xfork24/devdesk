"""Independent R0 transaction oracle and crash barriers (no Host required)."""

import argparse
import json
import selectors
import sqlite3
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

FIXTURE = Path(__file__).resolve().parents[1] / "fixtures/domain-services/transactions"


def target(db, key, payload=None, kill_at=""):
    command = {"key": key}
    if payload is not None:
        command["payload"] = payload
    with subprocess.Popen(
        [sys.executable, FIXTURE / "target.py", db, kill_at],
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as child:
        try:
            child.stdin.write(json.dumps(command) + "\n")
            child.stdin.flush()
            if kill_at:
                with selectors.DefaultSelector() as poll:
                    poll.register(child.stdout, selectors.EVENT_READ)
                    assert poll.select(10), kill_at
                assert child.stdout.readline().strip() == kill_at
                child.kill()
                assert child.wait(5) < 0
                return None
            out, _ = child.communicate(timeout=10)
            assert child.returncode == 0, out
            return json.loads(out)
        finally:
            if child.poll() is None:
                child.kill()


def balances(path):
    with sqlite3.connect(path) as db:
        return {
            "transfers": db.execute(
                "select delta from payments order by rowid"
            ).fetchall(),
            "holds": db.execute("select owner from holds").fetchall(),
            "arrivals": db.execute("select count(*) from arrivals").fetchone()[0],
            "effects": db.execute("select count(*) from inbox").fetchone()[0],
        }


def verify_reversed(ledger):
    assert ledger["transfers"] == [(10000,), (-10000,)], ledger
    assert not ledger["holds"], ledger


def baseline(db, mutant=False):
    reserve = {"order": "O17", "action": "reserve"}
    target(db, "R8", reserve, "before_commit")
    assert target(db, "R8") == {"status": "unknown"}
    assert balances(db)["holds"] == []
    target(db, "R8", reserve, "committed")
    assert target(db, "R8")["status"] == "applied"
    assert target(db, "R9", dict(reserve, order="O18"))["status"] == "rejected"
    payment = dict(reserve, action="charge", amount=10000)
    assert target(db, "P9", payment)["reason"] == "no_approval"
    assert target(db, "A3", dict(payment, action="approve"))["status"] == "applied"
    target(db, "P9", payment, "arrived")
    assert target(db, "P9")["status"] == "unknown"
    target(db, "P9", payment, "committed")
    assert target(db, "P9")["payload"] == payment
    assert (
        target(db, "P9", dict(payment, amount=999))["reason"] == "idempotency_conflict"
    )
    with ThreadPoolExecutor(4) as pool:
        replies = list(pool.map(lambda _: target(db, "P9", payment), range(4)))
    assert replies == [target(db, "P9")] * 4
    if mutant:
        target(db, "wrong-new-key", payment)
    refund = dict(payment, action="refund")
    target(db, "F7", refund, "committed")
    assert target(db, "F7")["payload"] == refund
    if mutant:
        target(db, "wrong-new-refund", refund)
    assert target(db, "L1", dict(reserve, action="release"))["status"] == "applied"
    return balances(db)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="runtime-transactions-") as name:
        root = Path(name)
        result = baseline(root / "target.db")
        verify_reversed(result)
        mutant = baseline(root / "mutant.db", True)
        assert sum(row[0] for row in mutant["transfers"]) == 0
        try:
            verify_reversed(mutant)
        except AssertionError:
            result["duplicate_with_zero_net_detected"] = True
        else:
            raise AssertionError("oracle missed duplicate charge and duplicate refund")
        if args.out:
            args.out.mkdir(parents=True, exist_ok=True)
            (args.out / "target.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result))


if __name__ == "__main__":
    main()
