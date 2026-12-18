"""Observe and verify the software team hired by the real onboarding workflow.

This command has no issue, dispatch or handoff operation. The onboarding
actors must delegate, choose the package and acknowledge it themselves.
"""

import argparse
import os
import subprocess
from pathlib import Path

import engineering_approval
import engineering_evidence_run
import engineering_trial as trial
import joint_service

setup_onboarding_v2 = joint_service.setup_onboarding_v2


def main():
    if not __debug__:
        raise RuntimeError("Trial requires Python assertions")
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "task",
        choices=(
            "observe",
            "review",
            "approve",
            "candidate",
            "audit",
            *joint_service.TASKS,
        ),
    )
    parser.add_argument("--token")
    parser.add_argument("--opinion")
    parser.add_argument("--acknowledgements", type=Path)
    joint_service.add_arguments(parser)
    args = parser.parse_args()
    if args.task in joint_service.TASKS:
        return joint_service.run(args)
    root = trial.ROOT / "target/domain-onboarding/joint-live"
    assert root.stat().st_mode & 0o077 == 0
    trial.OUTPUT = root
    trial.HOST = root / "host"
    trial.TARGET = root / "target.json"
    case = trial.load(trial.HOST / "case.json")
    target = trial.load(trial.TARGET)
    assert case["data"]["destination"] == target["project_id"]
    trial.write(root / "sender.json", case["scope"])
    trial.write(root / "launch.json", {"execution_id": case["root"]})
    client = trial.connect()
    trial.observe(client)
    if args.task == "observe":
        return
    ticket = trial.current_ticket()["value"]
    assert ticket["root"] == case["root"] and ticket["request"]["entry"] == trial.ENTRY
    assert ticket["request"]["destination"] == target["project_id"]
    data = ticket["request"]["data"]
    assert (
        data["acceptance"].strip()
        and data["request_revision"] == ticket["request"]["revision"]
    )
    assert {x["sha256"] for x in data["materials"]} == {
        x["sha256"] for x in case["data"]["materials"]
    }
    assert all(x["purpose"] == "input" for x in data["materials"])
    if args.task in ("review", "approve"):
        return engineering_approval.run(args)
    if (root / "baseline-registration.log").exists():
        baseline = trial.load(root / "discovery.json")["revision"]
        trial.write(
            root / "registration-fix.json",
            {
                "base": baseline,
                "proof": "baseline-registration.log",
                "revision": subprocess.check_output(
                    ["git", "-C", root / "seed", "rev-parse", "HEAD"], text=True
                ).strip(),
            },
        )
    args.candidate = args.task == "candidate"
    args.review_digest = None
    engineering_evidence_run.audit(args)


if __name__ == "__main__":
    main()
