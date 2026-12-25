"""Reconcile a Pi assistant's actual search pages against independent live sources."""

import argparse
import json
from collections import Counter
from pathlib import Path

from client import Client


def expected(client, delivery, bundles):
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
    if delivery:
        routes["work:delivery"] = "delivery"
    return routes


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
            item = json.loads(event["content"])
            if item.get("toolName") in (
                "devdesk_capability_prepare",
                "devdesk_capability_execute",
            ):
                raise ValueError("Unexpected side effect in read-only inventory")
            if item.get("toolName") != "devdesk_capability_search":
                continue
            key = item["toolCallId"]
            if item.get("args") is not None:
                calls[key] = item["args"]
            elif "result" in item and not item["isError"]:
                results[key] = json.loads(item["result"]["content"][0]["text"])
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
        snapshot = val["snapshot"]
        rows.extend(val["items"])
        next_cursor = val["next_cursor"]
    found = {i["reference"]: i["route"] for i in rows}
    mismatch = [k for k, v in routes.items() if found.get(k) != v]
    if (
        next_cursor is not None
        or len(found) != len(rows)
        or found.keys() != routes.keys()
        or mismatch
        or len(rows) != val["total"]
    ):
        raise ValueError(
            f"Incomplete inventory {len(rows)} rows, differences {mismatch}, unexpected {found.keys() - routes.keys()}"
        )
    return {
        "snapshot": snapshot,
        "count": len(rows),
        "by_layer": Counter(i["layer"] for i in rows),
        "by_route": Counter(found.values()),
        "elapsed_ms": turn["finished"] - turn["started"],
    }


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("origin")
    p.add_argument("session")
    p.add_argument("turn")
    p.add_argument("--delivery", action="store_true")
    args = p.parse_args()
    c = Client(args.origin)
    kernel = Path(__file__).resolve().parents[2] / "kernel"
    sources = expected(
        c, args.delivery, [kernel / "core-workspace", kernel / "engineering"]
    )
    print(json.dumps(verify(c, args.session, args.turn, sources)))
