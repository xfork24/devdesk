"""Cross-request publication, replay, access and recovery checks on a temporary dataset."""

import argparse
import hashlib
import io
import json
import sqlite3
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from openpyxl import load_workbook
from domain_services import (
    ROOT,
    REPORT,
    activate,
    grants,
    start,
    stop,
    uid,
    Client,
    wait,
    rejected,
    audit,
    write,
)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--host", type=Path, required=True)
    p.add_argument("--report", type=Path, required=True)
    p.add_argument(
        "--generator",
        type=Path,
        default=ROOT.parent / "chec-integration-test/authoring/service_samples.py",
    )
    p.add_argument("--size", type=int, default=150)
    args = p.parse_args()
    out = args.out.resolve()
    out.mkdir(exist_ok=True, parents=True)
    samples = out / "samples"
    subprocess.run(
        [sys.executable, args.generator, samples, "--count", str(args.size)], check=True
    )
    expected = json.loads((samples / "expected.json").read_text())["pages"]
    with tempfile.TemporaryDirectory() as tmp:
        data = Path(tmp) / "data"
        process, address = start(args.host.resolve(), data, None, out)
        ledger = data / "core/domain-services.sqlite3"
        try:
            admin = Client(address, timeout=90)
            scope = activate(admin, args.report, REPORT)
            users = grants(admin, {REPORT: scope})
            alice, editor, manager = [
                users[k][REPORT] for k in ("alice", "editor", "manager")
            ]
            ids = [
                alice.upload(
                    "record.png", (samples / item["path"]).read_bytes(), uid()
                )["file_id"]
                for item in expected
            ]

            def trigger(day, n=1, interactive=True):
                return alice.rpc(
                    "submit",
                    request_key=uid(),
                    input={"day": day},
                    files=ids[:n],
                    **({"interaction_mode": "interactive"} if interactive else {}),
                )["request_id"]

            def decide(person, rid, action):
                i = wait(alice, rid, ["waiting_interaction"], 180)["interaction"]
                args = dict(
                    request_id=rid,
                    command_id=uid(),
                    revision=i["revision"],
                    interaction_id=i["interaction_id"],
                    action=action,
                    answer={"changes": []} if action == "confirm" else {},
                    sha256=i["data"].get("sha256"),
                )
                result = person.rpc("respond", **args)
                assert result == person.rpc("respond", **args)
                return result

            def until(rid, condition, timeout=180):
                limit = time.monotonic() + timeout
                with sqlite3.connect(ledger.as_uri() + "?mode=ro", uri=True) as db:
                    while True:
                        snap = json.loads(
                            db.execute(
                                "SELECT body FROM requests WHERE id=?", (rid,)
                            ).fetchone()[0]
                        )
                        if condition(snap):
                            return snap
                        if (
                            snap["status"]
                            in ("completed", "failed", "blocked", "cancelled")
                            or time.monotonic() > limit
                        ):
                            raise AssertionError(
                                (
                                    rid,
                                    snap["status"],
                                    snap.get("error"),
                                    snap.get("progress"),
                                )
                            )
                        time.sleep(0.025 if timeout <= 180 else 0.5)

            # No traffic to the Host between restart and terminal receipt.
            payload = dict(
                request_key=uid(), input={"day": "2026-02-01"}, files=ids[:17]
            )
            with ThreadPoolExecutor(max_workers=6) as pool:
                receipts = list(
                    pool.map(lambda _: alice.rpc("submit", **payload), range(6))
                )
            assert all(v == receipts[0] for v in receipts)
            rid = receipts[0]["request_id"]
            rejected(
                lambda: alice.rpc("submit", **payload, interaction_mode="interactive")
            )
            rejected(lambda: alice.rpc("submit", **{**payload, "files": ids[:15]}))
            until(rid, lambda r: r.get("progress", {}).get("current", 0) >= 8)
            stop(process)
            (out / "host.log").rename(out / "before-restart.log")
            process, address = start(args.host.resolve(), data, None, out)
            for user in users.values():
                user[REPORT].origin = address
            until(rid, lambda r: r["status"] == "completed", timeout=360)
            assert (
                audit(alice, rid, out, "offline", "completed")["result"]["rows"] == 17
            )
            print("PASS A3 17-page replay and disconnected restart", flush=True)

            # The first publication commits. A concurrent submission must be reviewed again.
            one, two = [trigger("2026-02-02") for _ in range(2)]
            for item in [one, two]:
                decide(editor, item, "confirm")
                assert (
                    wait(alice, item, ["waiting_interaction"])["interaction"]["role"]
                    == "approver"
                )
            decide(manager, one, "approve")
            assert (
                audit(alice, one, out, "winner", "completed")["result"][
                    "publication_revision"
                ]
                == 1
            )
            decide(manager, two, "approve")
            conflict = wait(alice, two, ["waiting_interaction"])
            assert (
                conflict["interaction"]["conflict"]
                and conflict["interaction"]["role"] == "reviewer"
            )
            write(out, "conflict.json", conflict)
            alice.rpc("cancel", request_id=two, command_id=uid())
            audit(alice, two, out, "conflicted", "cancelled")
            print("PASS B3 same-day compare-and-swap", flush=True)

            # The read-only observer waits for an actual signature, before the service's final commit.
            approved = trigger("2026-02-03")
            decide(editor, approved, "confirm")
            decide(manager, approved, "approve")
            until(approved, lambda r: bool(r.get("signed")))
            alice.rpc("cancel", request_id=approved, command_id=uid())
            assert (
                audit(alice, approved, out, "cancel-signed", "cancelled")["decisions"][
                    -1
                ]["action"]
                == "approve"
            )
            print("PASS C4 signed cancellation", flush=True)

            # Fill the bounded executor, cancel the fifth while it is still queued.
            group = [trigger("2026-02-04", 17, False) for _ in range(5)]
            early = alice.rpc("cancel", request_id=group[-1], command_id=uid())
            assert early["progress"] is None
            for item in group[1:-1]:
                alice.rpc("cancel", request_id=item, command_id=uid())
            until(group[0], lambda r: r.get("progress", {}).get("current", 0) >= 8)
            alice.rpc("cancel", request_id=group[0], command_id=uid())
            for i, item in enumerate(group):
                audit(alice, item, out, "cancel-batch-" + str(i), "cancelled")
            print("PASS C1 C3 batch and queue cancellation", flush=True)

            admin = Client(address)
            grant = admin.call(
                "service.grant",
                **scope,
                source="site",
                subject="alice",
                role="requester",
            )
            from server import External

            temp = External(address, scope, grant["token"])
            assert temp.rpc("get", request_id=one)["status"] == "completed"
            admin.call("service.revoke", **scope, grant_id=grant["grant_id"])
            rejected(lambda: temp.rpc("get", request_id=one))
            rejected(lambda: temp.stream("events", request_id=one))
            rejected(lambda: alice.stream("events", request_id=one, cursor=1000000))
            print("PASS G4 G6 grant revocation and bad cursor", flush=True)

            large = trigger("2026-02-05", len(ids), False)
            until(large, lambda r: r["status"] == "completed", timeout=2500)
            final = audit(alice, large, out, "volume", "completed")
            assert final["result"]["field_count"] == len(ids) * 7
            with alice.stream(
                "file",
                request_id=large,
                file_id=final["result"]["workbook_file_id"],
                revision=1,
            ) as stream:
                book = stream.read()
                assert (
                    stream.headers["ETag"]
                    == '"' + hashlib.sha256(book).hexdigest() + '"'
                )
            (out / "volume.xlsx").write_bytes(book)
            rows = list(load_workbook(io.BytesIO(book)).active.values)[1:]
            assert len(rows) == len(ids)
            differences = [
                {"row": i + 2, "expected": spec["row"], "actual": list(row)}
                for i, (row, spec) in enumerate(zip(rows, expected))
                if list(row) != spec["row"]
            ]
            write(out, "differences.json", differences)
            print("S3 rows", len(rows), "OCR mismatches", len(differences), flush=True)
        finally:
            stop(process)


if __name__ == "__main__":
    main()
