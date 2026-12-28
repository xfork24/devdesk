"""A lost posting ACK followed by real synchronous PostgreSQL promotion."""

import argparse
import json
import os
import tempfile
from contextlib import ExitStack
from pathlib import Path

from domain_runtime import ROOT, infrastructure, until
from runtime_cutover import db as sql
from runtime_pool import Pool, stop
from runtime_saga import Order, adapter, db, fixture
from runtime_saga_faults import Proxy
from runtime_standby import docker, replicate
from runtime_takeover import cycle, pin, rejection
from runtime_transactions_http import uid


def exercise(args):
    args.topology = "machines"
    os.environ["DEVDESK_SDK"] = str(ROOT / "sdk/domain")
    with (
        tempfile.TemporaryDirectory() as tmp,
        infrastructure(Path(tmp)) as (source, cfg),
        ExitStack() as cleanup,
        Pool(Path(tmp), cfg, args) as pool,
    ):
        fixture(pool)
        standby = "saga-" + uid()
        destination = replicate(cleanup, source, standby, cfg["database"])
        old = pool.cfg["durability"] = pin(source)
        pool.cfg["arbitration"] = {
            "space": "orders",
            "database": "postgres",
            "system_id": old["system_id"],
            "targets": ["bank", "stock", "sales"],
        }
        for server in [source, standby]:
            docker("cp", str(ROOT / "sql/runtime"), server + ":/tmp/runtime")
        gate = Proxy(pool)
        pool.cfg["database"] = gate.dsn
        pool.start("control")
        worker = pool.start("runtime")
        sender = adapter(pool)
        business = Order(pool)
        business.approve("reserve")
        business.wait()
        stop(worker)
        gate.arm("saga.observed")
        payment = business.approve("charge")
        gate.landed()
        stop(sender)
        pending = business.snapshot()
        assert pending["status"] == "queued", pending
        # The previous writer reported no commit result. The local target
        # and its signed observation prove that the current ledger is exact.
        proof = json.loads((pool.root / "bank" / (payment + ".json")).read_text())
        before = business.actor.command("observer", "audit", key=payment)["audit"]
        assert before["stage"] == "applied" and before["confirmed"] == 10000
        assert db(pool, "bank", "select units from postings where key=?", payment) == [
            (10000,)
        ]
        assert db(
            pool, "stock", "select state from holds where subject=?", business.order
        ) == [("held",)]
        wire = "select op,attempt,at from arrival where key=? order by rowid"
        asked = db(pool, "bank", wire, payment)
        print(f"charge checked, COMMIT ACK dropped, the bank was asked {asked}", flush=True)
        scope, cursor = sql(
            source, "-c", "SELECT scope,cursor FROM runtime_authority"
        ).split("|")
        if args.layout == 2:
            for script in ("backfill", "activate"):
                sql(source, "-v", f"scope={scope}", "-f", f"/tmp/runtime/{script}.sql")
            assert (
                sql(source, "-c", "SELECT ledger_format FROM runtime_authority") == "2"
            )
        history = json.loads(
            sql(
                source,
                "-v",
                f"scope={scope}",
                "-f",
                "/tmp/runtime/continuity_v2.sql"
                if args.layout == 2
                else "/tmp/runtime/continuity.sql",
            )
        )
        lsn = history["confirmed_lsn"]
        until(
            lambda: (
                sql(standby, "-c", f"SELECT pg_last_wal_replay_lsn()>='{lsn}'::pg_lsn")
                == "t"
            )
        )
        docker("kill", source)
        docker("exec", standby, "pg_ctl", "-D", "/tmp/replica", "-w", "promote")
        rejection(business.snapshot)
        pool.cfg["database"] = destination
        replicate(cleanup, standby, "sync-" + uid(), destination, promoted=True)
        new = pin(standby)
        successor = uid()
        cycle(
            Path(tmp),
            standby,
            {
                "scope": scope,
                "ticket": uid(),
                "prior": pool.cfg["generation"],
                "standby": new["standby"],
                "issued_at": history["issued_at"],
                "successor": successor,
                "system": old["system_id"],
                "database": "postgres",
                "timeline": new["timeline"],
                "source_timeline": old["timeline"],
                "digest": history["digest"],
                "layout": args.layout,
                "cursor": int(cursor),
                "mode": "replica",
                "replica": standby,
                "confirmed_lsn": lsn,
            },
        )
        pool.cfg.update(durability=new)
        rejection(lambda: pool.start("control"))
        pool.cfg.update(generation=successor)
        pool.start("control")
        business.actor.url = pool.url
        assert business.snapshot()["status"] == "queued"
        assert business.actor.post(
            "observer", {"op": "submit_evidence", "envelope": proof}
        )["replay"]
        assert (
            business.actor.command("observer", "audit", key=payment)["audit"] == before
        )
        pool.rpc("cancel", request_id=business.actor.id, command_id=uid())
        adapter(pool)
        for action in ("refund", "refund", "release"):
            business.approve(action)
        result = business.result("cancelled")
        # An adapter that waits too long for the answer asks the bank, and a question closes the
        # attempt there. So the bank may hear of the payment again, but of no attempt twice.
        sent = [attempt for op, attempt in result["arrivals"][payment] if op == "execute"]
        assert sent and len(sent) == len(set(sent)), result["arrivals"][payment]
        asked = [op for op, _ in result["arrivals"][payment]]
        assert ("execute", "execute") not in zip(asked, asked[1:]), asked
        print(f"the bank was asked {db(pool, 'bank', wire, payment)}", flush=True)
        assert result["postings"].count(("charge", 10000)) == 1
        result.update(
            ack_lost=gate.seen,
            lsn=lsn,
            old=old["timeline"],
            new=new["timeline"],
            phases=5,
            layout=args.layout,
        )
        (args.out / "saga-promotion.json").write_text(json.dumps(result, indent=2))
        print(
            "old-generation control denied, prior proof replayed, one charge reversed",
            flush=True,
        )


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--layout", type=int, choices=(1, 2), default=1)
    args = p.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    exercise(args)
