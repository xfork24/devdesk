"""Crash and delayed-actor schedules for an actual signed service."""

import json
import time

from domain_runtime import until
from runtime_pool import stop
from runtime_saga_scenes import refunds, resolve
from runtime_transactions_http import uid


def matrix(pool, gate, order, adapter, db, fault, recovery_only=False):
    out = {}

    def arm(stage):
        for p in pool.adapters:
            (p.home / stage).touch()

    def trapped(stage):
        return until(
            lambda: next(
                (p for p in pool.adapters if (p.home / f"{stage}.ready").exists()), None
            )
        )

    def release(stage):
        for p in pool.adapters:
            (p.home / stage).unlink(missing_ok=True)
            (p.home / f"{stage}.ready").unlink(missing_ok=True)

    def kill(p):
        p.kill()
        p.wait(timeout=10)
        pool.adapters.remove(p)
        pool.adapters.append(adapter(pool))

    def cancel(o):
        args = {"request_id": o.actor.id, "command_id": uid()}
        assert pool.rpc("cancel", **args) == pool.rpc("cancel", **args)

    def audit(o, key):
        return o.actor.command("observer", "audit", key=key)["audit"]

    def hits(key):
        return db(
            pool,
            "bank",
            "select op,attempt from arrival where key=? order by rowid",
            key,
        )

    def extend(o, key):
        def grant():
            state = audit(o, key)
            args = {
                "key": key,
                "revision": state["revision"],
                "limit": state["probes"] + 5,
                "until": o.data["deadline"],
                "reason": "target-restored",
            }
            try:
                return o.actor.command("admin", "extend_probes", **args)
            except AssertionError as error:
                # Another question went out in between, or it already brought the answer.
                if not any(
                    code in str(error) for code in ("revision_conflict", "blocked")
                ):
                    raise
                return not audit(o, key)["requires_reconciliation"]

        until(grant)

    def settle(o):
        for action in ("refund", "refund", "release"):
            o.approve(action)
        return o.result("cancelled")

    if not recovery_only:
        # The marker appears while the worker is saving its intent. Disconnect
        # without forwarding this write. A new worker recovers the old request.
        pool.reset()
        gate.arm("transaction.required", before=True)
        unfinished = order(pool, True)
        gate.landed()
        stop(pool.peers[1])
        pool.peers[1] = pool.start("runtime")
        key = unfinished.approve("adjust")
        out["intent_rollback"] = unfinished.result("failed")
        assert out["intent_rollback"]["arrivals"][key] == [("execute", 1)]
        assert db(pool, "stock", "select qty from slots order by item") == [
            (10,),
            (10,),
        ]
        assert gate.rolled_back == ["transaction.required"]
        print("intent rollback recovered", flush=True)

        # Four independent cuts after the PostgreSQL writer committed. A lost
        # dispatch must cause a strong query, then a new attempt on the same key.
        pool.reset()
        gate.arm("transaction.required")
        one = order(pool)
        gate.landed()
        one.approve("reserve")
        one.wait()
        gate.arm("saga.dispatched")
        bank = one.approve("charge")
        gate.landed()
        one.wait()
        assert hits(bank) == [("query", 1), ("execute", 2)], hits(bank)
        gate.arm("saga.observed")
        one.approve("record")
        gate.landed()
        one.approve("confirm")
        out["commit_unknown"] = one.result("completed")
        out["commit_unknown"]["charge"] = hits(bank)
        print("commit barriers", gate.seen, flush=True)

        # Stop after issue, before consumption. Revocation commits first, its
        # acknowledgement is lost. Re-read on another Control and wake old actor.
        pool.reset()
        two = order(pool)
        two.approve("reserve")
        approval = two.wait()
        arm("permit")
        bank = two.approve("charge")
        trapped("permit")
        args = {
            "cmd_id": uid(),
            "key": bank,
            "digest": approval["digest"],
            "until": two.data["deadline"],
        }
        gate.arm("transaction.changed")
        two.actor.command("approver", "revoke", **args, expected_error="commit_unknown")
        gate.landed()
        pool.peers.append(pool.start("control"))
        two.actor.url = pool.url
        assert two.actor.command("approver", "revoke", **args)["replay"]
        release("permit")
        cancel(two)
        two.approve("release")
        out["revoke"] = two.result("cancelled")
        assert not hits(bank)
        out["postgres_ack_lost"] = gate.seen
        print("revoke committed before egress", flush=True)

        # A withdrawn approval fences the already consumed dispatch too.
        # No cancellation or replacement query is needed to stop the old actor.
        pool.reset()
        revoked = order(pool)
        revoked.approve("reserve")
        decision = revoked.wait()
        arm("dispatch")
        key = revoked.approve("charge")
        trapped("dispatch")
        revoked.actor.command(
            "approver",
            "revoke",
            key=key,
            digest=decision["digest"],
            until=revoked.data["deadline"],
            cmd_id=uid(),
        )
        release("dispatch")
        assert revoked.wait()["op"] == "approve"
        assert hits(key) == [("query", 1)], hits(key)
        cancel(revoked)
        revoked.approve("release")
        out["revoked_after_dispatch"] = revoked.result("cancelled")
        print("revoked after consumption, query only", flush=True)

        # Every consumed permit is uncertain. The target fences a first arrival
        # delayed past its query. Cancellation blocks any new forward attempt.
        for stage in ["dispatch", "receipt"]:
            for late in [False, True]:
                pool.reset()
                sample = order(pool)
                sample.approve("reserve")
                step = sample.wait()
                arm(stage)
                bank = sample.approve("charge")
                old = trapped(stage)
                for peer in pool.adapters:
                    if peer != old:
                        (peer.home / stage).unlink(missing_ok=True)
                cancel(sample)
                if not late:
                    kill(old)
                step = sample.wait()
                assert step["direction"] == "reverse", step
                release(stage)
                if stage == "dispatch":
                    sample.approve("release")
                    report = sample.result("cancelled")
                    assert not any(k == "charge" for k, v in report["postings"])
                else:
                    report = settle(sample)
                    assert report["postings"].count(("charge", 10000)) == 1
                report["wire"] = hits(bank)
                if stage == "dispatch":
                    assert report["wire"] == [("query", 1)], report
                out[f"{stage}-{'late' if late else 'killed'}"] = report
                print("adapter barrier", stage, late, flush=True)

        # Permit expires before it can be consumed. A command without the
        # original lease cannot use the old approval or make a new grant.
        pool.reset()
        three = order(pool)
        three.approve("reserve")
        grant = three.wait()
        arm("permit")
        bank = grant["key"]
        three.actor.command(
            "approver",
            "approve",
            key=bank,
            digest=grant["digest"],
            until=int(time.time() * 1000) + 750,
        )
        old = trapped("permit")
        kill(old)
        release("permit")
        fresh = three.wait()
        assert fresh["op"] == "approve" and fresh["attempt"] == 1 and not hits(bank)
        cancel(three)
        three.approve("release")
        out["unused_permit"] = three.result("cancelled")

        # Unclosable absence never becomes proof of failure. The operator's
        # longer query budget changes nothing else. No new charge is allowed.
        pool.reset()
        pending = order(pool)
        pending.approve("reserve")
        f = fault(pool, "charge", processing=True, no_close=True)
        bank = pending.approve("charge")
        blocked = pending.wait(escalated=True)
        assert blocked["reason"] == "outcome_unconfirmed", blocked
        # Nobody can write off an outcome the target has not proven.
        assert pending.snapshot()["status"] == "blocked"
        resolve(
            pending,
            "accept_residual",
            expected="not_blocked",
            items=[{"key": bank, "units": 10000}],
            responsible="lin",
        )
        cancel(pending)
        f.unlink()
        # Asking goes on by itself. An administrator only makes it quicker.
        extend(pending, bank)
        pending.approve("release")
        out["unknown"] = pending.result("cancelled")
        assert sum(op == "execute" for op, n in hits(bank)) == 1
        print("manual reconciliation verified", flush=True)

    pool.reset()
    expired = order(pool)
    expired.approve("reserve")
    expired.wait()
    f = fault(pool, "charge", withhold_body=True)
    bank = expired.approve("charge")
    stalled = expired.wait(escalated=True)
    assert stalled["reason"] == "result_missing", stalled
    check = audit(expired, bank)
    assert not check["result_ready"] and check["confirmed"] == 10000
    proof = json.loads((pool.root / "bank" / (bank + ".json")).read_text())
    submission = {"op": "submit_evidence", "envelope": proof}
    expired.actor.post("requester", submission, "denied")
    expired.actor.post(
        "observer",
        dict(submission, envelope=dict(proof, signature="AAAA")),
        "invalid_signature",
    )
    assert expired.actor.post("observer", submission)["replay"]
    deadline = db(
        pool, "stock", "select until_ms from holds where subject=?", expired.order
    )[0][0]
    time.sleep(max(0, deadline / 1000 - time.time() + 0.1))
    f.unlink()
    for name in ("refund", "refund", "release"):
        expired.approve(name)
    out["expired_paid"] = expired.result("failed")
    assert not any(
        op in {"record", "confirm"} for op, n in out["expired_paid"]["postings"]
    )
    print("expiry and missing target body verified", flush=True)

    # The authority acknowledges a partial amount before it can certify the
    # rest is sealed. Neither the operator nor another adapter may re-use it.
    pool.reset()
    partial = order(pool)
    for action in ["reserve", "charge"]:
        partial.approve(action)
    grant = partial.wait()
    packages = pool.cfg["packages"]
    for p in pool.peers + pool.adapters:
        stop(p)
    pool.cfg.update(recovery_only=True, packages={})
    pool.peers = [pool.start("control")]
    partial.actor.url = pool.url
    pool.adapters = [adapter(pool), adapter(pool)]
    partial.actor.command(
        "approver",
        "approve",
        key=grant["key"],
        digest=grant["digest"],
        until=partial.data["deadline"],
        expected_error="recovery_only",
    )
    cancel(partial)
    partial.approve("refund")
    partial.wait()
    arm("receipt")
    f = fault(pool, "refund", partial=2000, unsealed=True)
    partial.approve("refund")
    old = trapped("receipt")
    kill(old)
    release("receipt")
    blocked = partial.wait(escalated=True)
    assert blocked["reason"] == "outcome_unconfirmed", blocked
    assert blocked["pending_units"] == 6000, blocked
    bank = partial.approvals["charge"][0]
    assert audit(partial, bank)["remaining"] == 0
    assert db(
        pool,
        "bank",
        "select sum(units) from postings where action='refund' and subject=?",
        partial.order,
    ) == [(6000,)]
    f.unlink()
    partial.approve("refund")
    partial.approve("release")
    out["partial_unsealed"] = partial.result("cancelled")
    assert [v for k, v in out["partial_unsealed"]["postings"] if k == "refund"] == [
        4000,
        2000,
        4000,
    ]
    out["partial_unsealed"]["recovery_only"] = True
    pool.cfg.update(recovery_only=False, packages=packages)
    print("partial unsealed and replacement compensator verified", flush=True)

    # The stock authority has consumed the same share a refund would need.
    # The only valid next operation is to undo fulfillment, then void the
    # sale, then refund the charge. A duplicate success cannot re-open work.
    pool.reset()
    shipping = order(pool)
    for action in ["reserve", "charge", "record"]:
        shipping.approve(action)
    shipping.wait()
    arm("receipt")
    shipping.approve("confirm")
    old = trapped("receipt")
    for peer in pool.adapters:
        if peer != old:
            (peer.home / "receipt").unlink(missing_ok=True)
    cancel(shipping)
    assert audit(shipping, shipping.approvals["charge"][0])["remaining"] == 0
    shipping.wait()
    release("receipt")
    shipping.approve("return")
    shipping.approve("void")
    out["delivery_returned"] = settle(shipping)
    assert db(
        pool, "sales", "select state from orders where subject=?", shipping.order
    ) == [("void",)]
    assert db(
        pool, "stock", "select state from holds where subject=?", shipping.order
    ) == [("released",)]
    print("return before refund verified", flush=True)

    # Use a second signed callback to test the shared posting guard. This is
    # an authority-side fault: a valid signature names another order's receipt.
    pool.reset()
    origin = order(pool)
    origin.approve("reserve")
    first = origin.approve("charge")
    origin.approve("record")
    origin.approve("confirm")
    out["original"] = origin.result("completed")
    archived = pool.archive(origin.actor.id)
    duplicate = json.loads((pool.root / "bank" / (first + ".json")).read_text())
    assert origin.actor.post(
        "observer", {"op": "submit_evidence", "envelope": duplicate}
    )["replay"]
    prior = db(pool, "bank", "select receipt from postings where key=?", first)[0][0]
    primary_url = pool.url
    primary_peer = pool.peers.pop(0)
    pool.reset()
    pool.peers.append(primary_peer)
    other = order(pool)
    other.approve("reserve")
    other.wait()
    f = fault(pool, "charge", conflict=prior)
    other_key = other.approve("charge")
    blocked = other.wait()
    f.unlink()
    assert blocked["reason"] == "disputed_evidence", blocked
    assert audit(other, other_key)["stage"] == "conflict"
    assert not db(pool, "sales", "select 1 from orders where subject=?", other.order)
    out["shared_posting_dispute"] = {
        "blocked": blocked,
        "wire": hits(other_key),
        "status": other.snapshot()["status"],
        "receipt": prior,
        "original": origin.actor.id,
        "request": other.actor.id,
    }
    pool.url = primary_url
    assert pool.archive(origin.actor.id) == archived
    print("signed cross-order conflict and immutable archive verified", flush=True)
    # Fees and outside-channel refunds use the authority's same balance.
    # No target-side negative may be turned into "rolled back" by an operator.
    until_ms = db(
        pool, "stock", "select until_ms from holds where subject=?", other.order
    )[0][0]
    time.sleep(max(0, until_ms / 1000 - time.time() + 0.1))
    pool.reset()
    adjustment = order(pool)
    adjustment.approve("reserve")
    payment = adjustment.approve("charge")
    adjustment.wait()
    db(
        pool,
        "bank",
        "update account set fee=100,manual_refunds=500 where key=?",
        payment,
    )
    cancel(adjustment)
    adjustment.approve("refund")
    second = adjustment.approve("refund")
    blocked = adjustment.wait()
    assert blocked["reason"] == "undo_refused", blocked
    assert audit(adjustment, second)["stage"] == "closed"
    assert db(
        pool,
        "bank",
        "select sum(units) from postings where subject=? and action='refund'",
        adjustment.order,
    ) == [(4000,)]
    assert adjustment.snapshot()["status"] == "cancelling"
    resolve(adjustment, "replace_undo", key=payment, units=5400)
    adjustment.approve("refund")
    adjustment.wait()
    resolve(
        adjustment,
        "accept_residual",
        items=[{"key": payment, "units": 600}],
        responsible="lin",
    )
    adjustment.approve("release")
    end = adjustment.wait()
    assert end["error"]["code"] == "closed_with_residual", end
    out["external_balance"] = {
        "fee": 100,
        "manual": 500,
        "refunds": refunds(adjustment),
        "settlement": adjustment.snapshot()["settlement"],
        "wire": hits(second),
        "request": adjustment.actor.id,
    }
    assert [units for units, _ in refunds(adjustment)] == [4000, 5400]
    print("manual channel, fee and residual verified", flush=True)
    return out
