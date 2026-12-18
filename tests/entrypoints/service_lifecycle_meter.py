"""Reconcile service.trace with original project usage, without reading messages."""

import argparse
import time
from pathlib import Path

from service_lifecycle_live import check_root, load, save


def collect(client, root, case):
    folder = root / "lifecycle" / case
    scope = load(root / "lifecycle/scope.json")
    projects = {
        p["project_id"]: p
        for p in (load(root / "lifecycle/source.json"), load(root / "target.json"))
    }
    rid = load(folder / "request.json")["request_id"]

    def trace():
        return client.call("service.trace", **scope, request_id=rid)

    tree = trace()
    seen, rows = set(), []

    def walk(node):
        # Original workflow turns and their cached inputs are counted once.
        # Progress, event replays and delegated delivery receipts add nothing.
        pid = node["project_id"]
        tokens, cached = 0, 0
        assert (
            node["payer"] == "unassigned"
            and node["organization"] == tree["organization"]
        )
        flows = list(node.get("workflows") or [])
        if node.get("target_root"):
            flows.append(node["target_root"])
        for flow in flows:
            if (pid, flow) in seen:
                continue
            seen.add((pid, flow))
            data = client.call(
                "query.sessions",
                **projects[pid],
                view="usage",
                limit=1,
                root_instance_id=flow,
            )
            totals = data["scope_totals"]
            tokens += totals["known_tokens"]
            cached += totals["cached_input_tokens"]
            assert totals["cached_input_tokens"] <= totals["input_tokens"]
            rows.append(
                {
                    "request_id": node["request_id"],
                    "workflow_id": flow,
                    "service": node["service"],
                    "turns": totals["turn_count"],
                    "known_tokens": totals["known_tokens"],
                    "cached_input_tokens": totals["cached_input_tokens"],
                    "unknown_cost_turns": totals["unknown_cost_turns"],
                    "unknown_usage_turns": totals["unknown_usage_turns"],
                    "known_micros_by_currency": totals["known_micros_by_currency"],
                }
            )

        # This test uses synthetic CSVs without billed OCR or other metered effects.
        def verify(kind):
            summary = node[kind]
            if summary["known_tokens"] != tokens:
                raise InterruptedError(
                    "Check whether original turns changed while reading"
                )
            if "known_cached_input_tokens" in summary:
                assert summary["known_cached_input_tokens"] == cached

        verify("direct")
        for edge in node["children"]:
            nested, hit = walk(edge["request"])
            tokens += nested
            cached += hit
        verify("subtree")
        return tokens, cached

    known, hits = walk(tree)
    if trace() != tree:
        raise InterruptedError("Workflow still advancing")
    assert len(seen) == len(rows)
    return {
        "request_id": rid,
        "case": case,
        "status": tree["status"],
        "observed_at": int(time.time()),
        "known_tokens": known,
        "cached_input_tokens": hits,
        "payer": tree["payer"],
        "workflows": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engineering-root", required=True, type=Path)
    parser.add_argument("--case", choices=list("ABCD"), required=True)
    parser.add_argument("--assert-stopped", action="store_true")
    args = parser.parse_args()
    root, client = check_root(args.engineering_root)
    for attempt in range(5):
        try:
            summary = collect(client, root, args.case)
            break
        except InterruptedError:
            if attempt == 4:
                raise
            time.sleep(0.3)
    folder = root / "lifecycle" / args.case
    save(folder / "meter.json", summary)
    if args.assert_stopped:
        assert summary["status"] == "cancelled"
        local = load(folder.parent / "source.json")
        workflow_id = load(folder / "proof.json")["workflow_id"]
        ctrl = client.call(
            "query.orchestration",
            **local,
            owner_id=summary["request_id"],
            view="current",
            workspace_only=False,
        )["record"]["data"]
        assert ctrl["status"] == "closed"
        if ctrl.get("root_instance_id"):
            assert ctrl["root_instance_id"] == workflow_id
            rt = client.call("query.workflow_instance", **local, id=workflow_id)[
                "runtime"
            ]
            assert (
                rt["status"] == "cancelled" and rt["owner_id"] == summary["request_id"]
            )
            status = rt["status"]
            steps = [[s["step"], s["status"]] for s in rt["steps"]]
        else:
            assert ctrl["planning_instance_id"] == workflow_id
            assert not load(folder / "proof.json")["tickets"]
            status, steps = "planning_cancelled", []
        time.sleep(10)
        after = collect(client, root, args.case)
        assert after["workflows"] == summary["workflows"], (
            "Usage changed after cancellation"
        )
        assert after["status"] == summary["status"]
        save(
            folder / "stop-proof.json",
            {
                "controller": ctrl["status"],
                "workflow_id": workflow_id,
                "status": status,
                "steps": steps,
                "first": summary,
                "second": after,
            },
        )
    print(
        summary["request_id"],
        summary["status"],
        summary["known_tokens"],
        summary["cached_input_tokens"],
    )


if __name__ == "__main__":
    main()
