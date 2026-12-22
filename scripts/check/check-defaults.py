#!/usr/bin/env python3
"""Check ownership and reference closure for the core and software catalogs."""
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "plugins"
REFERENCE_FIELDS = (
    "capability_ref",
    "rsi_agent_ref",
    "role_ref",
    "role_refs",
    "model_ref",
    "harness_ref",
    "sandbox_ref",
    "model_catalog_ref",
    "spec_refs",
    "skills",
    "tools",
    "model_providers",
    "root_workflow_refs",
)


def check_agent_matrix(sources, archived):
    """Check current Agent -> Capability references, including short and legacy names."""
    six = {"glm-5-3", "glm-5-3-flash", "minimax-m3", "minimax-m3-1-flash", "deepseek-pro", "deepseek-flash"}
    supported = {
        "codex": {"gpt-6-2-sol-high"},
        "dsh": six, "opencode": six, "pi": six,
        "mcode": {"minimax-m3", "minimax-m3-1-flash"},
        "zcode": {"glm-5-3", "glm-5-3-flash"},
    }
    expected = {(driver, f"builtin-model-{model}") for driver, models in supported.items() for model in models}
    records = {f"{s['identity']}:{s['revision']}": s for s in sources}
    latest = {}
    for key, s in records.items():
        if key not in archived and (s["identity"] not in latest or s["revision"] > latest[s["identity"]]["revision"]):
            latest[s["identity"]] = s
    roles = {f"{s['identity']}:{s['revision']}": set() for s in latest.values() if s["type"] == "role"}
    for agent in latest.values():
        if agent["type"] != "agent" or agent["role_ref"] not in roles:
            continue
        capability = records[agent["capability_ref"]]
        harness = capability["harness_ref"].split(":")[0]
        model = capability["model_ref"].split(":")[0]
        driver = harness.removeprefix("builtin-harness-").split("-")[0]
        if agent["role_ref"] not in capability.get("role_refs", [agent["role_ref"]]):
            raise ValueError(f"{agent['identity']}: capability does not support {agent['role_ref']}")
        roles[agent["role_ref"]].add((driver, model))
    for role, actual in roles.items():
        if missing := sorted(expected - actual):
            raise ValueError(f"{role}: missing Harness/Model pairs: {missing}")
    if roles:
        print(f"check-defaults: {len(roles)} roles x {len(expected)} Harness/Model pairs")


def check_neutral(root):
    """Shared concepts guide every business. Words of an acceptance sample belong
    in that request's signed contract, never in what all agents and packages read."""
    terms = json.loads((root / "tests/fixtures/acceptance-sample-terms.json").read_text())["terms"]
    files = [p for d in ("kernel", "sdk/domain/rules", "sdk/domain/templates", "sdk/domain/lib")
             for p in (root / d).rglob("*") if p.suffix in (".json", ".md", ".mjs", ".py")]
    for package in ("domain-onboarding", "software-development"):
        # Superseded revisions stay readable for old runs and guide no new one.
        catalog, latest = root / "plugins" / package / "catalog", {}
        for path in catalog.rglob("*.json"):
            record = json.loads(path.read_text())
            if isinstance(record, dict) and "identity" in record:
                if record["revision"] > latest.get(record["identity"], (0,))[0]:
                    latest[record["identity"]] = (record["revision"], path, record)
        for _, path, record in latest.values():
            files.append(path)
            if body := (record.get("data") or {}).get("body_file"):
                files.append(path.parent / body)
    hits = [f"{p.relative_to(root)}: {term}" for p in files if "node_modules" not in p.parts
            for text in [p.read_text(errors="ignore").lower()] for term in terms if term.lower() in text]
    if hits:
        raise ValueError("acceptance sample wording in shared content:\n  " + "\n  ".join(sorted(hits)))
    print(f"check-defaults: {len(files)} shared files carry no acceptance sample wording")


def check_catalog(directory, dependencies, domain=None):
    manifest = json.loads((directory / "manifest.json").read_text())
    owned = {"manifest.json", manifest["defaults"]}
    identity_types = {}
    revisions = set()
    sources = []
    for kind, paths in manifest["types"].items():
        for relative in paths:
            path = directory / relative
            source = json.loads(path.read_text())
            identity = source["identity"]
            revision = (identity, source["revision"])
            if (source["type"] != kind or source["scope"] != "global"
                    or identity_types.get(identity, kind) != kind or revision in revisions):
                raise ValueError(f"{path}: unexpected type, scope or duplicate revision")
            if domain and not identity.startswith(f"{domain}."):
                raise ValueError(f"{path}: source identity is outside {domain}")
            if "delivery_policy" in source["data"]:
                raise ValueError(f"{path}: use explicit operation_evidence")
            identity_types[identity] = kind
            revisions.add(revision)
            owned.add(relative)
            sources.append(source)
            for key, value in source["data"].items():
                if key.endswith("_file"):
                    body = path.parent / value
                    body.read_text()
                    owned.add(body.relative_to(directory).as_posix())

    references = dependencies | {f"{s['identity']}:{s['revision']}" for s in sources}

    def resolve(reference, owner):
        if reference not in references:
            raise ValueError(f"{owner} references unpublished revision {reference!r}")

    for source in sources:
        for field in REFERENCE_FIELDS:
            value = source.get(field, [])
            for reference in [value] if isinstance(value, str) else value:
                resolve(reference, source["identity"])

    check_agent_matrix(sources, set(manifest.get("archived_sources", [])))
    defaults = json.loads((directory / manifest["defaults"]).read_text())
    for key, value in defaults.items():
        if key.endswith("_ref"):
            resolve(value, key)
    for role, agent in defaults.get("role_agent_bindings", {}).items():
        resolve(role, "default role")
        resolve(agent, f"default agent for {role}")

    # The stored usage index is checked by configuration_usage.py, against the SDK's
    # implementation of the algorithm.
    if index := manifest.get("usage_index"):
        owned.add(index)
    for relative in sum(manifest["types"].values(), []):
        source = json.loads((directory / relative).read_text())
        # A _file body lives next to its source, possibly outside the catalog directory;
        # such a file is owned at the package level, which the caller has already accepted.
        for field, value in source["data"].items():
            if field.endswith("_file"):
                try:
                    owned.add(
                        (directory / relative).parent.joinpath(value).resolve().relative_to(directory).as_posix()
                    )
                except ValueError:
                    pass
    orphans = sorted(path.relative_to(directory).as_posix() for path in directory.rglob("*")
                     if path.is_file() and path.name != ".DS_Store" and path.relative_to(directory).as_posix() not in owned)
    if orphans:
        raise ValueError(f"{directory}: unowned files: {orphans}")

    print(f"check-defaults: {manifest['bundle_version']} — {len(sources)} sources")
    return references


if __name__ == "__main__":
    try:
        core = check_catalog(ROOT.parent / "kernel/core", set())
        engineering = check_catalog(ROOT.parent / "kernel/engineering", set())
        check_catalog(ROOT / "software-development/catalog", core | engineering, "software-development")
        check_catalog(ROOT / "domain-onboarding/catalog", core | engineering, "domain-onboarding")
        check_neutral(ROOT.parent)
    except (OSError, KeyError, ValueError) as error:
        raise SystemExit(f"check-defaults: {error}") from error
