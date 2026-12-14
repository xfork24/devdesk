"""Isolated A03 negative probes. All senders use fixed workflows. No models."""

import argparse
import json
import os
import sys
import time
from pathlib import Path
from uuid import uuid4

from questions_p5 import ROOT, view


def wait(read, ready):
    limit = time.monotonic() + 35
    while time.monotonic() < limit:
        value = read()
        if ready(value):
            return value
        time.sleep(0.2)
    raise AssertionError(str(value)[:350])


def case(c, out, key):
    import delegation_smoke as d
    from report_materials import material
    from trial import Invalid

    def save(label, row):
        (out / (key + "-" + label + ".json")).write_text(
            json.dumps(row, ensure_ascii=False, indent=2)
        )

    terminal = "print-editor" if key == "revoked" else "print-broker"
    source, broker, next_scope = [
        d.project(c, name) for name in ("print-source", "print-broker", terminal)
    ]

    def grant(scope, sources, version=0):
        entry = {
            "name": d.ENTRY,
            "type_ref": "print-broker.ticket:1",
            "workflow_ref": "print-broker.serve:1",
            "automatic": key != "revoked",
            "result_ports": ["result"],
            "sources": [p["project_id"] for p in sources],
        }
        return c.call(
            "workflow.delegation.publish",
            **scope,
            entry=entry,
            expected_revision=version,
            command_id=uuid4().hex,
        )

    offered = grant(broker, [source])
    data = {"destination": source["project_id"], "data": {}}
    if key == "budget":
        grant(next_scope, [broker])
        data = {
            "destination": next_scope["project_id"],
            "data": {"destination": str(uuid4()), "data": {}},
        }
    else:
        assert key in ("loop", "revoked")
    owner = {
        "epoch": source["domain_epoch"],
        "project_id": source["project_id"],
        "entity_id": str(uuid4()),
    }
    item = c.call(
        "domain.entity.put",
        **owner,
        type_ref="print-source.ticket:1",
        data={"destination": broker["project_id"], "data": data},
        expected_revision=0,
        command_id=uuid4().hex,
    )
    start = {**owner, "command_id": uuid4().hex, "expected_revision": item["revision"]}
    root = c.call("domain.workflow.start", **start)["execution_id"]
    assert root == c.call("domain.workflow.start", **start)["execution_id"]
    save(
        "case",
        {
            "source": source,
            "broker": broker,
            "next": next_scope,
            "root": root,
            "start": start,
            "entry": offered,
        },
    )

    def tickets(scope, root):
        return c.call("query.workflow_delegation", **scope, root=root)["items"]

    def outgoing():
        result = tickets(source, root)
        assert len(result) <= 1
        return result[0] if result else None

    if key == "revoked":
        before = wait(outgoing, lambda r: r and r["value"]["status"] == "received")
        identity = before["value"]["id"]

        def incoming():
            return c.call(
                "query.workflow_delegation",
                **broker,
                view="received",
                delegation_id=identity,
            )

        local = incoming()
        revoked = grant(broker, [], offered["revision"])
        pending = wait(outgoing, lambda r: r["value"]["status"] == "blocked")
        save(
            "before",
            {
                "before": before,
                "revoked": revoked,
                "pending": pending,
                "receiver": local,
            },
        )
        accept = {
            **broker,
            "delegation_id": identity,
            "expected_revision": local["revision"],
            "command_id": uuid4().hex,
        }
        try:
            outcome = c.call("workflow.delegation.accept", **accept)
        except Invalid as error:
            outcome = {"error": error.details}
        save("attempt", outcome)
        if "error" in outcome:
            assert "入口授权" in outcome["error"]["message"]
            assert incoming() == local
            updated = grant(broker, [source], revoked["revision"])
            try:
                c.call(
                    "workflow.delegation.accept",
                    **{**accept, "command_id": uuid4().hex},
                )
            except Invalid as error:
                assert "入口授权" in str(error) and incoming() == local
                save("regrant", {"entry": updated, "stale": error.details})
            else:
                raise AssertionError("regrant revived stale manual admission")
            # The new entry revision can also change the sender diagnostic.
            wait(outgoing, lambda r: r["value"]["status"] == "blocked")
        original = outgoing()
        assert original["value"]["status"] == "blocked" and not original["value"].get(
            "target_root"
        )
        cancel = {
            **source,
            "delegation_id": identity,
            "expected_revision": original["revision"],
            "command_id": uuid4().hex,
            "reason": "本次试验已撤销入口授权",
        }
        queued = c.call("workflow.delegation.cancel", **cancel)
        assert queued["value"]["status"] == "cancelling"
        stopped = wait(outgoing, lambda r: r["value"]["status"] == "cancelled")
        receiver = incoming()
        replay = c.call("workflow.delegation.cancel", **cancel)
        assert replay["value"]["status"] == "cancelled"
        for row in (stopped, receiver):
            assert row["value"]["status"] == "cancelled" and not row["value"].get(
                "target_root"
            )
        try:
            c.call(
                "workflow.delegation.accept",
                **{
                    **accept,
                    "command_id": uuid4().hex,
                    "expected_revision": receiver["revision"],
                },
            )
        except Invalid as error:
            denied = error.details
        else:
            raise AssertionError("late admission after cancellation")
        save("result", {"sender": stopped, "receiver": receiver, "late": denied})
        print(
            "No receiver launch after revocation and cancellation",
            outcome.get("error", "WARNING admission changed"),
        )
        assert "error" in outcome, (
            "Revocation prevents launch but admitted a stale offer"
        )
        # Use the broker's own sealed input at its outgoing hop. The source
        # authorizes the broker to forward only that reference to the editor.
        c.call(
            "workflow.delegation.publish",
            **next_scope,
            entry={
                "name": d.ENTRY,
                "type_ref": "print-editor.ticket:1",
                "workflow_ref": "print-editor.serve:1",
                "automatic": True,
                "origin_field": "origin",
                "result_ports": ["result"],
                "sources": [broker["project_id"]],
            },
            expected_revision=0,
            command_id=uuid4().hex,
        )
        text = "Renewed offer " + uuid4().hex
        document = c.upload(broker, material("fresh.txt", text.encode()), "input")
        data = {
            "destination": next_scope["project_id"],
            "data": {"materials": [document]},
        }
        fresh = {**owner, "entity_id": str(uuid4())}
        item = c.call(
            "domain.entity.put",
            **fresh,
            type_ref="print-source.ticket:1",
            data={"destination": broker["project_id"], "data": data},
            expected_revision=0,
            command_id=uuid4().hex,
        )
        next_root = c.call(
            "domain.workflow.start",
            **fresh,
            command_id=uuid4().hex,
            expected_revision=item["revision"],
        )["execution_id"]
        current = d.wait_for(c, source, next_root, "received")["value"]
        assert (
            current["id"] != identity
            and current["entry_version"] == updated["revision"]
        )
        local = c.call(
            "query.workflow_delegation",
            **broker,
            view="received",
            delegation_id=current["id"],
        )
        valid = {
            **broker,
            "delegation_id": current["id"],
            "expected_revision": local["revision"],
            "command_id": uuid4().hex,
        }
        admission = c.call("workflow.delegation.accept", **valid)["value"]
        replay = c.call("workflow.delegation.accept", **valid)["value"]
        assert admission["operator_command"] == replay["operator_command"]
        assert admission["entry_version"] == updated["revision"]
        active = wait(
            lambda: tickets(source, next_root),
            lambda rows: len(rows) == 1 and rows[0]["value"].get("target_root"),
        )
        save("new-offer", {"admission": admission, "replay": replay, "active": active})
        print("PASS only a new manual offer can use the renewed grant")
        mid = active[0]["value"]["target_root"]
        child = d.wait_for(c, broker, mid, "reported")
        assert child["value"]["parent"] == current["id"]
        leaf = child["value"]["target_root"]
        output = child["value"]["report"]["outputs"]["result"]["output_id"]
        proof = c.call(
            "workflow.outputs.read",
            **next_scope,
            id=leaf,
            ids=[output],
            offset=0,
            max_bytes=65536,
        )["outputs"][0]["data"]["value"]
        (attached,) = proof["materials"]
        assert attached["sha256"] == document["sha256"] and attached["text"] == text

        def review(scope, ticket, offered):
            cmd = {
                **scope,
                "command_id": uuid4().hex,
                "delegation_id": ticket["value"]["id"],
                "expected_revision": ticket["revision"],
                "report_digest": offered["value"]["report_digest"],
            }
            method = "workflow.delegation.review"
            if ticket is offered:
                receipt = c.call(method, **cmd)
                assert receipt["status"] == "accepted"
                assert receipt == c.call(method, **cmd)
                return {"cmd": cmd, "receipt": receipt}
            try:
                c.call(method, **cmd)
            except Invalid as err:
                assert "不允许签收" in str(err)
                return {"cmd": cmd, "error": err.details}
            raise AssertionError("unrelated or cancelled report accepted")

        inner_review = review(broker, child, child)
        report = d.wait_for(c, source, next_root, "reported")
        assert report["value"]["target_root"] == mid
        stale = review(source, stopped, report)
        wrong = review(source, report, child)
        assert outgoing() == stopped
        assert tickets(source, next_root) == [report]
        valid = review(source, report, report)
        finished = wait(
            lambda: view(c, source, next_root),
            lambda v: v["runtime"]["status"] == "completed",
        )
        assert outgoing() == stopped and incoming() == receiver
        save(
            "late",
            {
                "new_root": next_root,
                "proof": proof,
                "leaf": leaf,
                "inner": inner_review,
                "report": report,
                "cancelled_rejection": stale,
                "other_hop_rejection": wrong,
                "accepted": valid,
                "finished": finished["runtime"]["status"],
            },
        )
        print("PASS cancelled root and wrong-hop digest rejected, fresh root completed")
        return

    parent = wait(outgoing, lambda r: r and r["value"].get("target_root"))
    target = broker
    last = parent
    if key == "budget":

        def child():
            rows = tickets(broker, parent["value"]["target_root"])
            assert len(rows) <= 1
            return rows[0] if rows else None

        last = wait(child, lambda r: r and r["value"].get("target_root"))
        assert (
            last["value"]["parent"] == parent["value"]["id"]
            and last["value"]["remaining"] == 0
        )
        target = next_scope
    failing = last["value"]["target_root"]
    res = wait(
        lambda: view(c, target, failing),
        lambda v: (
            v["runtime"]["steps"][0]["status"] in ("failed", "blocked", "waiting_input")
        ),
    )
    save("result", {"first": parent, "last": last, "failed": res, "source": outgoing()})
    step = res["runtime"]["steps"][0]
    expected = "剩余额度不足" if key == "budget" else "等待环"
    assert expected in json.dumps(step, ensure_ascii=False), str(step.get("reason"))[
        :270
    ]
    assert not tickets(target, failing)
    assert not step["outputs"] and outgoing()["value"]["status"] not in (
        "accepted",
        "reported",
    )
    print("PASS", key, root, failing, expected)


def main():
    os.umask(0o077)
    p = argparse.ArgumentParser()
    p.add_argument("--host", type=Path, required=True)
    p.add_argument("--sdk", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()
    assert __debug__
    out = args.out.resolve()
    out.mkdir(mode=0o700)
    sys.path[:0] = [
        str(args.sdk.resolve() / "lib/materials"),
        str(ROOT / "tests/entrypoints"),
    ]
    from importlib import import_module

    trial = import_module("trial")
    d = import_module("delegation_smoke")
    d.SDK = args.sdk.resolve()
    with trial.isolated_host(args.host.resolve()) as c:
        for domain, budget in [("print-source", 2), ("print-broker", 1)]:
            d.install(c, domain, d.build(out, domain, True, budget=budget))
        d.install(c, "print-editor", d.build(out, "print-editor", False))
        for name in ("loop", "budget", "revoked"):
            case(c, out, name)


if __name__ == "__main__":
    main()
