#!/usr/bin/env python3
"""Guards for the tool-definition plan (docs/plans/tool-definition-externalization).

1. Ratchet: production Rust code may not gain tool revision literals
   (`builtin-tool-…:<n>`, `engineering-tool-…:<n>`) nor `match …qualified_name` dispatch.
   Revisions a behavior accepts belong in `tool_selections` of a kernel `defaults.json`.
2. Kernel tool JSON: categories are well formed, `internal` stands alone, and every
   `tool_selections` entry names a tool identity the catalogs publish.

The Rust side (every definition binds a registered implementation within its contract, and
every implementation has a definition) is checked by the `tool_definition_consistency` test
in crates/engineering-adapters.

    python3 scripts/check/check-tool-definitions.py [--update]
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REVISION_LITERAL = re.compile(r'"(?:builtin|engineering)-tool-[a-z0-9-]+:\d+"')
NAME_DISPATCH = re.compile(r"match\s+[\w.()&]*qualified_name")
BASELINE = Path(__file__).with_name("tool-definition-ratchet.json")
CATALOGS = ["core", "engineering", "core-workspace"]


def production_text(path: Path) -> str:
    """The file up to its first inline test module; test files contribute nothing."""
    name = path.name
    if "tests" in path.parts or name == "tests.rs" or name.endswith("_tests.rs"):
        return ""
    text = path.read_text()
    marker = re.search(r"^#\[cfg\(test\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s", text, re.M)
    return text[: marker.start()] if marker else text


def scan() -> dict:
    found = {"revision_literals": [], "name_dispatch": []}
    for path in sorted((ROOT / "crates").glob("*/src/**/*.rs")):
        text = production_text(path)
        relative = str(path.relative_to(ROOT))
        for match in REVISION_LITERAL.finditer(text):
            line = text.count("\n", 0, match.start()) + 1
            found["revision_literals"].append(f"{relative}:{line} {match.group(0)}")
        for match in NAME_DISPATCH.finditer(text):
            line = text.count("\n", 0, match.start()) + 1
            found["name_dispatch"].append(f"{relative}:{line}")
    return found


def check_catalogs() -> list[str]:
    errors = []
    identities = set()
    selections = []
    for catalog in CATALOGS:
        directory = ROOT / "kernel" / catalog
        manifest = json.loads((directory / "manifest.json").read_text())
        for relative in manifest["types"].get("tool", []):
            source = json.loads((directory / relative).read_text())
            identities.add(source["identity"])
            data = source["data"]
            categories = data.get("categories")
            if categories is None:
                continue
            where = f"kernel/{catalog}/{relative}"
            if not categories or len(set(categories)) != len(categories):
                errors.append(f"{where}: categories must be a non-empty list without repeats")
            if "internal" in categories and categories != ["internal"]:
                errors.append(f"{where}: an internal tool has no other category")
            if data.get("semantics") is not None and data.get("implementation") != "platform":
                errors.append(f"{where}: only platform tools declare semantics")
        defaults = json.loads((directory / manifest["defaults"]).read_text())
        for purpose, revisions in defaults.get("tool_selections", {}).items():
            selections.extend((catalog, purpose, revision) for revision in revisions)
    for catalog, purpose, revision in selections:
        identity, _, number = revision.rpartition(":")
        if not number.isdigit() or identity not in identities:
            errors.append(
                f"kernel/{catalog}/defaults.json: tool_selections.{purpose} names {revision}, "
                "which no kernel catalog publishes"
            )
    return errors


def main() -> int:
    found = scan()
    counts = {key: len(items) for key, items in found.items()}
    if "--update" in sys.argv:
        BASELINE.write_text(json.dumps(counts, indent=2) + "\n")
        print(f"check-tool-definitions: baseline written {counts}")
        return 0
    baseline = json.loads(BASELINE.read_text())
    errors = check_catalogs()
    for key, count in counts.items():
        allowed = baseline.get(key, 0)
        if count > allowed:
            errors.append(f"{key}: {count} > baseline {allowed}")
            errors.extend(f"  {item}" for item in found[key])
        elif count < allowed:
            print(f"check-tool-definitions: {key} fell to {count}; run with --update to ratchet")
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print(f"check-tool-definitions: ok {counts}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
