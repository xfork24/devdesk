"""Independent, disposable inventory and settlement authority for fault tests.

Commands arrive on stdin, one per process. This target sees neither service
state nor its request/lease identifiers. Only the original external operation
key and immutable payload are accepted for replay.
"""

import json
import sqlite3
import sys
from pathlib import Path


def barrier(stage, pause):
    if pause == stage:
        print(stage, flush=True)
        if sys.stdin.readline().strip() != "continue":
            raise SystemExit("test driver disappeared")


def apply(db, payload):
    kind, order = payload["action"], payload["order"]
    if kind == "reserve":
        db.execute("insert into holds values (?, 1)", (order,))
    elif kind == "release":
        if db.execute("delete from holds where owner=?", (order,)).rowcount != 1:
            raise ValueError("no_hold")
    elif kind == "approve":
        db.execute("insert into approvals values (?, ?)", (order, payload["amount"]))
    elif kind in ("charge", "refund"):
        amount = payload["amount"]
        if type(amount) is not int or amount <= 0:
            raise ValueError("bad_amount")
        if kind == "charge":
            if not db.execute(
                "select 1 from approvals join holds using(owner) where owner=? and amount=?",
                (order, amount),
            ).fetchone():
                raise ValueError("no_approval")
            # Deliberately no dedup by order: a newly minted operation key
            # really will cause a second charge and must fail the oracle.
        else:
            if (
                amount
                > db.execute(
                    "select coalesce(sum(delta),0) from payments where owner=?",
                    (order,),
                ).fetchone()[0]
            ):
                raise ValueError("excess_refund")
            amount = -amount
        db.execute("insert into payments values (?, ?)", (order, amount))
    else:
        raise ValueError("unsupported")


def run(path, cmd, pause):
    db = sqlite3.connect(path, isolation_level=None)
    db.executescript("""
        create table if not exists holds(owner text primary key, slot integer unique);
        create table if not exists payments(owner text, delta integer);
        create table if not exists approvals(owner text primary key, amount integer);
        create table if not exists inbox(id text primary key, payload text, receipt text);
        create table if not exists arrivals(id text);
    """)
    key = cmd["key"]
    if "payload" not in cmd:
        row = db.execute("select receipt from inbox where id=?", (key,)).fetchone()
        return json.loads(row[0]) if row else {"status": "unknown"}
    db.execute("insert into arrivals values (?)", (key,))
    barrier("arrived", pause)
    db.execute("begin immediate")
    body = json.dumps(cmd["payload"], sort_keys=True, separators=(",", ":"))
    row = db.execute("select payload,receipt from inbox where id=?", (key,)).fetchone()
    if row:
        if row[0] != body:
            raise ValueError("idempotency_conflict")
        return json.loads(row[1])
    apply(db, cmd["payload"])
    receipt = {"status": "applied", "key": key, "payload": cmd["payload"]}
    db.execute("insert into inbox values (?,?,?)", (key, body, json.dumps(receipt)))
    barrier("before_commit", pause)
    db.commit()
    barrier("committed", pause)
    return receipt


if __name__ == "__main__":
    try:
        reply = run(Path(sys.argv[1]), json.loads(sys.stdin.readline()), sys.argv[2])
    except (sqlite3.IntegrityError, ValueError) as error:
        reply = {"status": "rejected", "reason": str(error)}
    print(json.dumps(reply), flush=True)
