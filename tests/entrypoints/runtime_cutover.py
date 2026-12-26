"""Cold handover between two isolated PostgreSQL/MinIO installations."""

import hashlib
import json
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from domain_runtime import ROOT, infrastructure
from runtime_pool import Pool, post


def db(name, *options, data=b""):
    return (
        subprocess.check_output(
            [
                "docker",
                "exec",
                "-i",
                name,
                "psql",
                "-XAtq",
                "-U",
                "postgres",
                "-v",
                "ON_ERROR_STOP=1",
                *options,
            ],
            input=data,
            timeout=25,
        )
        .decode()
        .strip()
    )


def copy_archive(src, dst, scope, digest):
    def transfer(settings, put=None):
        config = f'user = "{settings["access"]}:{settings["secret"]}"'
        url = f"{settings['bucket']}/{scope}/{digest}"
        command = [
            "curl",
            "-q",
            "-fsS",
            "--max-time",
            "10",
            "--config",
            "-",
            "--aws-sigv4",
            "aws:amz:us-east-1:s3",
            url,
        ]
        if put:
            command.extend(["--header", "If-None-Match: *", "--upload-file", str(put)])
        return subprocess.check_output(command, input=config.encode())

    body = transfer(src)
    assert hashlib.sha256(body).hexdigest() == digest
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / digest
        path.write_bytes(body)
        transfer(dst, path)
    assert body == transfer(dst)


def switch_writer(authority, scope, current, target, watermark, witness):
    return db(
        authority,
        "-v",
        f"scope={scope}",
        "-v",
        f"old_generation={current}",
        "-v",
        f"new_generation={target}",
        "-v",
        f"watermark={watermark}",
        "-v",
        f"source_digest={witness}",
        "-f",
        "/tmp/runtime/rotate.sql",
    )


def exercise(args):
    cold_copy(args)
    transaction_copy(args)


def cold_copy(args):
    with tempfile.TemporaryDirectory() as home:
        a, b = Path(home) / "a", Path(home) / "b"
        a.mkdir()
        b.mkdir()
        with (
            infrastructure(a) as (old, source),
            infrastructure(b) as (new, replica),
            Pool(a, source, args) as pool,
        ):
            for name in (old, new):
                subprocess.run(
                    ["docker", "cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime"],
                    check=True,
                )
            pool.start("control")
            old_url = pool.url
            pool.start("runtime")
            params = {
                "input": {"title": "cold-cutover"},
                "request_key": uuid.uuid4().hex,
            }
            receipt = pool.rpc("submit", **params)
            rid = receipt["request_id"]
            pool.wait(rid, "completed")
            archive = pool.archive(rid)
            before = time.monotonic()
            db(old, "-c", "UPDATE runtime_authority SET enabled=false")
            scope, marker = db(
                old, "-c", "SELECT scope,cursor FROM runtime_authority"
            ).split("|")
            proof = db(old, "-v", f"scope={scope}", "-f", "/tmp/runtime/witness.sql")
            assert len(proof) == 64
            digest = db(
                old,
                "-c",
                "SELECT body->>'sha256' FROM runtime_record WHERE kind='archive'",
            )
            assert len(digest) == 64
            copy_archive(source, replica, scope, digest)
            snapshot = subprocess.check_output(
                [
                    "docker",
                    "exec",
                    old,
                    "pg_dump",
                    "-U",
                    "postgres",
                    "--clean",
                    "--if-exists",
                    "--no-owner",
                    "postgres",
                ]
            )
            generation = uuid.uuid4().hex
            previous = pool.cfg["generation"]

            db(new, data=snapshot)
            db(new, "-c", "DELETE FROM runtime_record WHERE kind='submission'")
            assert db(new, "-c", "SELECT cursor FROM runtime_authority") == marker
            assert not switch_writer(new, scope, previous, generation, marker, proof)
            assert db(new, "-c", "SELECT enabled FROM runtime_authority") == "f"
            db(new, data=snapshot)
            assert (
                switch_writer(new, scope, previous, generation, marker, proof)
                == generation
            )
            try:
                post(
                    old_url,
                    pool.tokens["requester"],
                    "/rpc",
                    {"method": "service.submit", "params": dict(pool.scope, **params)},
                )
            except AssertionError as exc:
                assert "authority_closed" in str(exc), exc
            else:
                raise AssertionError("old writer still enabled")
            pool.cfg.update(replica, generation=generation)
            pool.start("control")
            pool.start("runtime")
            assert pool.rpc("submit", **params) == receipt
            assert pool.archive(rid) == archive
            next_id = pool.rpc(
                "submit", input={"title": "after"}, request_key=uuid.uuid4().hex
            )["request_id"]
            pool.wait(next_id, "completed")
            elapsed = time.monotonic() - before
            next_archive = pool.archive(next_id)
            db(new, "-c", "UPDATE runtime_authority SET enabled=false")
            after = db(new, "-c", "SELECT cursor FROM runtime_authority")
            second = db(new, "-v", f"scope={scope}", "-f", "/tmp/runtime/witness.sql")
            assert not switch_writer(new, scope, generation, previous, after, second)
            # Fail back only after copying the intervening history and objects.
            second_digest = db(
                new,
                "-c",
                f"SELECT body->>'sha256' FROM runtime_record WHERE kind='archive' AND key='{next_id}'",
            )
            copy_archive(replica, source, scope, second_digest)
            newer = subprocess.check_output(
                [
                    "docker",
                    "exec",
                    new,
                    "pg_dump",
                    "-U",
                    "postgres",
                    "--clean",
                    "--if-exists",
                    "--no-owner",
                    "postgres",
                ]
            )
            db(old, "-1", "-f", "-", data=newer)
            final = uuid.uuid4().hex
            assert switch_writer(old, scope, generation, final, after, second) == final
            pool.cfg.update(source, generation=final)
            pool.start("control")
            pool.start("runtime")
            assert pool.archive(next_id) == next_archive
            assert pool.archive(rid) == archive
            assert pool.rpc("submit", **params) == receipt
            third = pool.rpc(
                "submit", input={"title": "failback"}, request_key=uuid.uuid4().hex
            )
            pool.wait(third["request_id"], "completed")
            result = {
                "request_id": rid,
                "next_request": next_id,
                "old_fenced": True,
                "failback": True,
                "reused_generation_rejected": True,
                "missing_submission_blocked": True,
                "same_receipt": True,
                "archive_sha256": digest,
                "seconds": elapsed,
            }
            print(result)
            (pool.out / "cutover.json").write_text(json.dumps(result, indent=2))


def transaction_copy(args):
    from runtime_transactions import balances, target, verify_reversed
    from runtime_transactions_http import Scene, uid

    with tempfile.TemporaryDirectory() as home:
        a, b = Path(home) / "primary", Path(home) / "replacement"
        a.mkdir()
        b.mkdir()
        ledger = Path(home) / "external.sqlite"
        with (
            infrastructure(a) as (old, source),
            infrastructure(b) as (new, replica),
            Pool(a, source, args) as pool,
        ):
            for name in (old, new):
                subprocess.run(
                    ["docker", "cp", str(ROOT / "sql/runtime"), f"{name}:/tmp/runtime"],
                    check=True,
                )
            pool.cfg["transaction_only"] = True
            pool.start("control")
            scene = Scene(pool.url, pool.cfg)
            scene.new()
            scene.claim()
            order = {"order": scene.prefix}
            debit, refund = uid(), uid()
            assert (
                target(ledger, uid(), dict(order, action="reserve"))["status"]
                == "applied"
            )
            assert (
                target(ledger, uid(), dict(order, action="approve", amount=10000))[
                    "status"
                ]
                == "applied"
            )
            spec = scene.specification(debit, "charge")
            scene.approve("worker", spec)
            command = scene.send("worker", debit)
            target(ledger, debit, command["payload"], "committed")
            assert (
                scene.command("observer", "assessment")["actions"][0]["state"]
                == "reconcile"
            )
            # Stop all old writers. The independent target knows more than the local log.
            db(old, "-c", "UPDATE runtime_authority SET enabled=false")
            scope, marker = db(
                old, "-c", "SELECT scope,cursor FROM runtime_authority"
            ).split("|")
            proof = db(old, "-v", f"scope={scope}", "-f", "/tmp/runtime/witness.sql")
            assert len(proof) == 64 and target(ledger, debit)["status"] == "applied"
            old_generation = pool.cfg["generation"]
            generation = uid()
            snapshot = subprocess.check_output(
                [
                    "docker",
                    "exec",
                    old,
                    "pg_dump",
                    "-U",
                    "postgres",
                    "--clean",
                    "--if-exists",
                    "--no-owner",
                    "postgres",
                ]
            )
            db(new, data=snapshot)
            db(
                new,
                "-c",
                "DELETE FROM runtime_record WHERE kind='meta' AND key='transactions'",
            )
            assert not switch_writer(
                new, scope, old_generation, generation, marker, proof
            )
            db(new, data=snapshot)
            assert (
                switch_writer(new, scope, old_generation, generation, marker, proof)
                == generation
            )
            pool.cfg.update(replica, generation=generation)
            pool.start("control")
            scene.url = pool.url
            scene.command("worker", "permit", key=debit, expected_error="stale_lease")
            scene.claim()
            scene.command(
                "worker", "permit", key=debit, expected_error="needs_reconciliation"
            )
            scene.command("requester", "cancel")
            scene.claim("compensator")
            scene.observe(ledger, debit)
            scene.approve(
                "compensator", scene.specification(refund, "refund", reverse=debit)
            )
            command = scene.send("compensator", refund)
            target(ledger, refund, command["payload"], "committed")
            scene.observe(ledger, refund)
            assert (
                target(ledger, uid(), dict(order, action="release"))["status"]
                == "applied"
            )
            scene.post("compensator", {"op": "finish", "status": "cancelled"})
            previous = scene.id
            scene.new()
            scene.claim()
            scene.command(
                "worker", "plan", spec=spec, expected_error="idempotency_conflict"
            )
            net = balances(ledger)
            verify_reversed(net)
            assert net["arrivals"] == net["effects"] == 5
            result = {
                "request": previous,
                "target": net,
                "missing_ledger_blocked": True,
                "stale_lease_fenced": True,
                "duplicate_debit_rejected": True,
            }
            print(result)
            (pool.out / "cutover-transactions.json").write_text(
                json.dumps(result, indent=2)
            )
