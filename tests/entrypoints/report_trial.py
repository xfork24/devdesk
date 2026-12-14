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


def check(host, sdk, target, negative=False, large_web=None):
    env = {
        "DEVDESK_PYTHON": sys.executable,
        "PATH": os.environ["PATH"],
        "HOME": str(target),
        "LANG": "en_US.UTF-8",
    }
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
            timeout=90,
        )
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
    trial = result["trial"]
    assert trial["signature"] == "self_signed"
    assert digest(base64.b64decode(result["output_base64"])) == trial["artifact_sha256"]
    assert trial["archive_sha256"] == build["archive_sha256"]
    assert trial["origin"]["root_id"] == trial["execution_id"]
    assert result["samples"][0]["values"] == ["一", "A", "30", "12", "2.50"]
    trusted = run(
        trust={
            "key_id": "trial",
            "publisher": "Test",
            "public_key": public.read_text().strip(),
        }
    )
    assert trusted["ok"], trusted.get("error")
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
        )
