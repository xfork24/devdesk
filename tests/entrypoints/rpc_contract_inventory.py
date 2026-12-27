#!/usr/bin/env python3
"""Require review of every RPC/platform literal before it enters a dispatcher."""
import json
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/check"))
from rust_production import ProductionSources, RustSource, string_value, tokens

RPC_NAME = re.compile(r"[a-z][a-z_0-9]*(?:\.[a-z][a-z_0-9]*)+")


def rpc_literals(source, non_methods=()):
    # Match all namespaces, including the first method in a new family. A
    # telemetry label cannot exempt the same spelling in a method dispatch.
    rust = RustSource(source)
    values = rust.values
    dispatch_keys = set()
    for i, token in enumerate(values):
        if token == "match":
            start = next((n for n in rust.level(i + 1, len(values)) if values[n] == "{"), None)
            if start and {"method", "qualified_name"}.intersection(values[i + 1:start]):
                dispatch_keys.update(n for n in rust.level(start + 1, rust.groups[start])
                                     if values[n + 1] in {"|", "if"} or values[n + 1:n + 3] == ["=", ">"])
        name = string_value(token)
        if not name or not (RPC_NAME.fullmatch(name) or i in dispatch_keys and "." in name):
            continue
        context = values[max(0, i - 4):i]
        if context == ["#", "[", "path", "="] or (
                name == "workflow.improvement.run" and context == ["configuration_hash", "(", "&", "("]):
            continue
        if name in non_methods:
            direct = (context[-3:] == ["method", "=", "="] and context[0] != "."
                      or values[i + 1:i + 4] == ["=", "=", "method"]
                      or context[-3:] == ["(", "method", ","]
                      or context[-2:] in (["dispatch", "("], ["method", "("]))
            assert i not in dispatch_keys and not direct, f"dispatch key classified as non-method: {name}"
        yield name


def require_classified(found, entries, ignored):
    overlap = entries.keys() & ignored
    assert not overlap, f"RPC also classified as non-method: {sorted(overlap)}"
    missing = found - entries.keys() - ignored
    assert not missing, f"unreviewed ingress literals: {sorted(missing)}"


def contracts(inventory, label):
    entries = {entry["method"]: entry for entry in inventory["entries"]}
    assert len(entries) == len(inventory["entries"]), f"duplicate {label} ingress contract"
    return entries


def require_generic_ingress(governance, entries):
    dynamic = re.search(r'let config_create\s*=\s*\[(.*?)\]\s*\.contains\(&family\)\s*'
                        r'&&\s*\[(.*?)\]\s*\.contains\(&method\.split\(', governance, re.S)
    assert dynamic, "generic source dispatcher changed; review ingress inventory"

    def names(section):
        values = {string_value(t) for t, _, _ in tokens(section) if t != ","}
        assert values and None not in values, "unrecognized generic dispatcher list"
        return values

    actions = names(dynamic[2])
    for family in names(dynamic[1]) | {"agent", "delivery_type"}:
        for action in actions:
            assert f"{family}.{action}" in entries, f"missing generic ingress: {family}.{action}"


def http_routes(source, http):
    rust = RustSource(source)
    values = rust.values
    found = []
    for i, value in enumerate(values):
        if value == "route" and values[i - 1] == "." and values[i + 1] == "(":
            path = string_value(values[i + 2])
            assert path and values[i + 3] == ",", "review dynamic HTTP route"
            verbs = [values[j].upper() for j in rust.level(i + 4, rust.groups[i + 1])
                     if values[j + 1] == "(" and values[j] != "layer"]
            assert verbs, f"missing HTTP method: {path}"
            found.extend((verb, path) for verb in verbs)
    routes = set(found)
    declared = {(entry["method"], entry["path"]) for entry in http}
    assert len(declared) == len(http), "duplicate HTTP ingress contract"
    assert len(routes) == len(found), "duplicate HTTP route"
    assert routes == declared, f"HTTP ingress inventory changed: {sorted(routes ^ declared)}"
    return {path for _, path in routes}


def main():
    path_sets = {
        crate: list((ROOT / "crates" / crate / "src").rglob("*.rs"))
        for crate in ("host", "spi", "core", "engineering", "engineering-adapters")
    }
    production = ProductionSources(
        [path for paths in path_sets.values() for path in paths]
        + list((ROOT / "crates/adapters/src").rglob("*.rs"))
        + list((ROOT / "crates/domain/src").rglob("*.rs"))
    )
    inventory = json.loads((ROOT / "crates/spi/src/rpc_contracts.json").read_text())
    core_entries = contracts(inventory, "kernel")
    eng_prefixes = ("git.", "github.", "repository.", "tests.", "workspace.", "query.core.git.")
    eng_exact = {"query.project_test_configuration", "query.repository", "workflow.delivery.republish"}
    leaked = [m for m in core_entries if m in eng_exact or m.startswith(eng_prefixes)]
    assert not leaked, f"engineering contracts leaked into kernel rpc_contracts.json: {sorted(leaked)}"

    eng_inventory = json.loads((ROOT / "crates/engineering/src/rpc_contracts.json").read_text())
    eng_entries = contracts(eng_inventory, "engineering")
    overlap = set(core_entries) & set(eng_entries)
    assert not overlap, f"overlapping kernel and engineering contracts: {sorted(overlap)}"

    # Served by `--role control` only. The development Host authorizes from `entries`.
    cluster = {entry["method"]: entry for entry in inventory["cluster_entries"]}
    assert len(cluster) == len(inventory["cluster_entries"]), "duplicate cluster ingress contract"
    overlap = cluster.keys() & (core_entries.keys() | eng_entries.keys())
    assert not overlap, f"cluster contracts repeat Host contracts: {sorted(overlap)}"
    cluster_source = "\n".join(
        production.text(path) for path in path_sets["host"]
        if (ROOT / "crates/host/src/cluster") in path.parents
    )
    for method, entry in cluster.items():
        assert f'"{method}"' in cluster_source, f"cluster contract without a dispatcher: {method}"

    entries = {**core_entries, **eng_entries, **cluster}
    # Event names are published by the service API schema and are never dispatched.
    schema = json.loads((ROOT / "schemas/service-api.schema.json").read_text())["$defs"]
    events = {name for key in ("ServiceEventType", "ServiceTimelineEventType")
              for name in schema[key]["enum"]}
    repeated = events & set(inventory["non_methods"])
    assert not repeated, f"events listed again as non-methods: {sorted(repeated)}"
    ignored = set(inventory["non_methods"]) | set(eng_inventory.get("non_methods", [])) | events
    workflow_handlers = set(inventory.get("workflow_only_handlers", []))
    platform = production.text(ROOT / "crates/core/src/platform/platform_facts.rs")
    host_handlers = production.text(ROOT / "crates/host/src/domains/mod.rs")
    for handler in workflow_handlers:
        assert f'("{handler}", plan_' in platform, f"missing workflow planner: {handler}"
        assert f'("{handler}", service_' in host_handlers, f"missing workflow handler: {handler}"
    found = {
        name for paths in path_sets.values() for path in paths
        for name in rpc_literals(production.text(path), ignored | workflow_handlers)
    }
    assert not workflow_handlers & ignored, "workflow handler classified as a non-method"
    require_classified(found, entries, ignored | workflow_handlers)
    governance = production.text(ROOT / "crates/core/src/entity/governance.rs")
    require_generic_ingress(governance, core_entries)
    for method, entry in entries.items():
        assert entry["access"] in {"read", "mutation", "platform_read", "platform_mutation"}, method
        assert entry["scope"] in {"global", "explicit"}, method
        if entry["access"] in {"mutation", "platform_mutation"}:
            assert entry["precondition"] not in {"", "none", "rejected"}, method
    routes = http_routes(production.text(ROOT / "crates/host/src/main.rs"), inventory["http"])
    http_routes("\n".join(
        production.text(ROOT / "crates/host/src/cluster" / name) for name in ("api.rs", "transport.rs")
    ), inventory["cluster_http"])
    for entry in inventory["http"] + inventory["cluster_http"]:
        if entry["access"] in {"lifecycle", "callback"}:
            assert entry["precondition"] not in {"", "none"}, entry["path"]
    print(f"PASS RPC inventory: {len(core_entries)} kernel + {len(eng_entries)} engineering + {len(cluster)} cluster contracts, {len(routes)} HTTP routes, {len(ignored)} non-method literals")


if __name__ == "__main__":
    main()
