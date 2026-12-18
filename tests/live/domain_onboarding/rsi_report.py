"""Project only non-secret fields from a registered trial and its metered model calls."""

import argparse
from pathlib import Path

from rsi import Client, read, write
from rsi_accounting import account
from rsi_p5 import HARNESS, LEADS, digest, now


def receipt(out, name, ev):
    private = out / name
    public = ev / name
    public.mkdir(mode=0o700, exist_ok=True)
    registered = read(ev / "frozen.json")["manifest"]
    starts = read(ev / (name + "-started.json"))
    assert starts["freeze"] == digest(ev / "frozen.json")
    ready = read(out / "ready.json")
    assert ready["host_sha256"] == registered["host_sha256"]
    active = read(out / "active.json")
    assert active["active"]["digest"] == registered["archive_sha256"]
    project = read(private / "project.json")["id"]
    c = Client(ready["url"], project, domain_epoch=active["epoch"])
    requested = registered["roles"][name]
    chosen = read(private / "selection.json")
    assert chosen["immutable"] and chosen["data"]["role_agent_bindings"] == {
        requested["role"]: requested["agent"]
    }
    usage = account(c, onboarding_root=out)
    write(public / "usage.json", usage)
    mismatches = {}
    for sid, session in usage["sessions"].items():
        [key] = [
            k
            for k, item in registered["roles"].items()
            if item["role"] == session["role_ref"]
        ]
        expected = registered["roles"][key]
        provider = session["installation"]["provider"]
        issues = session["mismatches"].copy()
        if session["harness_ref"] != expected["harness"]:
            issues.append("harness_ref")
        lead = key in LEADS
        if session["model_revision_id"] != expected["model"] or session["model"] != (
            "gpt-6.2-sol" if lead else "glm-5.3-flash"
        ):
            issues.append("model")
        if lead and (
            provider != "codex"
            or session["provider"] != "openai"
            or session["effort"] != "high"
        ):
            issues.append("lead_profile")
        if (
            not lead
            and session["provider"]
            != ("" if provider == "dsh" else provider + "-") + "zai-coding-cn"
        ):
            issues.append("provider")
        if issues:
            mismatches[sid] = issues
    request = read(private / "admission.json")["workflow_improvement_id"]
    state = c.rpc("query.workflow_improvement", {"id": request})["data"]
    assert state["policy"]["verification_cases"] == requested["verification_cases"]
    assert state["policy"]["proposer_ref"] == requested["agent"]
    assert (
        state["policy"]["evaluation"]["reviewer_ref"]
        == registered["roles"][requested["reviewer"]]["agent"]
    )
    pairs = {}
    for group in ("baseline_verification", "verification"):
        samples = state.get(group, [])
        pairs[group] = [row["measurement"] for row in samples]
    approval = state.get("independent_review") or {}
    result = {
        "recorded_at": now(),
        "started": starts,
        "project": project,
        "selection": chosen["id"],
        "role": name,
        "binding": {
            key: requested[key]
            for key in ("role", "agent", "capability", "model", "harness")
        },
        "request": request,
        "attempt": state.get("attempt"),
        "candidate_digest": state.get("candidate_digest"),
        "status": state["status"],
        "outcome": state.get("outcome"),
        "reason": state.get("reason"),
        "candidate": state.get("candidate"),
        "proposal": state.get("proposal_output"),
        "pairs": pairs,
        "evaluation": state.get("evaluation_report"),
        "review": approval.get("receipt"),
        "review_output": approval.get("output"),
        "selection_after": (state.get("adoption") or {}).get("selection_id"),
        "post_use_run": (state.get("use_receipt") or {}).get("run_id"),
        "feedback": state.get("feedback_output"),
        "verification_digest": state.get("verification_digest"),
        "totals": usage["totals"],
        "mismatches": mismatches,
    }
    if (private / "verified.json").exists():
        verified = read(private / "verified.json")
        assert (
            verified["candidate_digest"] == result["candidate_digest"]
            and verified["request"] == request
        )
        result["verified"] = verified
    for key in (
        "observations",
        "protected",
        "bindings",
        "feedback_outputs",
        "used_outputs",
        "restored_outputs",
        "decision",
        "rollback",
    ):
        path = private / (key + ".json")
        if path.exists():
            if key.endswith("_outputs"):
                [v] = read(path)["outputs"]
                value = {"id": v["id"], "value": v["data"]["value"]}
            elif key in ("decision", "rollback"):
                value = {
                    k: v
                    for k, v in read(path).items()
                    if k
                    in (
                        "candidate_digest",
                        "preview_digest",
                        "selection_id",
                        "request_id",
                        "decision",
                    )
                }
            else:
                value = read(path)
            write(public / (key + ".json"), value)
    write(public / "result.json", result)
    print(
        name,
        state["status"],
        state.get("outcome"),
        [sum(item["passed"] for item in group) for group in pairs.values()],
        usage["totals"]["known_tokens"],
        len(mismatches),
    )
    if mismatches:
        raise RuntimeError("Invocation differs from registered profile")
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--evidence", type=Path, required=True)
    p.add_argument("roles", nargs="+", choices=list(HARNESS))
    args = p.parse_args()
    if not __debug__:
        p.error("Verification requires Python assertions")
    for trial in args.roles:
        receipt(args.output.resolve(), trial, args.evidence.resolve())
