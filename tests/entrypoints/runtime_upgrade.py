"""Adjacent binary and storage upgrade using an independently built baseline."""

import copy
import hashlib
import json
import os
import subprocess
import time
from pathlib import Path

from domain_runtime import until
from runtime_pool import post, stop
from runtime_release import _sign
from runtime_transactions import balances, target, verify_reversed
from runtime_transactions_http import Scene, uid


def _refused(reason, call):
    try:
        call()
    except AssertionError as error:
        assert reason in str(error), error
    else:
        raise AssertionError("expected refusal " + reason)


def _begin_transfer(pool, base):
    """Legacy ledger: target commit, lost debit response, stop first control."""
    tx = copy.copy(pool)
    tx.cfg = dict(
        pool.cfg, namespace=uid(), transaction_only=True, managed_release=False
    )
    tx.fresh = True
    tx.host = base
    control = tx.start("control")
    scene = Scene(tx.url, tx.cfg)
    scene.new()
    scene.claim()
    db = pool.root / "upgrade-target.db"
    for action in ["reserve", "approve"]:
        payload = {"order": scene.prefix, "action": action}
        if action == "approve":
            payload["amount"] = 10000
        assert target(db, uid(), payload)["status"] == "applied"
    debit, refund = uid(), uid()
    scene.approve("worker", scene.specification(debit, "charge"))
    lost = scene.send("worker", debit)
    target(db, debit, lost["payload"], "committed")
    tx.host = pool.host
    tx.migrate()
    second = tx.start("control")
    control.kill()
    control.wait(timeout=10)
    scene.url = tx.url
    scene.command("requester", "cancel")
    scene.claim("compensator")
    scene.post(
        "compensator", {"op": "finish", "status": "cancelled"}, "needs_reconciliation"
    )
    scene.observe(db, debit)
    scene.approve("compensator", scene.specification(refund, "refund", reverse=debit))
    undo = scene.send("compensator", refund)
    target(db, refund, undo["payload"], "committed")
    second.kill()
    second.wait(timeout=10)
    tx.start("control")
    scene.url = tx.url
    # The old payment cannot be reacquired, even with a new submission key
    # while the refund is still unresolved.
    contender = Scene(tx.url, tx.cfg)
    contender.new()
    contender.claim()
    contender.command(
        "worker",
        "plan",
        spec=scene.specification(debit, "charge"),
        expected_error="idempotency_conflict",
    )
    contender.command("requester", "cancel")
    contender.claim("compensator")
    contender.post("compensator", {"op": "finish", "status": "cancelled"})

    def settle():
        scene.observe(db, refund)
        deadline = time.monotonic() + 40
        while True:
            try:
                scene.claim("compensator")
                break
            except AssertionError as error:
                assert (
                    "lease_unavailable" in str(error) and time.monotonic() < deadline
                ), error
                time.sleep(0.5)
        scene.post("compensator", {"op": "finish", "status": "cancelled"})
        assert (
            target(db, uid(), {"action": "release", "order": scene.prefix})["status"]
            == "applied"
        )
        ledger = balances(db)
        verify_reversed(ledger)
        assert ledger["arrivals"] == ledger["effects"] == 5
        return ledger

    return settle


def _digest(path):
    with path.open("rb") as binary:
        return hashlib.file_digest(binary, "sha256").hexdigest()


def upgrade(pool, name):
    if not os.getenv("DEVDESK_BASE_HOST"):
        raise SystemExit(
            "U requires DEVDESK_BASE_HOST (previous release). See RUNBOOK.md."
        )
    old = Path(os.environ["DEVDESK_BASE_HOST"]).resolve()
    current = pool.host
    original, build = map(_digest, (old, current))
    assert original != build, "use distinct builds"
    pool.cfg.update(
        managed_release=True,
        protocol=1,
        release_routing="/title",
        release_builds={"2": [build]},
        release_approvers={
            action: ["admin"]
            for action in [
                "promote",
                "rollback",
                "migrate",
                "raise_minimum",
                "contract_storage",
            ]
        },
    )
    _sign(pool)

    def sql(query):
        return subprocess.check_output(
            [
                "docker",
                "exec",
                "-i",
                name,
                "psql",
                "-U",
                "postgres",
                "-Atq",
                "-v",
                "ON_ERROR_STOP=1",
            ],
            input=query,
            text=True,
        ).strip()

    indexes = "select count(*) from pg_indexes where indexname in ('runtime_missing_wake','runtime_running','runtime_active')"

    def manage(op, **kw):
        return post(pool.url, pool.tokens["admin"], "/release", dict(op=op, **kw))

    def stage(protocol, **kw):
        return manage(
            "stage",
            manifest=dict(
                pool.scope,
                environment=pool.cfg["namespace"],
                organization=pool.cfg["tenant"],
                protocol=protocol,
                package_digest=pool.cfg["digest"],
                **kw,
            ),
        )["release_id"]

    def submit(title, mode="none"):
        return pool.rpc(
            "submit", input={"title": title}, interaction_mode=mode, request_key=uid()
        )

    def decision(op, digest, revision, **kw):
        return manage(
            op,
            release_id=digest,
            expected_revision=revision,
            approval=f"U-{revision}",
            **kw,
        )

    # Schema 6 split the release registry. Exercise a real queued request
    # across that boundary with the old writers stopped before migration.
    offline = None
    if legacy := os.getenv("DEVDESK_LEGACY_HOST"):
        early_host = Path(legacy).resolve()
        prior = _digest(early_host)
        assert prior not in (original, build), "use a separate pre-split build"
        pool.host = early_host
        early = pool.start("control")
        worker = pool.start("runtime")
        first = stage(1)
        until(lambda: manage("status")["ready"][first])
        decision("promote", first, 0)
        stop(worker)
        queued = submit("before registry split")
        assert pool.rpc("get", request_id=queued["request_id"])["status"] == "queued"
        stop(early)
        assert sql(indexes) == "0"
        pool.migrate(host=current)
        assert sql(indexes) == "3"
        pool.host = current
        control = pool.start("control")
        worker = pool.start("runtime")
        settled = pool.wait(queued["request_id"], "completed")
        assert settled["release_id"] == first
        offline = {
            "binary": prior,
            "release": first,
            "request_id": queued["request_id"],
            "status": settled["status"],
        }
        stop(worker)
        stop(control)
        pool.cfg["namespace"] = uid()
        pool.fresh = True

    else:
        # Begin at the actual previous release's schema, without requiring
        # any development-era database or assuming an index count.
        pool.migrate(host=old)

    # Adjacent binaries run together on a compatible schema.
    pool.host = old
    legacy = pool.start("control")
    v1_url = pool.url
    runtime = pool.start("runtime")
    pool.host = current
    pool.migrate()
    pool.start("control")
    baseline = stage(1)
    target_id = stage(2)
    v1_node = until(lambda: manage("status")["ready"][baseline])[0]
    assert manage("status")["nodes"][v1_node]["build_digest"] == original
    decision("promote", baseline, 0)
    # A queued v1 submission must be visible via the new Control.
    legacy_request = post(
        v1_url,
        pool.tokens["requester"],
        "/rpc",
        {
            "method": "service.submit",
            "params": dict(pool.scope, input={"title": "legacy"}, request_key=uid()),
        },
    )["result"]
    assert (
        pool.wait(legacy_request["request_id"], "completed")["release_id"] == baseline
    )
    evidence = submit("preflight", "interactive")
    rid = evidence["request_id"]
    pending = pool.wait(rid, "waiting_interaction")
    _refused("release_unavailable", lambda: decision("promote", target_id, 1))
    _refused("approval_scope_denied", lambda: decision("reject", target_id, 1))
    _refused(
        "storage_not_ready",
        lambda: manage("contract_storage", expected_revision=1, approval=uid()),
    )
    stop(legacy)
    pool.cfg["protocol"] = 2
    pool.start("runtime")
    v2_node = until(lambda: manage("status")["ready"][target_id])[0]
    assert v1_node != v2_node
    assert manage("status")["nodes"][v2_node]["build_digest"] == build
    finish_transfer = _begin_transfer(pool, old)
    decision("promote", target_id, 1, percent=50)
    cohort = [submit("same-business-order") for _ in range(4)]
    assert len({r["release_id"] for r in cohort}) == 1
    for r in cohort:
        pool.wait(r["request_id"], "completed")
    decision("promote", target_id, 2)
    _refused(
        "release_in_use",
        lambda: manage("retire", release_id=baseline, expected_revision=3),
    )
    _refused(
        "node_not_upgraded",
        lambda: manage(
            "raise_minimum", expected_revision=3, approval=uid(), protocol=2
        ),
    )
    manage("drain", node=v1_node, expected_revision=3)
    stop(runtime)
    change = {
        "from": baseline,
        "release_id": target_id,
        "request_id": rid,
        "expected_revision": 3,
        "request_revision": pending["revision"],
        "approval": uid(),
    }
    _refused(
        "request_revision_changed",
        lambda: manage("migrate", **dict(change, request_revision=1)),
    )
    receipt = manage("migrate", **change)
    assert receipt["approved_by"] == "admin"
    # Lose the receipt, change control, then reverse the migration under a separate approval.
    pool.start("control")
    assert manage("migrate", **change) == receipt
    back = manage(
        "migrate",
        **dict(
            change,
            **{"from": target_id, "release_id": baseline},
            expected_revision=4,
            request_revision=receipt["request_revision"],
            approval=uid(),
        ),
    )
    assert back["revision"] == 5
    manage("raise_minimum", protocol=2, expected_revision=5, approval=uid())
    manage("contract_storage", expected_revision=6, approval=uid())
    status = manage("status")
    assert status["storage_protocol"] == status["minimum_protocol"] == 2
    assert "prepared" not in status["nodes"][v2_node]
    assert status["nodes"][v2_node]["packages"][baseline] == pool.cfg["digest"]
    assert status["draining"][v1_node]
    assert status["ready"][target_id] == [v2_node]
    pinned = submit("still-v2", "interactive")
    question = pool.wait(pinned["request_id"], "waiting_interaction")["interaction"]
    moved = submit("new-checkpoint", "interactive")
    assert moved["release_id"] == target_id
    waiting = pool.wait(moved["request_id"], "waiting_interaction")
    decision("rollback", baseline, 7)
    # Leave this new-format checkpoint on its approved destination.
    move = manage(
        "migrate",
        **{"from": target_id, "release_id": baseline},
        request_id=moved["request_id"],
        expected_revision=8,
        request_revision=waiting["revision"],
        approval=uid(),
    )
    assert move["release_id"] == baseline
    moved = dict(moved, release_id=baseline)
    fresh = submit("rollback")
    assert pool.wait(fresh["request_id"], "completed")["release_id"] == baseline
    for entry, q in [
        (evidence, pending["interaction"]),
        (pinned, question),
        (moved, waiting["interaction"]),
    ]:
        pool.rpc(
            "respond",
            "reviewer",
            command_id=uid(),
            request_id=entry["request_id"],
            interaction_id=q["interaction_id"],
            revision=q["revision"],
            answer={},
            action="confirm",
        )
        assert (
            pool.wait(entry["request_id"], "completed")["release_id"]
            == entry["release_id"]
        )
    archive = pool.archive(rid)
    moves = [
        e["release_id"] for e in archive["events"] if e["type"] == "request.migrated"
    ]
    assert moves == [target_id, baseline]
    result = {
        "offline": offline,
        "old_binary": original,
        "new_binary": build,
        "migration": moves,
        "one_way": move["release_id"],
        "indexes_added": 3 if offline else None,
        "ready": status["ready"],
        "target": finish_transfer(),
    }
    (pool.out / "rolling.json").write_text(json.dumps(result, indent=2))
    print(
        "U: adjacent binary, reversible pin migration, storage contraction and in-flight refund passed"
    )
