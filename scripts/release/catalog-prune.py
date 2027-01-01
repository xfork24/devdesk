#!/usr/bin/env python3
"""Remove superseded revisions that nothing in a package names any more from its catalog.

A package ships the newest revision of every record and what its services, entity types and
released workflows still name. A data set keeps every revision it has ever installed, so its
running work does not need the package to carry them. Revisions that stay in the package cost
every install, every configuration read and every test that installs the package.

    python3 scripts/release/catalog-prune.py plugins/<package> [plugins/<package> ...] [--dry-run]

Run `node sdk/domain/cli/usage-index.mjs --write <catalog>` afterwards and raise the version in
domain.json.
"""

import argparse
import json
import re
from collections import Counter
from pathlib import Path

RELEASED = Path(__file__).resolve().parents[1] / "check/released-workflows.json"
REFERENCE = re.compile(r"(?<![\w.-])([a-z][\w.-]*\w):(\d+)(?![\w.]*\w)")
# The catalog has to name a record somewhere outside itself for an old revision to stay.
OUTSIDE = ("domain.json", "services/**/*", "entity-types/**/*", "configurations/**/*", "shared/**/*", "runtime/**/*")


def references(text):
    return {(identity, int(revision)) for identity, revision in REFERENCE.findall(text)}


def read(path):
    try:
        return path.read_text()
    except UnicodeDecodeError:
        return ""


def plan(package, released=RELEASED):
    """The manifest, the files to delete and how many records of each type go."""
    catalog = package / "catalog"
    manifest = json.loads((catalog / "manifest.json").read_text())
    files, kinds, bodies = {}, {}, {}
    for kind, names in manifest["types"].items():
        for name in names:
            record = json.loads((catalog / name).read_text())
            key = (record["identity"], record["revision"])
            files[key], kinds[key] = name, kind
            body = record.get("data", {}).get("body_file")
            bodies[key] = (catalog / name).parent / body if body else None

    newest = {}
    for identity, revision in files:
        newest[identity] = max(newest.get(identity, 0), revision)
    named = references(read(catalog / "defaults.json")) | references(read(released))
    for pattern in OUTSIDE:
        for path in package.glob(pattern):
            if path.is_file():
                named |= references(read(path))

    kept, open_records = set(), list(set(newest.items()) | (named & files.keys()))
    while open_records:
        key = open_records.pop()
        if key in kept:
            continue
        kept.add(key)
        text = read(catalog / files[key])
        if bodies[key] and bodies[key].exists():
            text += read(bodies[key])
        open_records.extend((references(text) & files.keys()) - kept)

    gone = files.keys() - kept
    left = {bodies[key] for key in kept}
    delete = [catalog / files[key] for key in gone]
    delete += {bodies[key] for key in gone if bodies[key] and bodies[key] not in left}
    names = {files[key] for key in gone}
    types = {kind: [n for n in listed if n not in names] for kind, listed in manifest["types"].items()}
    return {**manifest, "types": types}, sorted(delete), Counter(kinds[key] for key in gone), len(kept)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("packages", nargs="+", type=Path)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    for package in args.packages:
        manifest, delete, gone, kept = plan(package)
        print(f"{package}: {sum(gone.values())} superseded records go, {kept} stay {dict(gone)}")
        if args.dry_run:
            continue
        for path in delete:
            path.unlink(missing_ok=True)
        (package / "catalog/manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
