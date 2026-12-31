"""Compare fixed and planned report execution using only a scripted controller."""

import argparse
import base64
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from zipfile import ZipFile

from openpyxl import load_workbook
from report_materials import ROOT, Reports, digest, excel


def prepare(out):
    batch = Reports()
    batch.setUp()
    for book in [excel("工程量", batch.rows), excel("人工", batch.hours)]:
        (out / book["name"]).write_bytes(base64.b64decode(book["content_base64"]))
    (out / "plan.json").write_text(json.dumps(batch.plan, ensure_ascii=False))
    subprocess.run(
        [
            "node",
            ROOT / "sdk/domain/cli/devdesk-domain.mjs",
            "build-report",
            out / "plan.json",
            "--mode",
            "agent-auto",
            "--out",
            out / "daily.zip",
            "--manifest",
            out / "build.json",
        ],
        check=True,
        cwd=out,
        env={
            "PATH": os.environ["PATH"],
            "HOME": str(out),
            "DEVDESK_PYTHON": sys.executable,
        },
    )


def check(out):
    result = json.loads((out / "evidence.json").read_text())
    with ZipFile(out / "daily.zip") as archive:
        ui = archive.read("ui/web/reports.mjs").decode()
        assert "mode = configured.data.orchestration?.mode" in ui
        assert "mode = history[0].data.orchestration?.mode ?? mode" in ui
        assert '(mode ?? report.selection.orchestration?.mode) === "agent-auto"' in ui
    baseline = result["preview"]
    assert "output" not in baseline
    assert result["note"]["name"] == "说明.txt"
    assert [failure["context"][0]["details"] for failure in result["bad_day"]] == [
        {
            "code": "needs_input",
            "location": "工程量.xlsx / 工程量!D2",
            "message": "业务日期与报表日不一致",
        }
    ] * 2
    assert (
        baseline["plan_digest"]
        == json.loads((out / "build.json").read_text())["plan_digest"]
    )
    assert baseline["samples"][0]["values"] == ["一", "A", "30", "12", "2.50"]
    for mode in ["rust", "agent-workflow", "agent-auto"]:
        proof = result[mode]
        assert proof["standard"] == "construction-daily.standard:1"
        assert proof["workflow"] == "construction-daily.generate:1"
        assert proof["input"] == result["rust"]["input"]
        assert proof["executor"] == result["rust"]["executor"]
        assert proof["role_agent_bindings"] == result["rust"]["role_agent_bindings"]
        assert proof["entity"] in proof["configuration"]
        assert proof["origin"]["root_id"] == proof["root"]
        assert proof["origin"]["owner_id"] == proof["entity"]
        assert proof["origin"]["producer"]["call_id"] == proof["step"]["tool_call_id"]
        assert proof["origin"]["output_id"] == proof["step"]["outputs"]["result"]
        assert proof["mode"] == mode
        if mode != "rust":
            assert "原产物" in proof["forged_output"]["error"]["message"]
        if mode == "agent-auto":
            assert "遗漏必需步骤" in proof["omission"]["error"]["message"]
        assert len(proof["reject"]) == 7 and all(
            item["code"] for item in proof["reject"].values()
        )
        assert proof["origin"]["producer"]["kind"] == "platform"
        report = proof["result"]
        assert report["verified"] and report["plan_digest"] == baseline["plan_digest"]
        assert report["samples"] == baseline["samples"]
        book = out / (mode + ".xlsx")
        assert digest(book.read_bytes()) == report["sha256"]
        sheet = load_workbook(book, data_only=True).active
        assert sheet.title == "日报"
        assert [cell.value for cell in sheet[3]] == ["一", "A", 30, 12, 2.5]
    assert (
        len(
            {result[key]["result"]["sha256"] for key in ["rust", "agent-workflow", "agent-auto"]}
        )
        == 1
    )
    print("PASS", out / "evidence.json", baseline["plan_digest"])


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization to enable evidence checks")
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path)
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument("--prepare-only", action="store_true")
    actions.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    parent = ROOT / "target/domain-onboarding"
    parent.mkdir(parents=True, exist_ok=True)
    out = (
        args.output.resolve()
        if args.output
        else Path(tempfile.mkdtemp(dir=parent, prefix="report-dispatch-"))
    )
    if not args.verify_only:
        out.mkdir(mode=0o700, exist_ok=True)
        prepare(out)
        if args.prepare_only:
            sys.exit(0)
        env = {
            **{k: v for k, v in os.environ.items() if not k.startswith("DEVDESK_")},
            "DEVDESK_TEST_REPORT_DISPATCH": str(out),
            "DEVDESK_PYTHON": sys.executable,
            "DEVDESK_SDK": str(ROOT / "sdk/domain"),
        }
        subprocess.run(
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "devdesk-host",
                "--bin",
                "devdesk-host",
                "report_dispatch_same_entity",
                "--",
                "--ignored",
                "--nocapture",
            ],
            cwd=ROOT,
            check=True,
            env=env,
        )
    check(out)
