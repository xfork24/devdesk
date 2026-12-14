"""Check the exact managed build and isolated trial interfaces without user credentials."""

import argparse
import base64
import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from openpyxl import load_workbook
from report_materials import ROOT, Reports, digest, excel, material
from report_samples import generator


def discrepancies(run, batch, target, build):
    # All answers are prepared from public examples, never from the tested report.
    day, _, _, expected, _ = generator.CASES["public"]
    source = target / "independent.xlsx"
    generator.workbook(source, "日报", [[day], generator.COLUMNS, *expected], header=2)
    baseline = source.read_bytes()

    def inject(mutate):
        doc = load_workbook(io.BytesIO(baseline))
        mutate(doc, doc.active)
        raw = io.BytesIO()
        doc.save(raw)
        return material("private-answer.xlsx", raw.getvalue())

    edits = {
        "wrong-quantity": (lambda _, s: s.__setitem__("C3", 8765432), "工作表 1!C3"),
        "formula": (lambda _, s: s.__setitem__("E3", "=8765432"), "工作表 1!E3"),
        "precision": (
            lambda _, s: setattr(s["E3"], "number_format", "0.000"),
            "工作表 1!E3",
        ),
        "hidden-row": (
            lambda _, s: setattr(s.row_dimensions[3], "hidden", True),
            "工作表 1",
        ),
        "hidden-column": (
            lambda _, s: setattr(s.column_dimensions["C"], "hidden", True),
            "工作表 1",
        ),
        "print-range": (lambda _, s: setattr(s, "print_area", "A1:D3"), "工作表 1"),
        "extra-sheet": (lambda doc, _: doc.create_sheet("private-answer"), ""),
    }

    def rejected(case, code, location, **replacement):
        reply = run(**replacement)
        assert reply.get("ok") is False and "result" not in reply, (case, list(reply))
        details = reply["error"]
        assert details["code"] == code and details["location"].startswith(location), (
            case,
            details,
        )
        assert "8765432" not in str(reply) and "private-answer" not in str(reply)
        print("PASS", case, details, flush=True)

    for case, (mutation, location) in edits.items():
        rejected(case, "holdout_difference", location, expected=inject(mutation))

    # A drifted runtime must fail before launch. The signed archive is unchanged.
    files = {**build["runtime_files"], "verify.py": "0" * 64}
    rejected(
        "runtime-drift",
        "trial_drift",
        "verify.py",
        manifest={**build, "runtime_files": files},
    )
    for name, index, invalid in [
        ("wrong-day", 3, "2026-12-15"),
        ("unit", 4, "kg"),
        ("untrusted-formula", 2, "=8765432"),
    ]:
        rows = [row[:] for row in batch.rows]
        rows[1][index] = invalid
        files = [excel("工程量", rows), batch.request["materials"][1]]
        rejected(name, "trial_failed", "render", materials=files)

    # A known correct independent result must remain admissible after all failures.
    fresh = run(expected=material("private-answer.xlsx", baseline))
    assert fresh["ok"], fresh.get("error")
    result = fresh["result"]["trial"]
    assert (
        result["comparison"]["verified"] and result["comparison"]["checked_cells"] == 11
    )
    assert result["archive_sha256"] == build["archive_sha256"]
    print(
        "PASS same signed archive produced verified independent output after negative trials",
        result["execution_id"],
        flush=True,
    )


def check_batches(result, batch, build):
    proof = result["trial"]
    evidence = result["batch_evidence"]
    assert set(evidence) == {"wrong_day", "corrected", "resubmitted"}
    assert len({r["execution_id"] for r in evidence.values()}) == 3
    assert len({r["owner_id"] for r in evidence.values()}) == 3
    for name, row in evidence.items():
        assert row["case"] == name and row["source"] == "isolated_host_rpc"
        assert row["archive_sha256"] == build["archive_sha256"]
        assert row["plan_digest"] == build["plan_digest"]
        assert row["project_id"] == proof["project_id"]
        assert row["input_digests"] == [f["sha256"] for f in batch.request["materials"]]
        assert [s["execution_id"] for s in row["starts"]] == [row["execution_id"]] * 2
        assert {h["instance_id"] for h in row["history"]} == {row["execution_id"]}
        if name == "wrong_day":
            assert row["day"] != batch.day and row["status"] == "failed", (
                row["day"], batch.day, row["status"], [s["status"] for s in row["steps"]]
            )
            assert not row["workbooks"] and not row["steps"][-1]["outputs"]
            assert "业务日期" in row["steps"][-1]["reason"]
        else:
            assert row["day"] == batch.day and row["status"] == "completed"
            assert row["revision"] == (1 if name == "corrected" else 2)
            (book,) = row["workbooks"]
            assert book["origin"]["root_id"] == row["execution_id"]
            assert book["sha256"] == proof["artifact_sha256"]
    assert evidence["corrected"]["execution_id"] == proof["execution_id"]
    latest = evidence["resubmitted"]
    for case, key in [("corrected", "previous"), ("resubmitted", "current")]:
        retrieved = latest[key + "_download"]
        book = evidence[case]["workbooks"][0]
        assert retrieved["workbook_id"] == book["id"]
        assert retrieved["material_id"] == book["material_id"]
        assert retrieved["sha256"] == book["sha256"]


def check(host, sdk, target, negative=False, large_web=None, batch_output=None):
    env = {
        "DEVDESK_PYTHON": sys.executable,
        "PATH": os.environ["PATH"],
        "HOME": str(target),
        "LANG": "en_US.UTF-8",
    }
    if "DEVDESK_TRIAL_WEB" in os.environ:
        for key in ("DEVDESK_TRIAL_WEB","DEVDESK_TRIAL_PLAYWRIGHT","DEVDESK_TRIAL_BROWSER_BIN","DEVDESK_TRIAL_ROWS"):
            env[key] = os.environ[key]
    cli = ["node", str(sdk / "cli/devdesk-domain.mjs")]
    archive, manifest = target / "candidate.zip", target / "manifest.json"
    secret, public = target / "transient.pem", target / "transient.pub"
    subprocess.run(
        [*cli, "keygen", "--out-private", secret, "--out-public", public],
        cwd=target,
        env=env,
        check=True,
        capture_output=True,
    )
    subprocess.run(
        [
            *cli,
            "build-report",
            ROOT / "tests/fixtures/domain-models/report-plan.json",
            "--out",
            archive,
            "--manifest",
            manifest,
            "--sign-key",
            secret,
            "--key-id",
            "trial",
            "--publisher",
            "Test",
        ],
        cwd=target,
        env=env,
        check=True,
    )
    secret.unlink()
    batch = Reports()
    batch.setUp()
    build = json.loads(manifest.read_text())
    assert build["signed"] and digest(archive.read_bytes()) == build["archive_sha256"]

    def run(**args):
        payload = {
            "archive": str(archive),
            "host": str(host),
            "plan": batch.plan,
            "day": batch.day,
            "materials": batch.request["materials"],
            "manifest": build,
            **args,
        }
        response = subprocess.run(
            [sys.executable, "-E", "-B", sdk / "lib/materials/trial.py"],
            input=json.dumps(payload).encode(),
            capture_output=True,
            env=env,
            check=True,
            cwd=target,
            timeout=300 if env.get("DEVDESK_TRIAL_WEB") else 90,
        )
        if response.stderr:
            print(response.stderr.decode(errors="replace")[-1600:], file=sys.stderr)
        return json.loads(response.stdout)

    if large_web:
        from report_large import check_large

        check_large(run, host, large_web.resolve(), target, archive, build, batch.plan)
        return
    if negative:
        discrepancies(run, batch, target, build)
        return

    basic = run()
    assert basic["ok"], basic.get("error")
    result = basic["result"]
    assert "batch_evidence" not in result
    trial = result["trial"]
    assert trial["signature"] == "self_signed"
    assert digest(base64.b64decode(result["output_base64"])) == trial["artifact_sha256"]
    assert trial["archive_sha256"] == build["archive_sha256"]
    assert trial["origin"]["root_id"] == trial["execution_id"]
    assert result["samples"][0]["values"] == ["一", "A", "30", "12", "2.50"]
    trusted = run(
        batch_evidence=True,
        trust={
            "key_id": "trial",
            "publisher": "Test",
            "public_key": public.read_text().strip(),
        },
    )
    assert trusted["ok"], trusted.get("error")
    check_batches(trusted["result"], batch, build)
    latest = trusted["result"]["batch_evidence"]["resubmitted"]
    if env.get("DEVDESK_TRIAL_WEB"):
        expected = int(env["DEVDESK_TRIAL_ROWS"])
        web = latest["web"]
        assert web["rows"] == expected and web["source"] == "isolated_host_browser"
        assert web["original_download"] == trusted["result"]["sha256"]
        assert web["retained_revisions"] == [1, 3, 4]
        assert web["current_after_rejection"] == 4
        before, after, failed = web["results"]
        assert before["totals"] == [str(expected * 7), str(expected * 8)]
        assert after["totals"] == [str((expected + 1) * 7), str(expected * 8)]
        assert before["verified"] and after["verified"]
        for item in (before, after):
            if expected >= 2:
                assert item["rounding_probe"] == {
                    "left": 1, "right": 8, "cell": "E3", "value": 0.13,
                    "format": "0.00", "rounding": "half_up",
                }
            else:
                assert "rounding_probe" not in item
        assert failed["rejected"] == "业务日期与报表日不一致" and "sha256" not in failed
        assert {r["case"] for r in web["rpc_rejections"] if r["outputs"] == 0} == {
            "missing", "formula", "negative", "hidden", "column", "empty", "unit", "unpaired", "zero"
        }
    else:
        assert "web" not in latest
    forbidden = run(batch_evidence=True, expected={"name": "private-answer.xlsx"})
    assert not forbidden["ok"] and "result" not in forbidden
    assert "留验" in forbidden["error"]["message"]
    if batch_output:
        with batch_output.open("x") as f:
            json.dump(
                {
                    "result": trusted["result"],
                    "request": batch.request,
                    "manifest": build,
                },
                f,
                ensure_ascii=False,
                indent=2,
            )
    proof = trusted["result"]["trial"]
    assert proof["signature"] == "trusted"
    assert (
        proof["project_id"] != trial["project_id"]
        and proof["artifact_sha256"] == trial["artifact_sha256"]
    )
    stale = run(manifest={**build, "archive_sha256": "0" * 64})
    assert not stale["ok"] and stale["error"]["code"] == "trial_drift"
    print(
        json.dumps(
            {
                "signed_trial": trial,
                "trusted_execution": proof["execution_id"],
                "drift": stale["error"]["code"],
            },
            ensure_ascii=False,
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, default=ROOT / "sdk/domain")
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument("--discrepancies", action="store_true")
    scenario.add_argument(
        "--batch-output",
        type=Path,
        help="Synthetic fixture for the Host batch receipt test",
    )
    scenario.add_argument(
        "--large-web", type=Path, help="Built Web Core for the large iframe case"
    )
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="devdesk-sdk-trial-") as root:
        check(
            args.host.resolve(),
            args.sdk.resolve(),
            Path(root),
            args.discrepancies,
            args.large_web,
            args.batch_output,
        )
