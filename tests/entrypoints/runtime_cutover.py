"""Cold handover between two isolated PostgreSQL/MinIO installations."""

import hashlib
import json
import subprocess
import tempfile
import time
import uuid
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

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


def copy_archive(src, dst, scope, digest, authority):
    physical = db(
        authority,
        "-c",
        f"SELECT body->>'physical' FROM runtime_record WHERE scope='{scope}' AND kind='object' AND key='{digest}' AND body->>'state'='pinned'",
    )
    assert len(physical) == 64

    def transfer(settings, put=None):
        config = f'user = "{settings["access"]}:{settings["secret"]}"'
        url = f"{settings['bucket']}/{scope}/{physical}"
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


def feed(pool, cursor):
    url = pool.url + "/service/feed?" + urlencode(dict(pool.scope, cursor=cursor))
    req = Request(url, headers={"Authorization": "Bearer " + pool.tokens["requester"]})
    with urlopen(req, timeout=5) as response:
        return json.load(response)


def reject_cursor(pool, previous):
    try:
        feed(pool, previous)
    except HTTPError as exc:
        assert b"resync_required" in exc.read()
    else:
        raise AssertionError("stale feed cursor accepted")
    current = feed(pool, 0)
    assert current["next_cursor"] > previous
    assert feed(pool, current["next_cursor"])["items"]
    return current["next_cursor"]


def dump(name):
    """Replaces everything where it is restored. Partitions cannot be dropped one by one, as
    `--clean` would do it."""
    empty = b"DROP SCHEMA public CASCADE;\nCREATE SCHEMA public;\n"
    return empty + subprocess.check_output(
        [
            "docker",
            "exec",
            name,
            "pg_dump",
            "-U",
            "postgres",
            "--no-owner",
            "postgres",
        ]
    )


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
            initial_cursor = feed(pool, 0)["next_cursor"]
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
            copy_archive(source, replica, scope, digest, old)
            snapshot = dump(old)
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
            recovered_cursor = reject_cursor(pool, initial_cursor)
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
            copy_archive(replica, source, scope, second_digest, new)
            newer = dump(new)
            db(old, "-1", "-f", "-", data=newer)
            final = uuid.uuid4().hex
            assert switch_writer(old, scope, generation, final, after, second) == final
            pool.cfg.update(source, generation=final)
            pool.start("control")
            pool.start("runtime")
            reject_cursor(pool, recovered_cursor)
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
                "stale_feed_resynced": True,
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
            isolated_token = uid()
            pool.cfg["tokens"][isolated_token] = {
                "principal": "withdrawn_reviewer",
                "role": "approver",
            }
            pool.start("control")
            old_url = pool.url
            base = dump(old)
            queued = Scene(pool.url, pool.cfg)
            queued.new()
            withdrawn = Scene(pool.url, pool.cfg)
            withdrawn.tokens["approver"] = isolated_token
            withdrawn.new()
            withdrawn.claim()
            revoked = uid()
            withdrawn.approve("worker", withdrawn.specification(revoked, "charge"))
            unused = withdrawn.command("worker", "permit", key=revoked)["attempt"]
            scene = Scene(pool.url, pool.cfg)
            scene.tokens["approver"] = pool.tokens["approver"]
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
            scene.post(
                "admin",
                {
                    "method": "service.access.revoke",
                    "params": dict(
                        pool.scope,
                        principal="withdrawn_reviewer",
                        role="approver",
                        expected_epoch=1,
                        command_id=uid(),
                    ),
                },
                rpc=True,
            )
            withdrawn.command(
                "worker",
                "dispatch",
                key=revoked,
                attempt=unused,
                expected_error="approval_revoked",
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
            snapshot = dump(old)
            # A backup made before the additional facts cannot be activated.
            db(new, data=base)
            db(new, "-c", "UPDATE runtime_authority SET enabled=false")
            assert not switch_writer(
                new, scope, old_generation, generation, marker, proof
            )
            db(new, data=snapshot)
            db(new, "-c", "DELETE FROM runtime_record WHERE kind='access'")
            assert not switch_writer(
                new, scope, old_generation, generation, marker, proof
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
            withdrawn.command(
                "worker",
                "dispatch",
                key=revoked,
                attempt=unused,
                expected_error="authority_closed",
            )
            withdrawn.url = pool.url
            withdrawn.claim()
            withdrawn.command(
                "worker", "permit", key=revoked, expected_error="approval_revoked"
            )
            # The unrelated accepted request was never sent, and may still complete.
            queued.url = pool.url
            queued.claim()
            queued.post("worker", {"op": "finish", "status": "completed"})
            scene.url = pool.url
            scene.command("worker", "permit", key=debit, expected_error="stale_lease")
            scene.claim()
            scene.command(
                "worker", "permit", key=debit, expected_error="needs_reconciliation"
            )
            scene.command("requester", "cancel")
            scene.claim("compensator")
            scene.observe(ledger, debit)
            # The replacement principal has a new token and epoch, old tokens stay denied.
            new_token = uid()
            pool.cfg["tokens"][new_token] = {
                "principal": "withdrawn_reviewer",
                "role": "approver",
                "auth_epoch": 2,
            }
            pool.start("control")
            scene.url = pool.url
            scene.tokens["approver"] = new_token
            scene.approve(
                "compensator", scene.specification(refund, "refund", reverse=debit)
            )
            command = scene.send("compensator", refund)
            target(ledger, refund, command["payload"], "committed")
            # The refund is in flight during switchback. No observation can
            # enter through a retired authority, even if the target is reachable.
            # A different request key cannot acquire the same business key
            # while the original refund obligation remains outstanding.
            rival = Scene(pool.url, pool.cfg)
            rival.new()
            rival.claim()
            rival.command(
                "worker", "plan", spec=spec, expected_error="idempotency_conflict"
            )
            scene.url = old_url
            delayed = {
                "digest": scene.approved[refund],
                "receipt": target(ledger, refund)["key"],
                "units": 10000,
                "attempt": 1,
                "verdict": "applied",
                "closed": True,
            }
            scene.command(
                "observer",
                "observe",
                key=refund,
                evidence=delayed,
                expected_error="authority_closed",
            )
            db(new, "-c", "UPDATE runtime_authority SET enabled=false")
            after = db(new, "-c", "SELECT cursor FROM runtime_authority")
            second = db(new, "-v", f"scope={scope}", "-f", "/tmp/runtime/witness.sql")
            final = uid()
            assert not switch_writer(old, scope, old_generation, final, after, second)
            # What the replacement archived goes back with its history.
            archived = "SELECT body->>'sha256' FROM runtime_record WHERE kind='archive'"
            for digest in db(new, "-c", archived).split():
                copy_archive(replica, source, scope, digest, new)
            db(old, "-1", "-f", "-", data=dump(new))
            assert switch_writer(old, scope, generation, final, after, second) == final
            scene.command("observer", "assessment", expected_error="authority_closed")
            pool.cfg.update(source, generation=final)
            pool.start("control")
            scene.url = pool.url
            scene.claim("compensator")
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
                "missing_revocation_blocked": True,
                "queued_recovered": True,
                "refund_after_failback": True,
                "duplicate_debit_rejected": True,
            }
            print(result)
            (pool.out / "cutover-transactions.json").write_text(
                json.dumps(result, indent=2)
            )
