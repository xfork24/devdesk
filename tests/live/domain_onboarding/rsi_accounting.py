"""Read a complete Host accounting snapshot. Never export credentials or conversations."""

import argparse
import hashlib
import json
import re
from collections import Counter
from functools import cache
from pathlib import Path

from rsi_host import Client, write


def ledger(client):
    """Use Host cursor proofs and reconcile the returned rows with the unfiltered total."""
    page, turns, seen = {}, [], set()
    while True:
        previous = page.get("scope_totals")
        page = client.rpc(
            "query.sessions",
            {"view": "usage", "limit": 100, "cursor": page.get("next_cursor")},
        )
        if previous is not None and page["scope_totals"] != previous:
            raise ValueError("Usage snapshot changed")
        if page["project_id"] != client.project:
            raise ValueError("Ledger not scoped to the requested project")
        for turn in page["turns"]:
            if turn["turn_id"] in seen:
                raise ValueError("Duplicate turn")
            seen.add(turn["turn_id"])
            turns.append(turn)
        if not page.get("next_cursor"):
            break
        if not page["turns"]:
            raise ValueError("Cursor did not advance")
    totals = summarize(turns)
    for key, expected in page["scope_totals"].items():
        if totals[key] != expected:
            raise ValueError(f"Ledger projection differs from Host: {key}")
    return turns, totals


def summarize(turns):
    amounts = Counter()
    counts = Counter()
    reasons = Counter()
    observed = prices = 0
    for turn in turns:
        if turn["unknown_reason"]:
            reasons[turn["unknown_reason"]] += 1
        for call in turn["calls"]:
            if not call["valid"]:
                continue
            observed += 1
            counts.update(
                {
                    key: value
                    for key, value in call["usage"]["last"].items()
                    if value is not None
                }
            )
            if call["cost_micros"] is not None:
                prices += 1
                amounts[turn["pricing"]["currency"]] += call["cost_micros"]
    missing = sum(reasons.values())
    return {
        "turn_count": len(turns),
        "observed_calls": observed,
        "priced_calls": prices,
        "known_tokens": counts["totalTokens"],
        "input_tokens": counts["inputTokens"],
        "output_tokens": counts["outputTokens"],
        "cached_input_tokens": counts["cachedInputTokens"],
        "cache_write_input_tokens": counts["cacheWriteInputTokens"],
        "unknown_reasons": dict(reasons),
        "unknown_usage_turns": missing
        - reasons["price_unavailable"]
        - reasons["unpriced_counter"],
        "unknown_cost_turns": missing,
        "known_micros_by_currency": dict(amounts),
        "cost_micros_by_currency": dict(amounts) if not missing and turns else None,
    }


def account(client, *, onboarding_root=None):
    @cache
    def source(ref):
        [record] = client.rpc("query.configuration_records", {"refs": [ref]})["records"]
        if record["id"] != ref or not record["immutable"]:
            raise ValueError("Expected frozen source")
        return record

    @cache
    def binding(sid):
        session = client.rpc("query.session", {"id": sid, "limit": 1})["session"]
        if session["project_id"] != client.project:
            raise ValueError("Unrelated session")
        runtime = session["runtime_binding"]
        agent = source(session["agent"])
        cap = source(agent["capability_ref"])
        model = source(cap["model_ref"])["data"]
        harness = source(cap["harness_ref"])["data"]
        cfg = runtime["agent_configuration"]
        install = runtime["installation"]
        expected = {
            "agent_revision_id": agent["id"],
            "model_revision_id": cap["model_ref"],
            "harness_revision_id": cap["harness_ref"],
            "tool_revisions": cap["tools"],
            "model_parameters": model.get("parameters", {}),
        }
        failures = [key for key, value in expected.items() if cfg.get(key) != value]
        if (
            install["key"]["provider"] != harness["provider"]
            or install["key"]["version"] != harness["runtime_version"]
        ):
            failures.append("runtime")
        if runtime["model"] != model["model"]:
            failures.append("model")
        loaded = {}
        if onboarding_root:
            location = onboarding_root / "data/domain-onboarding/projects"
            path = (
                location
                / client.project
                / "execution/sessions"
                / sid
                / "work/devdesk-context.json"
            )
            if (
                path.is_file()
                and path.resolve() == path
                and path.is_relative_to(location)
            ):
                context = json.loads(path.read_text())
                if context["agent_revision"] != agent["id"]:
                    failures.append("context.agent")
                for skill in context["skills"]:
                    if source(skill["id"])["data"]["body"] != skill["body"]:
                        failures.append("context.skill_body")
                    loaded[skill["id"]] = hashlib.sha256(
                        skill["body"].encode()
                    ).hexdigest()
                if list(loaded) != cap.get("skills", []):
                    failures.append("context.skill_revisions")
            elif session.get("external_session"):
                failures.append("context.missing")
        return {
            "agent": agent["id"],
            "role_ref": agent["role_ref"],
            "capability": cap["id"],
            "tool_refs": cfg["tool_revisions"],
            "skill_refs": cap.get("skills", []),
            "loaded_skill_sha256": loaded,
            "permissions": {
                key: lock["binding"]["permission_revision_id"]
                for key, lock in (runtime.get("permissions") or {})
                .get("binding_lock", {})
                .items()
            },
            "session_id": sid,
            "native_session_present": bool(session.get("external_session")),
            "model": runtime["model"],
            "model_revision_id": cfg["model_revision_id"],
            "effort": cfg.get("model_parameters", {}).get("reasoning_effort"),
            "provider": cfg["model_provider"],
            "declared_provider": model["provider"],
            "harness": install["id"],
            "harness_ref": cfg["harness_revision_id"],
            "installation": install["key"],
            "image_id": install["artifact"].get("image_id"),
            "mismatches": failures,
        }

    turns, totals = ledger(client)
    sessions, by_role = {}, {}
    for turn in turns:
        b = binding(turn["session_id"])
        sessions[turn["session_id"]] = b
        by_role.setdefault(b["role_ref"], []).append(turn)
        # In older releases the SQL projection can fall back to the catalog
        # provider when a compact binding references a source. Keep both values.
        b.setdefault("ledger_provider", turn.get("provider"))
        for key in (
            "agent",
            "role_ref",
            "harness",
            "model_revision_id",
            "model",
            "provider",
        ):
            if (
                turn.get(key) != b[key]
                and not (key == "role_ref" and turn.get(key) is None)
                and "ledger." + key not in b["mismatches"]
            ):
                b["mismatches"].append("ledger." + key)
    return {
        "project_id": client.project,
        "totals": totals,
        "roles": {role: summarize(rows) for role, rows in by_role.items()},
        "sessions": sessions,
        "turns": [
            {
                key: t.get(key)
                for key in (
                    "turn_id",
                    "session_id",
                    "provider",
                    "model",
                    "model_revision_id",
                    "step",
                    "step_execution_id",
                    "root_instance_id",
                    "improvement_request_ids",
                    "status",
                    "unknown_reason",
                    "pricing",
                    "calls",
                )
            }
            for t in turns
        ],
    }


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--url", required=True)
    p.add_argument("--project", required=True)
    p.add_argument("--epoch", type=int, required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args()
    if not re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", a.url):
        p.error("Only isolated loopback Hosts are supported")
    client = Client(a.url, a.project, domain_epoch=a.epoch)
    report = account(client)
    write(a.out, report)
    print(json.dumps(report["totals"]))
    if any(row["mismatches"] for row in report["sessions"].values()):
        raise SystemExit("Session binding differs from the selected revision")
