"""Reconcile actual Pi or DSH search pages against independent live sources."""

import argparse
import json
from collections import Counter
from pathlib import Path

from client import Client


def expected(client, delivery, bundles, *, drafts_only=False):
    with client.http.open(client.url + "/capabilities?detail=1") as response:
        discovery = json.load(response)["discovery"]
    routes = {
        f"{kind}:{k}": "inspect_only"
        for kind in ("rpc", "handlers")
        for k in discovery[kind]
    }
    directory = client.rpc("query.domain.services")
    for domain in directory["domains"]:
        routes["domain:" + domain["domain"]] = "workbench"
        for service in domain["services"]:
            ref = f"service:{service['id']}@{service['version']}"
            routes[ref] = "delegation_only" if service["internal"] else "submit"
    l1 = client.rpc("query.domain.l1_catalog", {"include_runtime": False})
    for group in l1["extensions"]:
        routes["extension:" + group["reference"]] = "inspect_only"
    ops = json.loads(
        (
            Path(__file__).resolve().parents[2]
            / "schemas/service-acceptance-rules.json"
        ).read_text()
    )["platform_operations"]
    if set(ops) != {
        op for service in l1["materials"]["services"] for op in service["operations"]
    }:
        raise ValueError("Material registry differs from the acceptance rules")
    for service in l1["materials"]["services"]:
        for op in service["operations"]:
            routes["material:" + op] = (
                "workflow_only" if ops[op].get("produces") else "material"
            )
    for directory in bundles:
        for name in json.loads((directory / "manifest.json").read_text())["types"][
            "tool"
        ]:
            tool = json.loads((directory / name).read_text())
            routes[f"tool:{tool['identity']}:{tool['revision']}"] = "workflow_only"
    routes.update(
        {"workbench:" + k: "workbench" for k in ("operations", "packages", "services")}
    )
    improvement = ("overview", "inspect", "preferences", "decide", "hand_over")
    routes.update({"improvement:" + k: "improvement" for k in improvement})
    if delivery:
        routes["work:delivery"] = "delivery"
    if delivery or drafts_only:
        routes["work:drafts"] = "drafts"
    layers = {
        f"{kind}:{name}": info.get("layer", "L0")
        for kind in ("rpc", "handlers")
        for name, info in discovery[kind].items()
    }
    for ref in routes:
        prefix = ref.split(":", 1)[0]
        if prefix in ("domain", "workbench"):
            layers[ref] = "L3"
        elif prefix == "service":
            layers[ref] = "L2"
        elif prefix == "improvement":
            layers[ref] = "L0"
        else:
            layers.setdefault(ref, "L1")
    return {ref: (layers[ref], route) for ref, route in routes.items()}


def collect(item, calls, results):
    # Pi attaches the tool name to both events. DSH links its reply by call ID.
    name = item.get("toolName", item.get("name"))
    key = item.get("toolCallId", item.get("callId"))
    if name in ("devdesk_capability_prepare", "devdesk_capability_execute"):
        raise ValueError("Unexpected side effect in read-only inventory")
    reply = item.get("message")
    if reply:
        key = reply["toolCallId"]
        if key not in calls:
            return
    elif name != "devdesk_capability_search":
        return
    elif "args" in item or "arguments" in item:
        if not key or key in calls:
            raise ValueError("Missing or repeated search call ID")
        calls[key] = item["args"] if "args" in item else json.loads(item["arguments"])
        return
    else:
        reply = item.get("result")
        if not reply:
            return
    if key in results or key not in calls or reply.get("isError", item.get("isError")):
        raise ValueError("Unmatched, duplicate or failed search")
    results[key] = json.loads(reply["content"][0]["text"])


def verify(client, sid, tid, routes):
    cursor = 0
    calls = {}
    results = {}
    messages = []
    while True:
        page = client.rpc(
            "query.session",
            {
                "scope": "global",
                "id": sid,
                "events_turn_id": tid,
                "cursor": cursor,
                "limit": 500,
            },
        )
        for event in page["events"]:
            if event["turn_id"] == tid and event["kind"] == "assistant":
                messages.append(event["content"])
            if event["turn_id"] != tid or event["kind"] != "tool":
                continue
            collect(json.loads(event["content"]), calls, results)
        if page["next_cursor"] <= cursor or not page["events"]:
            break
        cursor = page["next_cursor"]
    turn = next(t for t in page["turns"] if t["id"] == tid)
    if turn["status"] != "completed":
        raise ValueError("Turn is " + turn["status"])
    rows = []
    text = "".join(messages)
    for domain in client.rpc("query.domain.services")["domains"]:
        for service in domain["services"]:
            if service["id"] not in text or service["title"] not in text:
                raise ValueError("Missing service in answer: " + service["id"])
    snapshot = None
    next_cursor = 0
    if not calls or calls.keys() != results.keys():
        raise ValueError("No complete search trace")
    expected_counts = Counter(layer for layer, _ in routes.values())
    groups = {layer: Counter() for layer in expected_counts}
    for layer, route in routes.values():
        groups[layer][route] += 1
    for call, arguments in calls.items():
        val = results[call]
        if arguments.get("layer") or arguments.get("query"):
            continue
        if next_cursor is None or arguments.get("cursor", 0) != next_cursor:
            raise ValueError("Out of order pages")
        if snapshot and (
            val["snapshot"] != snapshot or arguments.get("snapshot") != snapshot
        ):
            raise ValueError("Changed or unpinned snapshot")
        if (
            not val["snapshot"]
            or val["by_layer"] != expected_counts
            or val.get("routes_by_layer", groups) != groups
            or val["internal"] != sum(g["delegation_only"] for g in groups.values())
            or val["total"] != len(routes)
            or len(rows) != next_cursor
        ):
            raise ValueError("Inconsistent page metadata")
        snapshot = val["snapshot"]
        rows.extend(val["items"])
        next_cursor = val["next_cursor"]
    found = {i["reference"]: (i["layer"], i["route"]) for i in rows}
    mismatch = [k for k, v in routes.items() if found.get(k) != v]
    if (
        next_cursor is not None
        or len(found) != len(rows)
        or found.keys() != routes.keys()
        or mismatch
        or not snapshot
    ):
        raise ValueError(
            f"Incomplete inventory {len(rows)} rows, differences {mismatch}, unexpected {found.keys() - routes.keys()}"
        )
    binding = page["session"]["runtime_binding"]["agent_configuration"]
    if (
        binding != page["current_runtime_binding"]["agent_configuration"]
        or binding["agent_revision_id"] != page["session"]["agent"]
    ):
        raise ValueError("Session agent configuration changed")
    return {
        "snapshot": snapshot,
        "count": len(rows),
        "by_layer": Counter(i["layer"] for i in rows),
        "by_route": Counter(route for _, route in found.values()),
        "agent": page["session"]["agent"],
        "harness": binding["harness_revision_id"],
        "model": binding["model_revision_id"],
        "elapsed_ms": turn["finished"] - turn["started"],
    }


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("origin")
    p.add_argument("session")
    p.add_argument("turn")
    scope = p.add_mutually_exclusive_group()
    scope.add_argument("--delivery", action="store_true")
    scope.add_argument("--drafts-only", action="store_true")
    args = p.parse_args()
    c = Client(args.origin)
    kernel = Path(__file__).resolve().parents[2] / "kernel"
    sources = expected(
        c,
        args.delivery,
        [kernel / "core-workspace", kernel / "engineering"],
        drafts_only=args.drafts_only,
    )
    print(json.dumps(verify(c, args.session, args.turn, sources)))
