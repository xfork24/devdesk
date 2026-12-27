"""Import a stopped ordinary L2 deployment, retaining its unsettled refund."""

import argparse
import copy
import hashlib
import json
import runpy
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import runtime_saga
from domain_runtime import ROOT, infrastructure, until
from runtime_binding import package
from runtime_cutover import db
from runtime_pool import Pool, stop
from runtime_transactions import balances, target, verify_reversed
from runtime_transactions_http import Scene, uid


def digest(*parts):
    return hashlib.sha256(
        json.dumps(parts, separators=(",", ":"), ensure_ascii=False).encode()
    ).hexdigest()


def bundle(pool):
    path = pool.root / "charge.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=package
    )
    sha = hashlib.sha256(path.read_bytes()).hexdigest()
    cap = {
        "target": "local",
        "currency": "CNY",
        "key_namespace": "register.transfer",
        "idempotent": True,
        "lookup": True,
        "close_attempt": True,
        "atomic": False,
        "compensate": True,
        "result_lookup": False,
        "max_units": 10000,
    }
    pool.cfg.update(
        digest=sha, packages={sha: str(path)}, transaction_targets={"transfer": cap}
    )


def pending(pool):
    ctrl = pool.start("control")
    worker = pool.start("runtime")
    actor = Scene(pool.url, pool.cfg)
    order = "订单,旧-" + uid()
    actor.prefix = order
    payload = {
        "input": {"order": order, "deadline": actor.now + 600000},
        "request_key": uid(),
    }
    first = pool.rpc("submit", **payload)
    actor.id = first["request_id"]
    pending = pool.wait(actor.id, "blocked")["pending_transactions"][0]
    stop(worker)
    key = pending["key"]
    assert key == digest("business/v1", "register.transfer", order)
    target_db = pool.root / "balances.sqlite"
    target(target_db, uid(), {"action": "reserve", "order": order})
    target(target_db, uid(), {"action": "approve", "order": order, "amount": 10000})
    actor.claim()
    actor.approved[key] = pending["digest"]
    actor.command(
        "approver",
        "approve",
        key=key,
        digest=pending["digest"],
        until=actor.now + 600000,
    )
    out = actor.send("worker", key)
    target(target_db, key, out["payload"], "committed")
    pool.rpc("cancel", request_id=actor.id, command_id=uid())
    actor.claim("compensator")
    actor.observe(target_db, key)
    refund = uid()
    actor.approve("compensator", actor.specification(refund, "refund", reverse=key))
    command = actor.send("compensator", refund)
    target(target_db, refund, command["payload"], "committed")
    stop(ctrl)
    return actor, key, refund, payload, first, target_db


def import_manifest(name, manifest, denied=False):
    # Supply sensitive JSON via stdin. Never put it in the argument vector.
    encoded = json.dumps(manifest, ensure_ascii=False).encode().hex()
    script = f"SELECT convert_from(decode('{encoded}','hex'),'UTF8') AS manifest \\gset\n\\i /tmp/runtime/import_occupations.sql\n"
    try:
        answer = db(name, "-f", "-", data=script.encode())
    except subprocess.CalledProcessError:
        if denied:
            return
        raise
    assert not denied, "accepted invalid import"
    return int(answer.splitlines()[-1])


def exercise(args, path, split):
    path.mkdir()
    with infrastructure(path) as (name, cfg), Pool(path, cfg, args) as pool:
        subprocess.run(
            ["docker", "cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime"],
            check=True,
        )
        bundle(pool)
        actor, key, refund, payload, first, target_db = pending(pool)

        def query(s):
            return db(name, "-c", s)

        source = query("SELECT scope FROM runtime_authority")

        def sql(script, *args):
            return db(
                name, "-v", f"scope={source}", *args, "-f", f"/tmp/runtime/{script}.sql"
            )

        # The fixture carries a retained pre-upgrade alias from an old manual channel.
        alias = uid()
        manual = uid()
        query(f"""UPDATE runtime_record SET body=jsonb_set(body,'{{aliases,{alias}}}',to_jsonb('{key}'::text))
           WHERE kind='meta' AND key='transactions'""")
        if split:
            for script in ("002", "backfill", "activate"):
                sql(script)
        suffix = "_v2" if split else ""
        # A new signed package uses another key namespace and targets. The
        # authority identity, independent of either deployment, must match.
        successor = copy.copy(pool)
        successor.cfg = dict(pool.cfg, namespace=uid(), project_id="v2")
        successor.scope = dict(pool.scope, project_id="v2")
        successor.fresh = True
        runtime_saga.fixture(successor)
        bank = successor.cfg["saga_targets"]["bank"]
        route = {k: bank[k] for k in ("scope", "merchant", "account", "generation")}
        route["action"] = "charge"
        current = digest(
            "business/v2",
            route["scope"],
            route["merchant"],
            route["account"],
            actor.prefix,
            "charge",
            route["generation"],
        )
        space = "merchant-" + uid()
        manifest = {
            "scope": source,
            "generation": pool.cfg["generation"],
            "source_digest": "0" * 64,
            "space": space,
            "retired_writer_receipt": "test-stopped-" + uid(),
            "egress_receipt": "test-closed-" + uid(),
            "entries": [
                {
                    "operation": key,
                    "item": actor.prefix,
                    "key_namespace": "register.transfer",
                    "route": route,
                    "manual": [manual],
                }
            ],
        }
        import_manifest(name, manifest, True)
        query("UPDATE runtime_authority SET enabled=false")
        before = sql("witness" + suffix)
        assert len(before) == 64
        manifest["source_digest"] = before
        entry = manifest["entries"][0]
        for bad in (
            dict(manifest, entries=[]),
            dict(manifest, egress_receipt=""),
            dict(manifest, entries=[dict(entry, item="unbound")]),
            dict(manifest, entries=[dict(entry, route=dict(route, action="refund"))]),
            dict(manifest, entries=[entry, entry]),
            dict(manifest, source_digest="a" * 64),
        ):
            import_manifest(name, bad, True)
        assert (
            query("SELECT count(*) FROM runtime_record WHERE kind='shared_occupation'")
            == "0"
        )
        # A previously imported claimant in another namespace is a hard collision.
        opaque = digest("occupation/v1", space, manual)
        query(f"""INSERT INTO runtime_authority(scope,generation,enabled) VALUES('collision','offline',false);
        INSERT INTO runtime_record(scope,kind,key,body) VALUES('collision','shared_occupation','{opaque}','"prior"')""")
        import_manifest(name, manifest, True)
        query(
            "DELETE FROM runtime_record WHERE scope='collision'; DELETE FROM runtime_authority WHERE scope='collision'"
        )
        assert (
            query("SELECT count(*) FROM runtime_record WHERE kind='shared_occupation'")
            == "0"
        )
        claims = import_manifest(name, manifest)
        assert claims == 6
        expected = digest(actor.id, key)
        for item in (key, alias, current, manual, refund):
            row = digest("occupation/v1", space, item)
            assert (
                query(
                    f"SELECT body#>>'{{}}' FROM runtime_record WHERE kind='shared_occupation' AND key='{row}'"
                )
                == expected
            )
        posting = digest("posting/v1", space, "local", key)
        assert (
            query(
                f"SELECT body#>>'{{}}' FROM runtime_record WHERE kind='shared_occupation' AND key='{posting}'"
            )
            == expected
        )
        for command in (
            "DELETE FROM runtime_record WHERE kind='shared_occupation'",
            "DELETE FROM runtime_record WHERE kind='business_mapping'",
            "DELETE FROM runtime_record WHERE key='imported_space'",
            "UPDATE runtime_authority SET enabled=true",
        ):
            try:
                query(command)
            except subprocess.CalledProcessError:
                continue
            raise AssertionError("imported claims were not protected")
        assert query("SELECT enabled FROM runtime_authority") == "f"
        after = sql("witness" + suffix)
        assert len(after) == 64 and after != before
        generation = uid()
        marker = query("SELECT cursor FROM runtime_authority")
        assert (
            sql(
                "rotate" + suffix,
                "-v",
                f"old_generation={pool.cfg['generation']}",
                "-v",
                f"new_generation={generation}",
                "-v",
                f"watermark={marker}",
                "-v",
                f"source_digest={after}",
            )
            == generation
        )
        pool.cfg["generation"] = generation
        try:
            pool.start("control")
        except AssertionError as exc:
            assert "startup failed" in str(exc)
        else:
            raise AssertionError("old config bypassed imported arbitration")
        shared = {
            "system_id": query(
                "SELECT system_identifier::text FROM pg_control_system()"
            ),
            "database": "postgres",
            "space": space,
            "targets": ["local"],
        }
        pool.cfg["arbitration"] = shared
        pool.start("control")
        assert pool.rpc("submit", **payload) == first
        actor.url = pool.url
        actor.claim("compensator")
        actor.command(
            "compensator", "permit", key=refund, expected_error="needs_reconciliation"
        )
        actor.observe(target_db, refund)
        target(target_db, uid(), {"action": "release", "order": actor.prefix})
        actor.post("compensator", {"op": "finish", "status": "cancelled"})
        verify_reversed(balances(target_db))
        # Fresh project, same merchant. Only the stored opaque key links them.
        other = copy.copy(pool)
        other.cfg = dict(pool.cfg, namespace=uid(), project_id="peer")
        other.scope = dict(pool.scope, project_id="peer")
        other.fresh = True
        other.start("control")
        other.start("runtime")
        with ThreadPoolExecutor(2) as ex:
            replay = ex.submit(pool.rpc, "submit", **payload)
            competing = other.rpc("submit", input=payload["input"], request_key=uid())[
                "request_id"
            ]
            assert replay.result() == first

        def check():
            r = other.rpc("get", request_id=competing)
            assert r["status"] not in ("completed", "blocked"), r
            return r if r["status"] == "failed" else None

        assert until(check)["error"]["code"] == "business_key_reserved"
        successor.cfg["arbitration"] = dict(shared, targets=["bank", "stock", "sales"])
        successor.start("control")
        successor.start("runtime")
        runtime_saga.adapter(successor)
        data = dict(
            payload["input"],
            deadline=int(time.time() * 1000) + 240000,
            amount=10000,
            atomic=False,
        )
        v2 = Scene(successor.url, successor.cfg)
        v2.id = successor.rpc("submit", input=data, request_key=uid())["request_id"]

        def next_step():
            view = successor.rpc("get", request_id=v2.id)
            if view["status"] == "failed":
                return view
            nxt = view.get("saga_next") or {}
            return nxt if nxt.get("op") == "approve" else None

        step = until(next_step)
        assert step.get("op") == "approve", step
        v2.command(
            "approver",
            "approve",
            key=step["key"],
            digest=step["digest"],
            until=data["deadline"],
        )

        def denied_charge():
            next_op = next_step()
            if next_op and next_op.get("op") == "approve":
                if step["key"] == next_op["key"]:
                    return None
                audit = v2.command("approver", "audit", key=next_op["key"])["audit"]
                assert audit["payload"]["action"] == "release", audit
                v2.command(
                    "approver",
                    "approve",
                    key=next_op["key"],
                    digest=next_op["digest"],
                    until=data["deadline"],
                )
                return None
            return next_op

        with ThreadPoolExecutor(2) as ex:
            legacy_replay = ex.submit(pool.rpc, "submit", **payload)
            final = until(denied_charge, 20)
            assert final["error"]["code"] == "business_key_reserved", final["error"]
            assert legacy_replay.result() == first
        assert not runtime_saga.db(
            successor,
            "bank",
            "select action from postings where subject=?",
            actor.prefix,
        )
        stock = runtime_saga.db(
            successor, "stock", "select state from holds where subject=?", actor.prefix
        )
        assert stock == [("released",)], stock
        actor.post(
            "admin",
            {
                "method": "service.access.revoke",
                "params": dict(
                    pool.scope,
                    principal="requester",
                    role="requester",
                    expected_epoch=1,
                    command_id=uid(),
                ),
            },
            rpc=True,
        )
        try:
            pool.rpc("submit", **payload)
        except AssertionError as exc:
            assert "denied" in str(exc)
        else:
            raise AssertionError("revoked principal recovered a replay")
        if split:
            sql("rollback")
        refund_posting = digest("posting/v1", space, "local", refund)
        assert query(
            f"SELECT body#>>'{{}}' FROM runtime_record WHERE scope='{source}' AND kind='shared_occupation' AND key='{refund_posting}'"
        ) == digest(actor.id, refund)
        assert (
            query(
                f"SELECT count(*) FROM runtime_record WHERE scope='{source}' AND kind='shared_occupation'"
            )
            == "7"
        )
        return {
            "ledger_format": 2 if split else 1,
            "claims": claims,
            "with_recovered_refund_posting": 7,
            "revoked_replay_denied": True,
            "competing_entry_denied": True,
            "v2_charge_denied": True,
            "released_stock": stock,
            "net": balances(target_db),
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        result = []
        for split in (False, True):
            result.append(exercise(args, Path(tmp) / str(split), split))
            print(result[-1], flush=True)
        (args.out / "occupations.json").write_text(json.dumps(result, indent=2))
