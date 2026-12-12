#!/usr/bin/env python3
"""Require review of every RPC/platform literal before it enters a dispatcher."""
import json
from collections import deque
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/check"))
from rust_production import ProductionSources, string_value, tokens

PREFIXES = set("domain extension query project feature task work workflow conversation session turn interaction proposal orchestration manager settings credentials runtime codex models model model_provider model_catalog repository integration tool skill role agent capability permission sandbox harness standard spec delivery_type configuration context document snapshot definition binding decision execution github experience workspace tasks materials tests git".split())


RPC_NAME = re.compile(r"[a-z][a-z_]*(?:\.[a-z][a-z_]*)+")


def rpc_literals(source):
    previous = deque(maxlen=4)
    for token, _, _ in tokens(source):
        name = string_value(token)
        if name and RPC_NAME.fullmatch(name) and name.split(".")[0] in PREFIXES:
            # Never exempt the same string if it later becomes an RPC dispatcher key.
            context = tuple(previous)
            fingerprint = (name == "workflow.improvement.run"
                           and context == ("configuration_hash", "(", "&", "("))
            if context != ("#", "[", "path", "=") and not fingerprint:
                yield name
        previous.append(token)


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
    dynamic = re.search(r'let config_create = \[(.*?)\]\s*\.contains\(&family\)', governance, re.S)
    assert dynamic, "generic source dispatcher changed; review ingress inventory"
    families = set(re.findall(r'"([a-z_]+)"', dynamic.group(1))) | {"agent", "delivery_type"}
    for family in families:
        for action in ("create", "revise"):
            assert f"{family}.{action}" in entries, f"missing generic ingress: {family}.{action}"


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

    entries = {**core_entries, **eng_entries}
    ignored = set(inventory["non_methods"]) | set(eng_inventory.get("non_methods", []))
    found = {
        name for paths in path_sets.values() for path in paths
        for name in rpc_literals(production.text(path))
    }
    require_classified(found, entries, ignored)
    governance = production.text(ROOT / "crates/core/src/entity/governance.rs")
    require_generic_ingress(governance, core_entries)
    for method, entry in entries.items():
        assert entry["access"] in {"read", "mutation", "platform_read", "platform_mutation"}, method
        assert entry["scope"] in {"global", "explicit"}, method
        if entry["access"] in {"mutation", "platform_mutation"}:
            assert entry["precondition"] not in {"", "none", "rejected"}, method
    routes = set(re.findall(r'\.route\(\s*"([^\"]+)"', production.text(ROOT / "crates/host/src/main.rs")))
    declared = {entry["path"] for entry in inventory["http"]}
    assert routes == declared, f"HTTP ingress inventory changed: {sorted(routes ^ declared)}"
    for entry in inventory["http"]:
        if entry["access"] in {"lifecycle", "callback"}:
            assert entry["precondition"] not in {"", "none"}, entry["path"]
    print(f"PASS RPC inventory: {len(core_entries)} kernel + {len(eng_entries)} engineering contracts, {len(routes)} HTTP routes, {len(ignored)} non-method literals")


if __name__ == "__main__":
    main()
