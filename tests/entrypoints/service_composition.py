"""R1/R2 and G. Four independent projects, two real workflow tickets, no business packages."""

import argparse
import base64
import hashlib
import json
import subprocess
import tempfile
import time
from pathlib import Path

from delegation_smoke import ENTRY, install, project
from domain_services import (
    ROOT,
    Client,
    External,
    HostSigner,
    SIGNER_SUBJECT,
    refuses_signer_tokens,
    rejected,
    start,
    stop,
    uid,
    wait,
    write,
)

DOMAIN = "checklist"
ROLES = ("summary", "check", "units", "count")
ROWS = [{"id": "001", "unit": "件"}, {"id": "002"}]


def package(folder):
    def delivery(fields, **extra):
        return dict(name="record", fields=fields, acceptance="核实原始清单", **extra)

    def workflow(source):
        args = (
            {
                "destination": {"input": "request", "pointer": "/destination"},
                "entry": {"literal": ENTRY},
                "data": {"input": "request", "pointer": "/data"},
                "request_key": {"literal": "rows"},
                "revision": {"literal": 1},
            }
            if source
            else {
                "materials": {"input": "request", "pointer": "/materials"},
                "operation": {"literal": "inspect"},
            }
        )
        return {
            "name": "校核",
            "inputs": {"request": "source" if source else "received"},
            "result": "issue",
            "steps": [
                {
                    "id": "issue",
                    "name": "清单",
                    "operation": "send" if source else "inspect",
                    "output": "sent" if source else "result",
                    "arguments": args,
                }
            ],
        }

    fields = {"destination": "string", "data": "object"}
    incoming = {"materials": "array", "origin": "object"}
    model = {
        "schema_version": 1,
        "domain": {"id": DOMAIN, "name": "清单校核", "version": "1.0.0", "revision": 1},
        "entry": {"workflow": "serve", "mode": "rust"},
        "roles": {},
        "bindings": {
            "send": "builtin-tool-workflow-delegation-offer:1",
            "inspect": "builtin-tool-material-process:4",
        },
        "entities": {
            "ticket": {
                "name": "接收",
                "fields": incoming,
                "workflows": {"serve": "request"},
            },
            "order": {
                "name": "发出",
                "fields": fields,
                "workflows": {"offer": "request"},
            },
        },
        "deliveries": {
            "source": delivery(fields),
            "received": delivery(incoming),
            "sent": delivery(
                {"status": "string", "delegation_id": "string", "digest": "string"},
                producedBy="send",
            ),
            "result": delivery({"materials": "array"}, producedBy="inspect"),
        },
        "workflows": {"serve": workflow(False), "offer": workflow(True)},
    }
    spec = folder / "model.json"
    spec.write_text(json.dumps(model))
    src = folder / "package"
    cli = ["node", ROOT / "sdk/domain/cli/devdesk-domain.mjs"]
    subprocess.run([*cli, "compile-model", spec, "--out", src], check=True)
    path = src / "domain.json"
    manifest = json.loads(path.read_text())
    manifest["services"] = []
    manifest["runtime"] = {"entry": "runtime/worker.mjs", "handlers": {}}
    (src / "runtime").mkdir(exist_ok=True)
    (src / "runtime/worker.mjs").write_text("export const handlers = {};\n")
    rpc = set(manifest["requires"]["rpc"])

    def operation(target, binding, **fixed):
        rpc.add(target)
        return {
            "kind": "query" if target.startswith("query.") else "command",
            "target": target,
            "effect": "workflow",
            "fixed": dict(binding=binding, **fixed),
        }

    for index, name in enumerate(ROLES):
        sid = DOMAIN + "." + name
        manifest["runtime"]["handlers"][sid] = {}
        service = {
            "id": sid,
            "handler": sid,
            "title": name,
            "version": 1,
            "internal": index > 0,
            "modes": ["none", "interactive"],
            "input_schema": {
                "type": "object",
                "required": ["rows"],
                "properties": {"rows": {"type": "array"}, "test": {"type": "string"}},
            },
            "min_files": int(index != 3),
            "max_files": int(index != 3),
        }
        if index in (1, 2):
            service["delegation_entry"] = ENTRY
            service["delegation_kind"] = "delivery"
        if index < 2:
            provider = {"service": DOMAIN + "." + ROLES[index + 1], "version": 1}
            service["dependencies"] = [provider]
            if index == 0:
                service["dependencies"].append(
                    {"service": "checklist.count", "version": 1}
                )
            service["operations"] = {
                "issue": operation(
                    "domain.entity.put",
                    "delegate",
                    type_ref="checklist.order:1",
                    **provider,
                ),
                "launch": operation(
                    "domain.workflow.start",
                    "delegate_start",
                    workflow_ref="checklist.offer:1",
                ),
                "tickets": operation("query.workflow_delegation", "tickets"),
            }
        manifest["services"].append(service)
    manifest["requires"]["rpc"] = sorted(rpc)
    path.write_text(json.dumps(manifest))
    with (src / "runtime/worker.mjs").open("a") as stream:
        stream.write(
            "\n" + (ROOT / "tests/fixtures/domain-services/composition.mjs").read_text()
        )
    archive = folder / "checklist.zip"
    subprocess.run([*cli, "build", src, "--out", archive], check=True)
    return base64.b64encode(archive.read_bytes()).decode()


def setup(client, archive):
    install(client, DOMAIN, archive)
    scopes = {name: project(client, DOMAIN) for name in ROLES}
    targets = {
        k: {"project_id": v["project_id"], "service": DOMAIN + "." + k, "version": 1}
        for k, v in scopes.items()
    }
    for parent, child in (
        ("summary", "check"),
        ("check", "units"),
        ("summary", "count"),
    ):
        if child != "count":
            entry = {
                "name": ENTRY,
                "type_ref": "checklist.ticket:1",
                "workflow_ref": "checklist.serve:1",
                "automatic": True,
                "origin_field": "origin",
                "result_ports": ["result"],
                "sources": [targets[parent]["project_id"]],
            }
            client.call(
                "workflow.delegation.publish",
                **scopes[child],
                entry=entry,
                expected_revision=0,
                command_id=uid(),
            )
        dst = targets[child]
        binding = dict(
            **targets[parent],
            target_project_id=dst["project_id"],
            target_service=dst["service"],
            target_version=1,
            enabled=True,
            organization="company-one",
            source="site",
            review=True,
        )
        first = client.call("service.bind", **binding)
        assert client.call("service.bind", **binding) == first
        try:
            client.call("service.bind", **{**binding, "review": False})
        except RuntimeError:
            assert client.call("service.bind", **binding) == first
        else:
            raise AssertionError("binding overwritten without its expected version")
        try:
            client.call("service.publish", **dst)
        except RuntimeError as error:
            assert "permission_denied" in str(error)
        else:
            raise AssertionError("internal service was published")
    target = targets["summary"]
    client.call("service.publish", **target)

    def grant(org):
        return client.call(
            "service.grant",
            **target,
            subject="alice",
            role="requester",
            source="site",
            organization=org,
        )

    return target, grant("company-one"), grant("company-two")


def check(host, out, folder, decisions=False, silent=False):
    dataset = folder / "isolation"
    archive = package(folder)
    proc, url = start(host, dataset, None, out)
    try:
        admin = Client(url)
        scope, one, two = setup(admin, archive)
        alice = External(url, scope, one["token"])
        outsider = External(url, scope, two["token"])
        assert [s["id"] for s in alice.rpc("list")["items"]] == ["checklist.summary"]
        assert "dependencies" not in alice.rpc("describe")
        attachment = alice.upload("rows.txt", json.dumps(ROWS).encode(), uid())

        def submit(test="", mode="interactive"):
            args = {
                "input": {"rows": ROWS, "test": test},
                "files": [attachment["file_id"]],
                "interaction_mode": mode,
                "request_key": uid(),
            }
            receipt = alice.rpc("submit", **args)
            assert alice.rpc("submit", **args) == receipt
            rejected(lambda: outsider.rpc("submit", **args))
            return receipt["request_id"]

        def trace(rid):
            return admin.call("service.trace", **scope, request_id=rid)

        def withdraw_refused(rid):
            """A refused step keeps what it started and is tried again, for about fifteen
            minutes. What happens after the last try is covered by the Host's own tests."""
            deadline = time.monotonic() + 90
            while True:
                held = alice.rpc("get", request_id=rid)
                if held["last_step_error"]:
                    break
                assert time.monotonic() < deadline, held["progress"]
                time.sleep(0.15)
            assert held["status"] == "running" and held["error"] is None
            refusal = held["last_step_error"]
            # The handler broke a rule. As a platform fault it would be tried for days.
            assert refusal["code"] == "domain_service_protocol", refusal
            assert not any(
                e["request"]["status"] == "cancelled" for e in trace(rid)["children"]
            )
            alice.rpc("cancel", request_id=rid, command_id=uid())
            wait(alice, rid, ["cancelled"])
            return refusal

        if silent:
            for index in range(4):
                rid = submit(mode="none")
                assert "none" in withdraw_refused(rid)["message"]
                failed = trace(rid)
                row = next(
                    e["request"] for e in failed["children"] if e["key"] == "rows"
                )
                assert row["status"] == "cancelled"
                assert row["children"][0]["request"]["status"] == "cancelled"
                assert not failed["decisions"]
                write(out, f"silent-{index}.json", failed)
            return

        def question(rid):
            snapshot = wait(alice, rid, ["waiting_interaction"])
            prompt = snapshot["interaction"]
            assert prompt["data"]["line"] == 2 and not prompt.get("allow_supervisor")
            return {
                "request_id": rid,
                "command_id": uid(),
                "action": "answer",
                "answer": {"unit": "箱"},
                "interaction_id": prompt["interaction_id"],
                "revision": prompt["revision"],
            }

        if decisions:
            rid = submit("sign")
            count = wait(alice, rid, ["waiting_interaction"])["interaction"]
            assert count["data"]["line"] == 0
            previous = {
                "command_id": uid(),
                "request_id": rid,
                "interaction_id": count["interaction_id"],
                "revision": count["revision"],
                "action": "answer",
                "answer": {"count": 2},
            }
            alice.rpc("respond", **previous)
            rejected(lambda: alice.rpc("respond", **{**previous, "command_id": uid()}))
            prompt = wait(alice, rid, ["waiting_interaction"])["interaction"]
            assert prompt["role"] == "approver" and prompt["data"]["line"] == 2

            # A signing role cannot be a bearer token; the signer is the Host's own session.
            refuses_signer_tokens(admin, scope)
            requester = admin.call(
                "service.grant",
                **scope,
                subject="manager",
                role="requester",
                source="site",
                organization="company-one",
            )
            old = External(url, scope, requester["token"])
            key = requester["grant_id"]
            signer = HostSigner(admin, scope)
            decision = {
                "command_id": uid(),
                "request_id": rid,
                "interaction_id": prompt["interaction_id"],
                "revision": prompt["revision"],
                "action": "approve",
                "answer": {"unit": "箱"},
                "sha256": prompt["data"]["sha256"],
            }
            admin.call("service.revoke", **scope, grant_id=key)
            rejected(lambda: old.rpc("respond", **decision))
            rejected(lambda: alice.rpc("respond", **decision))
            rejected(lambda: signer.rpc("respond", **{**decision, "sha256": "0" * 64}))
            # The Host's session is its operator, who may read the whole request.
            safe = signer.rpc("get", request_id=rid)
            assert safe["input"]["rows"] == ROWS
            draft = next(
                f for f in safe["files"] if f["file_id"] == prompt["data"]["file_id"]
            )
            with signer.stream(
                "file",
                request_id=rid,
                file_id=draft["file_id"],
                revision=draft["revision"],
            ) as stream:
                assert stream.read() == "箱".encode()
            applied = signer.rpc("respond", **decision)
            assert signer.rpc("respond", **decision) == applied
            assert wait(alice, rid, ["completed"])["result"]["units"] == ["件", "箱"]
            tree = trace(rid)
            b = next(x["request"] for x in tree["children"] if x["key"] == "rows")
            leaf = b["children"][0]["request"]
            assert leaf["decisions"][-1]["subject"] == SIGNER_SUBJECT
            assert leaf["decisions"][-1]["sha256"] == decision["sha256"]
            assert (
                len({n["decisions"][-1]["interaction_id"] for n in (tree, b, leaf)})
                == 3
            )
            write(out, "nested_approval.json", tree)
            revised = submit("revision")
            response = question(revised)
            alice.rpc("respond", **response)
            final = wait(alice, revised, ["completed"])
            rows = [e for e in trace(revised)["children"] if e["key"] == "count"]
            assert [(e["revision"], e["adopted"]) for e in rows] == [
                (1, False),
                (2, True),
            ]
            assert (
                next(f["sha256"] for f in final["files"] if f["kind"] == "final")
                == hashlib.sha256(b"2").hexdigest()
            )
            print(
                "PASS parallel questions, revoked forwarded vote, signed digest, adopted replacement only"
            )
            return
        rid = submit()
        answer = question(rid)
        snap = alice.rpc("get", request_id=rid)
        branch = trace(rid)
        assert len(branch["children"]) == 2
        b = next(x["request"] for x in branch["children"] if x["key"] == "rows")
        c = b["children"][0]["request"]
        assert b["ticket"] and c["ticket"] and c["decisions"][0]["evidence_digest"]
        rejected(lambda: alice.rpc("get", request_id=c["request_id"]))
        rejected(lambda: outsider.rpc("get", request_id=rid))
        rejected(lambda: outsider.rpc("respond", **answer))
        rejected(lambda: alice.rpc("respond", **{**answer, "revision": 0}))
        intermediate = next(f for f in snap["files"] if f["kind"] == "intermediate")
        with alice.stream(
            "file",
            request_id=rid,
            file_id=intermediate["file_id"],
            revision=intermediate["revision"],
        ) as response:
            assert (
                response.read() == b"2"
                and hashlib.sha256(b"2").hexdigest() == intermediate["sha256"]
            )
        a = alice.rpc("respond", **answer)
        assert a == alice.rpc("respond", **answer)
        proc.kill()
        proc.wait()
        proc, url = start(host, dataset, None, out)
        admin = Client(url)
        alice.origin = outsider.origin = url
        assert a == alice.rpc("respond", **answer)
        done = wait(alice, rid, ["completed"])
        assert done["result"]["units"] == ["件", "箱"]
        summary = trace(rid)
        assert all(x["adopted"] for x in summary["children"])
        child = next(x["request"] for x in summary["children"] if x["key"] == "rows")
        decisions = child["children"][0]["request"]["decisions"]
        assert len(decisions) == 2 and decisions[-1]["subject"] == "alice"
        with alice.stream("events", request_id=rid, cursor=snap["cursor"]) as response:
            events = [
                json.loads(line[5:]) for line in response if line.startswith(b"data:")
            ]
        assert [e["seq"] for e in events] == list(
            range(snap["cursor"] + 1, done["cursor"] + 1)
        )
        assert sum(e["type"] == "request.completed" for e in events) == 1
        assert c["request_id"] not in json.dumps([events, done])
        write(out, "composition.json", summary)
        for test in ("conflict", "overdraw", "extend"):
            withdraw_refused(submit(test))
        withdraw_refused(submit(mode="none"))
        standalone = submit("withdraw")
        wait(alice, standalone, ["waiting_interaction"])
        withdrawn = trace(standalone)
        assert {e["key"]: e["request"]["status"] for e in withdrawn["children"]} == {
            "count": "running",
            "rows": "cancelled",
        }
        cancel = submit("cancel")
        pending = question(cancel)
        cmd = {"request_id": cancel, "command_id": uid()}
        receipt = alice.rpc("cancel", **cmd)
        assert receipt["status"] == "cancelling"
        proc.kill()
        proc.wait()
        proc, url = start(host, dataset, None, out)
        admin = Client(url)
        alice.origin = outsider.origin = url
        assert receipt == alice.rpc("cancel", **cmd)
        rejected(lambda: alice.rpc("respond", **pending))
        wait(alice, cancel, ["cancelled"])
        tree = trace(cancel)
        assert all(x["request"]["status"] == "cancelled" for x in tree["children"])
        row = next(x["request"] for x in tree["children"] if x["key"] == "rows")
        assert row["children"][0]["request"]["status"] == "cancelled"
        with alice.stream("events", request_id=cancel, cursor=0) as stream:
            events = [json.loads(v[5:]) for v in stream if v.startswith(b"data:")]
        assert sum(v["type"] == "request.cancelled" for v in events) == 1
        assert not any(v["type"] == "request.completed" for v in events)
        assert (
            alice.rpc("get", request_id=standalone)["status"] == "waiting_interaction"
        )
        alice.rpc("cancel", request_id=standalone, command_id=uid())
        wait(alice, standalone, ["cancelled"])
        write(out, "cancellation.json", tree)
    finally:
        stop(proc)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--decisions", action="store_true")
    parser.add_argument("--silent", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        check(
            args.host.resolve(),
            args.out.resolve(),
            Path(temp),
            args.decisions,
            args.silent,
        )
    print("service_composition OK")
