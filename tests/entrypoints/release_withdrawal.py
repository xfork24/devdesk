"""Withdrawal assertions used only with disposable release_smoke projects."""

import time
from urllib.parse import urlencode
from uuid import uuid4

from trial import Invalid, digest, get_input

WITHDRAW = "workflow.release.withdraw"
RECONCILE = "workflow.release.reconcile"


def denied(client, method, args, detail=None, *, code=None):
    try:
        client.call(method, **args)
    except Invalid as exc:
        if detail:
            assert detail in str(exc), exc.details
        if code:
            assert exc.details["code"] == code, exc.details
        return
    raise AssertionError(f"{method} was allowed")


def withdraw(client, scope, root, name, different_root=None):
    def view():
        return client.call("query.workflow_release", **scope, root=root)

    def find(row):
        return next(d for d in row["decisions"] if d["kind"] == name)

    gate = find(view())
    assert gate["signed"] and gate["withdrawable"] and not gate["withdrawn"]
    args = dict(
        **scope,
        command_id=uuid4().hex,
        root=root,
        confirmation_id=gate["confirmation_id"],
        output=gate["output"],
        reason="Revoking one exact synthetic approval",
    )
    denied(client, WITHDRAW, {**args, "confirmation_id": str(uuid4())}, "签署编号")
    denied(client, WITHDRAW, {**args, "output": str(uuid4())}, "原签署对象")
    if different_root:
        denied(client, WITHDRAW, {**args, "root": different_root}, "原签署对象")
    result = client.call(WITHDRAW, **args)
    assert result["withdrawn"] and result["kind"] == name
    assert result == client.call(WITHDRAW, **args)
    denied(client, WITHDRAW, {**args, "reason": "Changed command"})
    denied(
        client, WITHDRAW, {**args, "command_id": uuid4().hex}, code="decision_withdrawn"
    )
    updated = view()
    state = find(updated)
    assert state["withdrawal"] == result and not state["signed"] and state["withdrawn"]
    assert state["data"] == gate["data"] and state["output"] == gate["output"]
    assert state["confirmation_id"] == gate["confirmation_id"]
    print(
        "PASS exact withdrawal and replay",
        root,
        name,
        state["confirmation_id"],
        flush=True,
    )
    return args, result


def revoke_upstream(client, scope, root, gate, target, approval):
    kind = {"acceptance": "requirements", "release": "acceptance"}[gate]
    withdraw(client, scope, root, kind)
    denied(
        client,
        "workflow.step.confirm",
        {**target, "command_id": uuid4().hex, "payload": approval},
        code="decision_withdrawn",
    )
    view = client.call("query.workflow_release", **scope, root=root)
    later = next(d for d in view["decisions"] if d["kind"] == gate)
    assert later["invalidated"] and not later["signed"] and not view["items"]
    print("PASS", kind, "withdrawal blocked", gate, flush=True)


def duplicate_request(client, scope, root, target, approval):
    approval = {**approval, "accept_result": False}
    client.call(
        "workflow.step.confirm", **target, command_id=uuid4().hex, payload=approval
    )
    # The scheduler can still publish progress after signing. A revision conflict
    # alone does not prove that the duplicate-signature guard actually ran.
    original = None
    for attempt in range(5):
        gates = client.call("query.workflow_release", **scope, root=root)["decisions"]
        gate, = (g for g in gates if g["kind"] == "requirements")
        assert gate["signed"] and gate["status"] in ("waiting_confirmation", "completed"), {
            k: gate.get(k) for k in ("kind", "signed", "status", "accept_result", "invalidated")
        }
        current = client.call(
            "query.domain.workflow",
            project_id=scope["project_id"],
            epoch=scope["domain_epoch"],
            execution_id=root,
        )["record"]
        plan_id = current["data"]["active_plan_revision_id"]
        identity = (plan_id, gate["confirmation_id"], gate["output"])
        if original is None:
            original = identity
        assert identity == original, "The signed decision changed during the probe"
        try:
            client.call(
                "workflow.decision.request",
                **scope,
                target=root,
                expected_revision=current["revision"],
                command_id=uuid4().hex,
                payload={
                    "operation": "workflow.step.confirm",
                    "plan_revision_id": plan_id,
                    "reason": "Verify a new command cannot request an already signed output",
                    "arguments": {
                        **approval,
                        "instance_id": root,
                        "plan_revision_id": plan_id,
                    },
                },
            )
        except Invalid as exc:
            if exc.details.get("code") == "revision_conflict" and attempt < 4:
                time.sleep(0.2)
                continue
            # The Rust driver can accept the signed step between the two reads.
            # A completed step is rejected earlier, by the output eligibility check.
            assert exc.details["code"] == "blocked", exc.details
            if "已有确认" not in str(exc):
                assert "决定必须绑定当前可接纳的原产物" in str(exc), exc.details
                gates = client.call("query.workflow_release", **scope, root=root)["decisions"]
                gate, = (g for g in gates if g["kind"] == "requirements")
                assert gate["signed"] and gate["status"] == "completed", gate["status"]
                assert (gate["confirmation_id"], gate["output"]) == original[1:]
            break
        raise AssertionError("Duplicate approval request was allowed")
    print("PASS duplicate approval request denied", root, gate["status"], flush=True)
    withdraw(client, scope, root, "requirements")


def probe_pilot(client, scope, root, job, other, batch, wait_job):
    target = {"domain_epoch": job["epoch"], "project_id": job["project"]}
    refs = [client.upload(target, m, "input") for m in batch.request["materials"]]
    name, raw = get_input(batch.request["materials"][0])
    pending = client.call(
        "material.begin",
        **target,
        command_id=uuid4().hex,
        purpose="input",
        name=name,
        size=len(raw),
        sha256=digest(raw),
    )
    chunk = "/materials/chunk?" + urlencode(
        {
            **target,
            "upload_id": pending["upload_id"],
            "offset": pending["offset"],
            "sha256": digest(raw),
        }
    )
    entity = {
        "project_id": job["project"],
        "epoch": job["epoch"],
        "entity_id": str(uuid4()),
        "expected_revision": 0,
        "command_id": uuid4().hex,
        "type_ref": job["candidate"]["domain"] + ".batch:1",
        "data": {"materials": refs, "revision": 1, "day": batch.day},
    }
    accepted = client.call("domain.entity.put", **entity)
    args, receipt = withdraw(client, scope, root, "release", different_root=other)
    assert receipt["affected"][0]["state"] == "awaiting_first"
    try:
        client.upload(target, batch.request["materials"][1], "input")
    except Invalid as exc:
        assert exc.details["code"] == "domain_busy", exc.details
    else:
        raise AssertionError("Pilot still admitting new work")
    try:
        client.post(chunk, raw)
    except Invalid as exc:
        assert exc.details["code"] == "trial_transport", exc.details
    else:
        raise AssertionError("Pilot still admitting chunks after withdrawal")
    denied(
        client,
        "material.commit",
        {**target, "upload_id": pending["upload_id"]},
        code="domain_busy",
    )
    denied(
        client,
        "domain.entity.put",
        {**entity, "entity_id": str(uuid4()), "command_id": uuid4().hex},
        code="domain_busy",
    )
    denied(
        client,
        "domain.workflow.start",
        {
            "project_id": job["project"],
            "epoch": job["epoch"],
            "entity_id": accepted["id"],
            "expected_revision": accepted["revision"],
            "command_id": uuid4().hex,
        },
        code="domain_busy",
    )
    assert (
        client.call("material.describe", **target, material_id=refs[0]["material_id"])
        == refs[0]
    )
    blocked = wait_job(client, scope, root, "blocked")
    assert blocked["error"]["code"] == "decision_withdrawn"
    print("PASS pilot fenced immediately", job["release_id"], flush=True)
    return args, receipt


def recover(client, args, receipt, wait_job):
    assert receipt == client.call(WITHDRAW, **args)
    scope = {k: args[k] for k in ("project_id", "domain_epoch")}
    root = args["root"]
    record = client.call("query.workflow_release", **scope, root=root)["items"][0]
    job = record["value"]
    assert job["state"] == "blocked"
    request = dict(
        **scope,
        command_id=uuid4().hex,
        expected_revision=record["revision"],
        release_id=job["release_id"],
        archive_sha256=job["installed_digest"],
        reason="Explicitly revert the withdrawn synthetic pilot",
        previous_digest=None,
    )
    denied(
        client, RECONCILE, {**request, "action": "resume"}, code="decision_withdrawn"
    )
    client.call(RECONCILE, **request, action="rollback")
    restored = wait_job(client, scope, root, "rolled_back")
    assert restored["restored"]["active"] is None
    print(
        "PASS withdrawal persisted across Host restart, resume denied, explicit rollback succeeded",
        flush=True,
    )
