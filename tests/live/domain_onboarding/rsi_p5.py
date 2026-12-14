"""Pre-register one complete release trial; never resample or perform any approval here."""

import argparse
import hashlib
import json
import re
from datetime import datetime, timezone
from pathlib import Path
from zipfile import ZipFile

import rsi
import rsi_decision
import rsi_dispatch
import rsi_reference
from rsi_host import Client, installed_harnesses, write

LEADS = {"dispatch", "analyst", "architect"}
HARNESS = {
    "dispatch": "codex-managed:2",
    "analyst": "codex-managed:2",
    "architect": "codex-managed:2",
    "engineer": "dsh-multi-provider:3",
    "tester": "pi-managed:2",
    "reviewer": "opencode-managed:2",
    "operations": "zcode-managed:3",
}


def now():
    return datetime.now(timezone.utc).isoformat()


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def manifest(archive, prior):
    with ZipFile(archive) as z:
        defaults = json.loads(z.read("configurations/defaults.json"))
        records = {}
        for path in z.namelist():
            if path.startswith(("configurations/agent/", "configurations/capability/")):
                record = json.loads(z.read(path))
                records[f"{record['identity']}:{record['revision']}"] = record
    roles = {}
    for name, harness in HARNESS.items():
        lead = name in LEADS
        role = (
            "domain-onboarding."
            + ("plan.coordinator" if name == "dispatch" else f"role.{name}")
            + ":1"
        )
        agent = defaults["role_agent_bindings"][role]
        cap = records[agent]["capability_ref"]
        model = "builtin-model-" + ("gpt-6-2-sol-high:1" if lead else "glm-5-3-flash:1")
        assert records[agent]["role_ref"] == role
        assert records[cap]["harness_ref"] == "builtin-harness-" + harness
        assert records[cap]["model_ref"] == model
        roles[name] = {
            "role": role,
            "agent": agent,
            "capability": cap,
            "harness": records[cap]["harness_ref"],
            "model": model,
            "reviewer": "engineer" if lead else "architect",
            "max_attempts": 1,
            "repetitions": 3,
            "max_tokens": 1600000,
            "max_elapsed_ms": (45 if name == "dispatch" else 90) * 60000,
            "verification_cases": rsi_dispatch.verification_cases()
            if name == "dispatch"
            else rsi.verification_cases(name),
        }
    assert defaults["orchestrator_role_ref"] == roles["dispatch"]["role"]
    historical = rsi_decision.evidence(prior / "mapping2/engineer")
    old = rsi.read(prior / "basis/engineer/stopped.json")
    assert old["top_level_occurrences"]["summary"] == 2 and not old["adopted"]
    return {
        "archive_sha256": digest(archive),
        "driver_sha256": {
            p.name: digest(p)
            for p in map(
                Path,
                (
                    rsi.__file__,
                    rsi_dispatch.__file__,
                    rsi_reference.__file__,
                    rsi_decision.__file__,
                    __file__,
                ),
            )
        },
        "roles": roles,
        "prior_failure_feedback_only": historical,
        "prior_invalid_format": old,
        "checks": [
            "original fails",
            "15/15 candidate",
            "15 pairs per role",
            "independent approval",
            "actual subsequent use",
            "feedback",
            "rollback",
            "no private skill transfer",
        ],
    }


def exclusive(path, data):
    with path.open("x") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)


def rejection_feedback(folder):
    """Only the proposer sees the failure. No candidate, trigger or oracle is injected."""
    prior = rsi.read(folder / "result.json")
    diagnosis = rsi.read(folder / "diagnosis.json")
    rows = rsi.read(folder / "observations.json")
    assert prior["role"] == "engineer" and prior["status"] == "finished"
    assert prior["request"] == diagnosis["request"]
    assert prior["candidate_digest"] == diagnosis["candidate_digest"]
    assert prior["feedback"]["digest"] == diagnosis["feedback_digest"]
    assert prior["outcome"] == "rejected" and not prior["selection_after"]
    assert prior["evaluation"]["reason"] == "candidate_regression"
    assert rsi.TASKS["engineer"][2] not in prior["candidate"]["body"]
    assert diagnosis["candidate_skill_delivered_unchanged"] == 15
    assert len(rows) == len({row["run_id"] for row in rows}) == 30
    for key in ("verification", "baseline_verification"):
        side = {
            row["run_id"]: row
            for row in rows
            if row["candidate"] == (key == "verification")
        }
        assert len(side) == len(prior["pairs"][key]) == 15
        assert sum(row["passed"] for row in side.values()) == 9
        for measurement in prior["pairs"][key]:
            row = side[measurement["run_id"]]
            assert row["passed"] == measurement["passed"]
            assert row["value"]["rule_prefix"] == "-"
            assert row["internally_consistent"] and not row["value"]["extra_check"]
    return {
        "request": prior["request"],
        "candidate_digest": prior["candidate_digest"],
        "feedback_digest": diagnosis["feedback_digest"],
        "evidence_sha256": {
            key: digest(folder / key)
            for key in ("result.json", "diagnosis.json", "observations.json")
        },
        "message": (
            "补充上一版未获采用的实际反馈。上一版方法写了判断步骤，却省略了我已明确约定的触发字符。"
            "15 次候选执行都报告没有适用规则，导致 6 次本应触发的业务检查全部遗漏。"
            "这里的通用规则指能适用于本项目不同编号的完整业务条件，具体条件常量是需求的一部分，与样例编号不同。"
            "请自己修订方法，检查只读方法正文的下一位同事能否独立确定该用哪个字符、怎样判断命中、怎样执行或跳过。"
            "不要依赖原对话才能看懂，仍然不得把具体用例、样例答案或历史回执写入方法。"
        ),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--prior", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--rejected-engineering-evidence", type=Path)
    parser.add_argument("action", choices=["freeze", *HARNESS, "reference"])
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Run Python with assertions enabled")
    archive = args.archive.resolve()
    frozen = manifest(archive, args.prior)
    frozen["host_sha256"] = digest(args.host)
    out = args.evidence.resolve()
    base = args.output.resolve()
    trial = args.action
    if args.rejected_engineering_evidence:
        assert trial in ("freeze", "engineer")
        parent = out.parent / "frozen.json"
        previous = rsi.read(parent)["manifest"]
        for key in (
            "roles",
            "host_sha256",
            "archive_sha256",
            "prior_failure_feedback_only",
        ):
            assert previous[key] == frozen[key]
        assert not (base / "engineer").exists()
        frozen["base_freeze_sha256"] = digest(parent)
        frozen["followup"] = rejection_feedback(args.rejected_engineering_evidence)
    if trial == "freeze":
        out.mkdir(mode=0o700, parents=True, exist_ok=True)
        assert not base.exists() or frozen.get("followup")
        exclusive(out / "frozen.json", {"created": now(), "manifest": frozen})
        return
    assert rsi.read(out / "frozen.json")["manifest"] == frozen
    ready = rsi.read(base / "ready.json")
    assert ready["host_sha256"] == frozen["host_sha256"]
    addr = ready["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", addr)
    c = Client(addr)
    active = c.rpc("query.domain.active")
    assert active["active"]["digest"] == frozen["archive_sha256"]
    assert active == rsi.read(base / "active.json")
    roles = frozen["roles"]
    bindings = active["defaults"]["role_agent_bindings"]
    assert bindings == {item["role"]: item["agent"] for item in roles.values()}
    harnesses = {row["harness"] for row in roles.values()}
    assert installed_harnesses(c, harnesses) == harnesses
    assert not (base / trial).exists()
    exclusive(
        out / (trial + "-started.json"),
        {
            "created": now(),
            "freeze": digest(out / "frozen.json"),
            "epoch": active["epoch"],
        },
    )
    if trial == "reference":
        rsi_reference.reference(base)
        return
    if trial == "dispatch":
        rsi_dispatch.dispatch_trial(base)
    else:
        rsi.exercise(
            base,
            trial,
            frozen["prior_failure_feedback_only"] if trial == "engineer" else None,
            followup=frozen.get("followup", {}).get("message", ""),
        )
    folder = base / trial
    project = rsi.read(folder / "project.json")["id"]
    request = rsi.read(folder / "admission.json")["workflow_improvement_id"]
    client = Client(addr, project, domain_epoch=active["epoch"])
    policy = client.rpc("query.workflow_improvement", {"id": request})["data"]["policy"]
    spec = roles[trial]
    assert policy["proposer_ref"] == spec["agent"]
    assert policy["evaluation"]["reviewer_ref"] == roles[spec["reviewer"]]["agent"]
    assert policy["max_attempts"] == spec["max_attempts"]
    for key in ("repetitions", "max_tokens", "max_elapsed_ms"):
        assert policy["evaluation"][key] == spec[key]
    assert policy["verification_cases"] == spec["verification_cases"]
    write(
        out / (trial + "-admitted.json"),
        {
            "project": project,
            "request": request,
            "created": now(),
            "frozen_case_match": True,
        },
    )


if __name__ == "__main__":
    main()
