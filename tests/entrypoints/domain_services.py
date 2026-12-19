#!/usr/bin/env python3
"""Exercise an isolated Host and an independent website using packaged services."""

import argparse
import base64
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from urllib import request

ROOT = Path(__file__).resolve().parents[2]
SITE = ROOT / "tests/fixtures/domain-services/site"
sys.path[:0] = [str(ROOT / "tests/performance"), str(SITE)]
from server import External, Website
from workbench_release import Client, stop
from workbench_release import start as start_clean

REPORT = "pile-driving-report.generate"
REGISTER = "intake-register.register"
REPORT_GENERATOR = (
    Path(os.getenv("DEVDESK_REPORT_SOURCE") or ROOT.parent / "chec-integration-test")
    / "authoring/service_samples.py"
)


def start(host, dataset, web, output):
    # Keep the benchmark environment isolated while selecting the candidate SDK explicitly.
    import shlex

    sdk = Path(os.environ.get("DEVDESK_SDK", ROOT / "sdk/domain")).resolve()
    if not (sdk / "lib/materials/run_v4.py").is_file():
        raise ValueError("Candidate SDK cannot process materials")
    with tempfile.TemporaryDirectory() as temp:
        launcher = Path(temp) / "serve"
        launcher.write_text(
            "#!/bin/sh\n"
            f"export DEVDESK_SDK={shlex.quote(str(sdk))}\n"
            f"export DEVDESK_PYTHON={shlex.quote(sys.executable)}\n"
            f'exec {shlex.quote(str(host))} "$@"\n'
        )
        launcher.chmod(0o700)
        return start_clean(launcher, dataset, web, output)


def uid():
    return str(uuid.uuid4())


def activate(admin, path, service):
    domain = service.rsplit(".", 1)[0]
    epoch = admin.call("query.domain.active", domain_id=domain)["epoch"]
    archive = base64.b64encode(path.read_bytes()).decode()
    review = admin.call("domain.review", archive=archive)
    digest = admin.call(
        "domain.install",
        archive=archive,
        approved_review_digest=review["review_digest"],
    )["digest"]
    assert digest == hashlib.sha256(path.read_bytes()).hexdigest()
    epoch = admin.call("domain.activate", digest=digest, epoch=epoch)["epoch"]
    project = admin.call(
        "domain.project.create",
        epoch=epoch,
        domain_id=domain,
        title="Service acceptance " + domain,
        command_id=uid(),
    )["id"]
    target = {"project_id": project, "service": service, "version": 1}
    assert admin.call("service.publish", **target, enabled=True)["digest"] == digest
    return target


# The subject the Host records for its own operator session (the bootstrap identity).
SIGNER_SUBJECT = "local-owner"
SIGNER_ROLES = ("approver", "developer_authorizer", "release_approver")


class HostSigner(External):
    """The human who signs, acting through the Host's own session.

    Signing roles can no longer be minted as bearer tokens (`service.grant` refuses them), so a
    script that needs a signature goes through the operator session of the Host, exactly as a
    person opening the link from `service.interaction_link` would. There is one operator, so
    scripts that need several distinct signers cannot be expressed this way.
    """

    def __init__(self, admin, context):
        super().__init__(admin.origin, context, "host-session")
        self.admin = admin

    def fetch(self, path, data=None, headers=None):
        return self.admin.http.open(
            request.Request(self.origin + path, data=data, headers=headers or {}),
            timeout=90,
        )


def refuses_signer_tokens(admin, ctx):
    """A bearer token must never carry a signing role, whoever asks for it."""
    for role in SIGNER_ROLES:
        try:
            admin.call("service.grant", **ctx, source="site", subject="anyone", role=role)
        except RuntimeError as exc:
            assert "Host" in str(exc), exc
        else:
            raise AssertionError(f"a {role} bearer token was issued")


def grants(admin, projects, *, organization=None):
    users = {}
    for subject, role in [
        ("alice", "requester"),
        ("bob", "requester"),
        ("editor", "reviewer"),
        ("manager", None),
    ]:
        users[subject] = {}
        for service, ctx in projects.items():
            if role is None:
                users[subject][service] = HostSigner(admin, ctx)
                continue
            grant = admin.call(
                "service.grant",
                **ctx,
                source="site",
                subject=subject,
                role=role,
                **({"organization": organization} if organization else {}),
            )
            users[subject][service] = External(admin.origin, ctx, grant["token"])
    return users


def wait(client, rid, states, timeout=90):
    deadline = time.monotonic() + timeout
    while True:
        snapshot = client.rpc("get", request_id=rid)
        if snapshot["status"] in states:
            return snapshot
        if time.monotonic() > deadline or snapshot["status"] in (
            "failed",
            "blocked",
            "cancelled",
            "completed",
        ):
            raise AssertionError(
                {k: snapshot[k] for k in ("request_id", "status", "progress", "error")}
            )
        time.sleep(0.15)


def smoke(users, samples, phase):
    # Only check a single input and the selected first module boundary.
    client = users["alice"][REPORT]
    item = client.upload("record.png", (samples / "page-001.png").read_bytes(), uid())
    receipt = client.rpc(
        "submit",
        request_key=uid(),
        input={"day": "2026-01-12"},
        files=[item["file_id"]],
        interaction_mode="interactive",
    )
    rid = receipt["request_id"]
    snap = wait(client, rid, ["waiting_interaction"])
    assert snap["interaction"]["role"] == "reviewer"
    if phase == "draft":
        prompt = snap["interaction"]
        users["editor"][REPORT].rpc(
            "respond",
            command_id=uid(),
            request_id=rid,
            interaction_id=prompt["interaction_id"],
            revision=prompt["revision"],
            action="confirm",
            answer={"changes": []},
        )
        snap = wait(client, rid, ["waiting_interaction"])
        assert snap["interaction"]["role"] == "approver"
    print("module boundary", snap["interaction"]["role"], snap["progress"])


def write(out, name, value):
    (out / name).write_text(json.dumps(value, ensure_ascii=False, indent=2))


def rejected(action):
    from urllib.error import HTTPError

    try:
        action()
    except (ValueError, HTTPError):
        return
    raise AssertionError("an unauthorized or conflicting operation succeeded")


def verified(out, name, snapshot, expected, reviewed):
    from openpyxl import load_workbook

    result = snapshot["result"]
    assert (
        result["reviewed"] is reviewed
        and result["field_count"] == 14
        and result["duplicates"] == 1
    )
    assert len([f for f in snapshot["files"] if f["kind"] == "final"]) == 2
    data = json.loads((out / (name + ".json")).read_text())
    assert (
        len(data["rows"]) == 2
        and len(data["fields"]) == 14
        and len(data["duplicates"]) == 1
    )
    book = (out / (name + ".xlsx")).read_bytes()
    assert hashlib.sha256(book).hexdigest() == data["workbook_sha256"]
    wb = load_workbook(io.BytesIO(book), data_only=False)
    assert wb.sheetnames == [result["day"]]
    sheet = wb.active
    rows = [list(row) for row in sheet.values]
    gold = [expected["columns"], *(p["row"][:] for p in expected["pages"])]
    if reviewed:
        gold[1][4], gold[2][0] = 35.5, None
        assert data["certificate"]["digest"] == data["workbook_sha256"]
        assert (
            data["certificate"]["subject"] == SIGNER_SUBJECT
            and data["certificate"]["signature"]
        )
        assert data["reviewer"]["subject"] == "editor"
        assert result["publication_revision"] == 1
    else:
        assert (
            "certificate" not in data
            and not snapshot["decisions"]
            and "publication_revision" not in result
        )
    assert rows == gold, (rows, gold)
    cells = set()
    for f in data["fields"]:
        addr = f["cell"]
        assert (
            addr not in cells
            and f["value"] == sheet[addr].value
            and sheet[addr].data_type != "f"
        ), f
        cells.add(addr)
        assert (
            f["key"] == gold[0][ord(addr[0]) - 65]
            and f["file_id"] == data["rows"][int(addr[1]) - 2]["file_id"]
        )
        assert (
            f["page"] == 1
            and len(f["rect"]) == 4
            and all(0 <= n <= 1 for n in f["rect"])
        )
        assert (
            f["raw"]
            and 0 <= f["raw_confidence"] <= 1
            and f["confidence_source"]
            and f["threshold"] == 0.9
        )
    assert [r["sha256"] for r in data["rows"]] == [
        p["sha256"] for p in expected["pages"]
    ]
    assert data["duplicates"][0]["duplicate_of"] == data["rows"][0]["file_id"]
    return data


def audit(client, rid, out, name, status):
    snap = wait(client, rid, [status])
    write(out, name + "-snapshot.json", snap)
    events = []
    with client.stream("events", request_id=rid) as stream:
        for line in stream:
            if line.startswith(b"data:"):
                events.append(json.loads(line[5:]))
    assert [e["seq"] for e in events] == list(range(1, len(events) + 1))
    assert events[-1]["type"] == "request." + status
    assert (
        sum(
            e["type"] in {"request.completed", "request.failed", "request.cancelled"}
            for e in events
        )
        == 1
    )
    write(out, name + "-events.json", events)
    if status != "completed":
        assert not snap["result"] and not any(
            f["kind"] == "final" for f in snap["files"]
        )
    if status == "cancelled":
        assert any(e["type"] == "request.cancelling" for e in events)
    return snap


def acceptance(users, samples, out, restart, admin):
    site = Website(users)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    proc = subprocess.Popen(
        ["node", ROOT / "tests/entrypoints/service_browser.mjs"],
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    )

    def send(msg):
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()

    send({"logins": site.logins, "url": site.url, "out": str(out)})

    def browser(op="view", **kwargs):
        send({"op": op, **kwargs})
        answer = proc.stdout.readline()
        assert answer, "browser closed"
        result = json.loads(answer)
        assert "failure" not in result, result
        return result

    def download(rid, snap, name):
        files = [
            [snap["result"][key + "_file_id"], name + ext]
            for key, ext in [("workbook", ".xlsx"), ("detail", ".json")]
        ]
        browser(
            id=rid,
            reopen=True,
            state="completed",
            files=files,
            final=True,
            shot=name,
            ack=True,
        )

    checks = {}

    def passed(name, rid):
        checks[name] = rid
        print("PASS", name, rid, flush=True)
        write(out, "results.json", checks)

    client, _editor, manager = [
        users[user][REPORT] for user in ("alice", "editor", "manager")
    ]
    expected = json.loads((samples / "expected.json").read_text())
    try:
        assert client.rpc("list")["items"][0]["id"] == REPORT
        assert "handler" not in client.rpc("describe")
        day = "2026-01-12"
        a = browser("submit", day=day, close=True)["id"]
        direct = audit(client, a, out, "direct", "completed")
        assert direct["interaction_mode"] == "none"
        download(a, direct, "direct")
        first = verified(out, "direct", direct, expected, False)
        assert client.rpc("get", request_id=a)["acknowledged"]
        assert (
            client.rpc("cancel", request_id=a, command_id=uid())["status"]
            == "completed"
        )
        passed("A1 direct + C6 complete first", a)

        b = browser("submit", day=day, interactive=True, reopen=True, close=True)["id"]
        original = wait(client, b, ["waiting_interaction"])
        assert original["interaction"]["role"] == "reviewer"
        browser("respond", id=b, user="editor", action="确认复核", close=True)
        draft = wait(client, b, ["waiting_interaction"])
        i1 = draft["interaction"]
        assert i1["role"] == "approver" and all(
            f["kind"] != "final" for f in draft["files"]
        )
        browser(
            id=b,
            user="manager",
            state="waiting_interaction",
            files=[[i1["data"]["file_id"], "draft-1.xlsx"]],
            shot="draft",
        )
        assert (
            hashlib.sha256((out / "draft-1.xlsx").read_bytes()).hexdigest()
            == i1["data"]["sha256"]
        )
        browser("close", user="manager")
        admin = restart()
        assert manager.rpc("get", request_id=b)["interaction"] == i1
        # The approver signs in the Host, not through the site: act as that person.
        manager.rpc(
            "respond",
            request_id=b,
            command_id=uid(),
            interaction_id=i1["interaction_id"],
            revision=i1["revision"],
            action="return",
            answer={"reason": "请按原件更正 E2 并将 A3 留空"},
            sha256=i1["data"]["sha256"],
        )
        review = wait(client, b, ["waiting_interaction"])["interaction"]
        assert review["role"] == "reviewer"
        browser(
            "respond",
            id=b,
            user="editor",
            changes={"E2": "35.5", "A3": ""},
            action="确认复核",
            close=True,
        )
        revised = wait(client, b, ["waiting_interaction"])
        i2 = revised["interaction"]
        assert i2["role"] == "approver" and i1["data"]["sha256"] != i2["data"]["sha256"]

        def decision(prompt, sha):
            return {
                "request_id": b,
                "command_id": uid(),
                "interaction_id": prompt["interaction_id"],
                "revision": prompt["revision"],
                "action": "approve",
                "answer": {},
                "sha256": sha,
            }

        rejected(lambda: manager.rpc("respond", **decision(i1, i1["data"]["sha256"])))
        rejected(lambda: manager.rpc("respond", **decision(i2, i1["data"]["sha256"])))
        rejected(lambda: client.rpc("respond", **decision(i2, i2["data"]["sha256"])))
        browser(
            id=b,
            user="manager",
            files=[[i2["data"]["file_id"], "draft-2.xlsx"]],
            shot="revised",
        )
        manager.rpc("respond", **decision(i2, i2["data"]["sha256"]))
        result = audit(client, b, out, "approved", "completed")
        download(b, result, "approved")
        second = verified(out, "approved", result, expected, True)
        assert (out / "approved.xlsx").read_bytes() == (
            out / "draft-2.xlsx"
        ).read_bytes()
        assert [f["raw"] for f in second["fields"]] == [
            f["raw"] for f in first["fields"]
        ]
        assert [d["action"] for d in result["decisions"]] == [
            "confirm",
            "return",
            "confirm",
            "approve",
        ]
        passed("B1 approval + return + restart", b)

        for gate, user in [("reviewer", "editor"), ("approver", "manager")]:
            c = browser("submit", day=day, interactive=True, reopen=True, close=True)[
                "id"
            ]
            snap = wait(client, c, ["waiting_interaction"])
            if gate == "approver":
                browser("respond", id=c, user="editor", action="确认复核", close=True)
                snap = wait(client, c, ["waiting_interaction"])
            assert snap["interaction"]["role"] == gate
            browser(id=c, user=user, reopen=True, state="waiting_interaction")
            browser("cancel", id=c, reopen=True)
            audit(client, c, out, "cancel-" + gate, "cancelled")
            if gate == "approver":
                # A signer acts in the Host, so the stale decision is sent as that person.
                pending = snap["interaction"]
                rejected(
                    lambda: users["manager"][REPORT].rpc(
                        "respond",
                        request_id=c,
                        command_id=uid(),
                        interaction_id=pending["interaction_id"],
                        revision=pending["revision"],
                        action="approve",
                        answer={},
                        sha256=pending["data"]["sha256"],
                    )
                )
            else:
                browser(
                    "respond",
                    user=user,
                    stale=True,
                    action="确认复核",
                    reject=True,
                    close=True,
                )
            browser(id=c, reopen=True, state="cancelled", shot="cancel-" + gate)
            assert (
                client.rpc("cancel", request_id=c, command_id=uid())["status"]
                == "cancelled"
            )
            passed("C2 cancel " + gate, c)

        c = browser("submit", day=day, reopen=True)["id"]
        wait(client, c, ["running"])
        browser("cancel")
        audit(client, c, out, "cancel-running", "cancelled")
        passed("C1 cancel running", c)

        other = users["bob"][REPORT]
        rejected(lambda: other.rpc("get", request_id=a))
        rejected(lambda: other.rpc("cancel", request_id=a, command_id=uid()))
        rejected(lambda: other.stream("events", request_id=a))
        original_file = direct["files"][0]
        # `manager` is the Host operator, who may read every request; only a site user is isolated.
        for principal in [other]:
            rejected(
                lambda principal=principal: principal.stream(
                    "file", request_id=a, file_id=original_file["file_id"], revision=1
                )
            )
        rejected(
            lambda: other.rpc(
                "submit",
                request_key=uid(),
                files=[original_file["file_id"]],
                input={"day": day},
            )
        )
        rejected(lambda: client.rpc("get", request_id=a, subject="manager"))
        rejected(
            lambda: client.rpc(
                "submit", request_key=uid(), files=[], input={"day": day}
            )
        )
        rejected(
            lambda: client.rpc(
                "submit",
                request_key=uid(),
                files=[original_file["file_id"]],
                input={"day": "2026-02-31"},
            )
        )
        assert not other.rpc("list_requests")["items"]
        passed("G4 isolation", a)

        reg = users["alice"][REGISTER]
        args = {
            "resource": "draft",
            "target": uid(),
            "command_id": uid(),
            "expected_revision": 0,
            "input": {"title": "draft"},
        }
        assert reg.rpc("command", **args) == reg.rpc("command", **args)
        assert (
            reg.rpc("query", resource="draft", target=args["target"])["revision"] == 1
        )
        rejected(lambda: reg.rpc("command", **{**args, "command_id": uid()}))
        key = uid()
        payload = {"input": {"title": "无材料登记"}, "request_key": key}
        from concurrent.futures import ThreadPoolExecutor

        with ThreadPoolExecutor(max_workers=5) as ex:
            ids = list(
                ex.map(lambda _: reg.rpc("submit", **payload)["request_id"], range(10))
            )
        assert len(set(ids)) == 1
        rejected(lambda: reg.rpc("submit", **{**payload, "input": {"title": "other"}}))
        assert wait(reg, ids[0], ["completed"])["result"]["title"] == "无材料登记"
        g = browser(
            "submit",
            service=REGISTER,
            title="来件 01",
            interactive=True,
            reopen=True,
            close=True,
        )["id"]
        wait(reg, g, ["waiting_interaction"])
        browser(
            "respond",
            service=REGISTER,
            id=g,
            user="editor",
            action="确认复核",
            reopen=True,
            close=True,
        )
        assert wait(reg, g, ["completed"])["result"]["confirmed"]
        h = reg.rpc(
            "submit",
            request_key=uid(),
            input={"title": "取消来件"},
            interaction_mode="interactive",
        )["request_id"]
        reg.rpc("cancel", request_id=h, command_id=uid())
        audit(reg, h, out, "cancel-early", "cancelled")
        passed("G1 short operations + concurrent replay + interaction + cancel", g)
        admin.call("service.publish", **reg.context, enabled=False)
        assert not reg.rpc("list")["items"]
        rejected(
            lambda: reg.rpc("submit", request_key=uid(), input={"title": "disabled"})
        )
        assert reg.rpc("get", request_id=g)["status"] == "completed"
        passed("G5 pause new admission", g)
    finally:
        if proc.poll() is None:
            send({"op": "exit"})
            proc.wait(timeout=20)
        site.shutdown()
        site.server_close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--host", type=Path, default=ROOT / "target/release/devdesk-host"
    )
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument(
        "--register", type=Path, default=ROOT / "target/web/intake-service.zip"
    )
    parser.add_argument(
        "--out", type=Path, default=ROOT / "review/domain-services/site"
    )
    parser.add_argument(
        "--generator",
        type=Path,
        default=REPORT_GENERATOR,
    )
    parser.add_argument("--smoke", choices=["input", "draft"])
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    samples = out / "samples"
    subprocess.run([sys.executable, args.generator, samples], check=True)
    with tempfile.TemporaryDirectory(prefix="service-") as data:
        process, origin = start(args.host.resolve(), Path(data) / "data", None, out)
        try:
            admin = Client(origin, timeout=90)
            projects = {REPORT: activate(admin, args.report, REPORT)}
            if not args.smoke:
                projects[REGISTER] = activate(admin, args.register, REGISTER)
            users = grants(admin, projects)
            if args.smoke:
                smoke(users, samples, args.smoke)
            else:

                def restart():
                    nonlocal process
                    stop(process)
                    (out / "host.log").replace(out / "before-restart.log")
                    process, address = start(
                        args.host.resolve(), Path(data) / "data", None, out
                    )
                    fresh = Client(address, timeout=90)
                    for clients in users.values():
                        for client in clients.values():
                            client.origin = address
                            # A signer acts through the operator session, which does not
                            # survive the restart: give it the new one.
                            if isinstance(client, HostSigner):
                                client.admin = fresh
                    return fresh

                acceptance(users, samples, out, restart, admin)
        finally:
            stop(process)


if __name__ == "__main__":
    main()
