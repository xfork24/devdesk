#!/usr/bin/env python3
"""PR2/B2. Exercise both report frontends against one isolated dataset."""

import argparse
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
import threading
from contextlib import contextmanager
from pathlib import Path

from domain_services import (
    REPORT,
    REPORT_GENERATOR,
    ROOT,
    Client,
    External,
    HostSigner,
    SIGNER_SUBJECT,
    Website,
    activate,
    audit,
    grants,
    rejected,
    start,
    stop,
    uid,
    wait,
    write,
)
from openpyxl import load_workbook

OPERATOR = "local-owner"  # workbench_release.start uses the local bootstrap identity.
JS = ROOT / "tests/entrypoints"


@contextmanager
def external_site(users, out):
    with Website(users) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        proc = subprocess.Popen(
            ["node", JS / "service_browser.mjs"],
            text=True,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )

        def send(message):
            proc.stdin.write(json.dumps(message) + "\n")
            proc.stdin.flush()

        def browser(op, **params):
            send({"op": op, **params})
            raw = proc.stdout.readline()
            assert raw, "Website browser stopped"
            result = json.loads(raw)
            assert "failure" not in result, result
            return result

        try:
            send({"url": server.url, "logins": server.logins, "out": str(out)})
            yield browser
        finally:
            server.shutdown()
            if proc.poll() is None:
                send({"op": "exit"})
            proc.wait(timeout=25)


def verify(out, label, snap, subjects):
    records = snap["decisions"]
    assert [d["action"] for d in records] == ["confirm", "approve"]
    assert [d["subject"] for d in records] == subjects
    assert snap["result"]["publication_revision"] == 1
    expected = json.loads((out / "samples/expected.json").read_text())
    gold = [expected["columns"], *[p["row"] for p in expected["pages"]]]
    gold[1][4], gold[2][0] = 35.5, None
    for ext, field in [(".xlsx", "workbook_file_id"), (".json", "detail_file_id")]:
        data = (out / (label + ext)).read_bytes()
        f = next(
            file for file in snap["files"] if file["file_id"] == snap["result"][field]
        )
        assert f["kind"] == "final" and hashlib.sha256(data).hexdigest() == f["sha256"]
        if ext == ".xlsx":
            assert f["sha256"] == records[-1]["sha256"]
            wb = load_workbook(io.BytesIO(data), read_only=True, data_only=False)
            try:
                assert wb.sheetnames == [snap["input"]["day"]]
                assert [list(row) for row in wb.active.values] == gold
            finally:
                wb.close()
        else:
            detail = json.loads(data)
            assert (
                detail["certificate"]["subject"] == subjects[1]
                and detail["certificate"]["signature"]
            )
            assert detail["reviewer"]["subject"] == subjects[0]
            assert len(detail["fields"]) == 14 and len(detail["duplicates"]) == 1
            for pos, decision in [(4, "corrected"), (7, "blank")]:
                f = detail["fields"][pos]
                assert f["decision"] == decision and f["raw"] and f["rect"]
                assert 0 <= f["raw_confidence"] <= 1 and f["threshold"] == 0.9


def acceptance(args, admin, target):
    out = args.out.resolve()
    users = grants(admin, {REPORT: target})
    # A website acting on an internal request must belong to the same source.
    # Only the owner session is issued the same subject, never an operator key.
    for account, role, subject in [
        ("owner", "requester", OPERATOR),
        ("host_editor", "reviewer", "editor"),
    ]:
        grant = admin.call(
            "service.grant", **target, source="host", role=role, subject=subject
        )
        users[account] = {REPORT: External(admin.origin, target, grant["token"])}
    # Signing is a person at the Host: bearer tokens cannot carry the approver role.
    users["host_manager"] = {REPORT: HostSigner(admin, target)}

    def internal(op, label, **params):
        payload = dict(
            origin=admin.origin,
            project=target["project_id"],
            out=str(out),
            op=op,
            label=label,
            **params,
        )
        output = subprocess.check_output(
            ["node", JS / "service_handoff.mjs"],
            input=json.dumps(payload),
            text=True,
            timeout=105,
        )
        return json.loads(output)

    alice, owner = [users[account][REPORT] for account in ("alice", "owner")]
    completed = {}

    def passed(label, rid):
        completed[label] = rid
        write(out, "handoff.json", completed)
        print("PASS", label, rid, flush=True)

    with external_site(users, out) as website:
        if args.case != "cancel":
            for label, day, reviewer, approver in [
                ("internal-review", "2026-04-01", OPERATOR, None),
                ("website-review", "2026-04-02", "editor", SIGNER_SUBJECT),
                ("internal-approval", "2026-04-03", "editor", OPERATOR),
            ]:
                reverse = label == "website-review"
                if reverse:
                    rid = internal("submit", label + "-submit", day=day)["id"]
                    rejected(lambda rid=rid: alice.rpc("get", request_id=rid))
                else:
                    rid = website(
                        "submit", day=day, interactive=True, reopen=True, close=True
                    )["id"]
                caller = owner if reverse else alice
                review = wait(caller, rid, ["waiting_interaction"])
                prompt = review["interaction"]
                assert prompt["role"] == "reviewer"
                if reviewer == OPERATOR:
                    internal("review", label + "-decision", id=rid)
                    rejected(
                        lambda rid=rid, prompt=prompt: users["editor"][REPORT].rpc(
                            "respond",
                            request_id=rid,
                            interaction_id=prompt["interaction_id"],
                            revision=prompt["revision"],
                            action="confirm",
                            answer={"changes": []},
                            command_id=uid(),
                        )
                    )
                else:
                    website(
                        "respond",
                        id=rid,
                        user="host_editor" if reverse else "editor",
                        action="确认复核",
                        changes={"E2": "35.5", "A3": ""},
                        close=True,
                    )
                draft = wait(caller, rid, ["waiting_interaction"])
                assert draft["interaction"]["role"] == "approver"
                assert (
                    draft["decisions"][0]["interaction_id"] == prompt["interaction_id"]
                )
                if approver is None:
                    # The Host has one operator, and whoever reviewed may not sign as well.
                    pending = draft["interaction"]
                    rejected(
                        lambda rid=rid, pending=pending: users["manager"][REPORT].rpc(
                            "respond",
                            request_id=rid,
                            command_id=uid(),
                            interaction_id=pending["interaction_id"],
                            revision=pending["revision"],
                            action="approve",
                            answer={"reason": "Reviewed by the same person"},
                            sha256=pending["data"]["sha256"],
                        )
                    )
                    unchanged = wait(caller, rid, ["waiting_interaction"])
                    assert unchanged["interaction"] == pending, unchanged["interaction"]
                    website("cancel", id=rid, reopen=True, close=True)
                    audit(caller, rid, out, label, "cancelled")
                    passed(label, rid)
                    continue
                if approver == OPERATOR:
                    internal("approve", label, id=rid)
                    assert (
                        hashlib.sha256(
                            (out / (label + "-draft.xlsx")).read_bytes()
                        ).hexdigest()
                        == draft["interaction"]["data"]["sha256"]
                    )
                else:
                    # The approver signs in the Host; a site token cannot.
                    pending = draft["interaction"]
                    users["host_manager" if reverse else "manager"][REPORT].rpc(
                        "respond",
                        request_id=rid,
                        command_id=uid(),
                        interaction_id=pending["interaction_id"],
                        revision=pending["revision"],
                        action="approve",
                        answer={"reason": "Verified handoff"},
                        sha256=pending["data"]["sha256"],
                    )
                final = audit(caller, rid, out, label, "completed")
                website(
                    "view",
                    id=rid,
                    user="owner" if reverse else "alice",
                    state="completed",
                    reopen=True,
                    final=True,
                    shot=label + "-delivery",
                    files=[
                        [final["result"]["workbook_file_id"], label + ".xlsx"],
                        [final["result"]["detail_file_id"], label + ".json"],
                    ],
                )
                verify(out, label, final, [reviewer, approver])
                if reverse:
                    internal("result", label, id=rid)
                verify(out, label, final, [reviewer, approver])
                passed(label, rid)

        if args.case != "handoff":
            external = website(
                "submit", day="2026-04-04", interactive=True, reopen=True, close=True
            )["id"]
            wait(alice, external, ["waiting_interaction"])
            internal("cancel", "workbench-cancel", id=external)
            audit(alice, external, out, "workbench-cancel", "cancelled")
            passed("workbench-cancel", external)
            local = internal("submit", "workbench-submission", day="2026-04-05")["id"]
            website("cancel", id=local, user="owner", reopen=True, close=True)
            audit(owner, local, out, "website-cancel", "cancelled")
            passed("website-cancel", local)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--host", type=Path, default=ROOT / "target/release/devdesk-host"
    )
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--generator", type=Path, default=REPORT_GENERATOR)
    parser.add_argument("--web", type=Path, default=ROOT / "web/dist/core")
    parser.add_argument(
        "--out", type=Path, default=ROOT / "review/domain-services/handoff"
    )
    parser.add_argument("--case", choices=["handoff", "cancel", "all"], default="all")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            sys.executable,
            args.generator,
            out / "samples",
        ],
        check=True,
    )
    for key in ("DEVDESK_VERIFY_ACCESS_TOKEN", "DEVDESK_TEST_SESSION_COOKIE"):
        os.environ.pop(key, None)
    with tempfile.TemporaryDirectory(prefix="service-handoff-") as tmp:
        process, origin = start(
            args.host.resolve(), Path(tmp) / "dataset", args.web.resolve(), out
        )
        try:
            admin = Client(origin, timeout=90)
            target = activate(admin, args.report.resolve(), REPORT)
            acceptance(args, admin, target)
        finally:
            stop(process)


if __name__ == "__main__":
    main()
