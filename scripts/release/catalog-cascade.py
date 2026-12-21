#!/usr/bin/env python3
"""Give every current catalog record that references a replaced revision its own new revision.

Configuration is immutable `identity:revision`. When one record gets a new revision (a skill,
a tool list), every current record that names the old one needs a new revision too, and so do
the records that name those, up to the package defaults. Doing that by hand took eleven files
for one skill change in round 9.

    python3 scripts/release/catalog-cascade.py --catalog plugins/<package>/catalog \\
        --changed <identity>:<old revision> [--changed ...] \\
        [--in-place <identity>:<revision> ...] [--update <file> ...] [--dry-run]

--changed     a record whose next revision (old + 1) you already wrote and listed in the manifest
--in-place    an unreleased record to update where it is instead of giving it a new revision
--update      other files whose quoted references follow (defaults.json, services/*/service.json)

New records copy their source with references renamed; a skill's body file is copied too.
Each new file is listed in the manifest right after the one it replaces.
"""

import argparse
import json
import re
import sys
from pathlib import Path


def key(text):
    identity, _, revision = text.rpartition(":")
    if not identity or not revision.isdigit():
        raise SystemExit(f"catalog-cascade: {text} is not <identity>:<revision>")
    return identity, int(revision)


def load(catalog):
    manifest = json.loads((catalog / "manifest.json").read_text())
    records = {}
    for files in manifest["types"].values():
        if not isinstance(files, list):
            continue
        for name in files:
            path = catalog / name
            if path.suffix != ".json" or not path.exists():
                continue
            record = json.loads(path.read_text())
            if "identity" in record and "revision" in record:
                records[(record["identity"], record["revision"])] = name
    return manifest, records


def cascade(catalog, changed, in_place, updates, dry_run):
    manifest, records = load(catalog)
    latest = {}
    for identity, revision in records:
        latest[identity] = max(latest.get(identity, 0), revision)
    for identity, revision in changed:
        if (identity, revision + 1) not in records:
            raise SystemExit(f"catalog-cascade: write {identity}:{revision + 1} first")
    current = {k for k in records if k[1] == latest[k[0]]}

    def text(record):
        path = catalog / records[record]
        body = path.read_text()
        attached = json.loads(body).get("data", {}).get("body_file")
        if attached and (path.parent / attached).exists():
            body += (path.parent / attached).read_text()
        return body

    def names(record_text, keys):
        return any(f'"{a}:{b}"' in record_text or f"`{a}:{b}`" in record_text for a, b in keys)

    bumped, frontier = set(), set(changed)
    while frontier:
        found = {k for k in current - bumped - set(in_place) if names(text(k), frontier)}
        found -= {(a, b + 1) for a, b in changed}
        bumped |= found
        frontier = found
    renames = {f"{a}:{b}": f"{a}:{b + 1}" for a, b in set(changed) | bumped}

    def rename(source):
        for old, new in renames.items():
            source = re.sub(rf'(["`]){re.escape(old)}(["`])', rf"\g<1>{new}\g<2>", source)
        return source

    plan = []
    for identity, revision in sorted(bumped):
        source = records[(identity, revision)]
        target = re.sub(rf"-v{revision}\.json$", f"-v{revision + 1}.json", source)
        if target == source or (catalog / target).exists():
            raise SystemExit(f"catalog-cascade: cannot name the next revision of {source}")
        plan.append((source, target, revision + 1))
    for source, target, _ in plan:
        print(f"new  {target}")
    for record in in_place:
        print(f"edit {records[record]}")
    if dry_run:
        return
    for source, target, revision in plan:
        record = json.loads(rename((catalog / source).read_text()))
        record["revision"] = revision
        attached = record.get("data", {}).get("body_file")
        if attached:
            # A body shared by older revisions keeps its file; the new one gets its own.
            stem = re.sub(r"(-v\d+)?\.md$", "", attached)
            renamed = f"{stem}-v{revision}.md"
            folder = (catalog / source).parent
            (folder / renamed).write_text(rename((folder / attached).read_text()))
            record["data"]["body_file"] = renamed
        (catalog / target).write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n")
        for files in manifest["types"].values():
            if isinstance(files, list) and source in files and target not in files:
                files.insert(files.index(source) + 1, target)
    (catalog / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")
    for record in in_place:
        path = catalog / records[record]
        path.write_text(rename(path.read_text()))
    for name in updates:
        path = Path(name)
        before = path.read_text()
        after = before
        for old, new in renames.items():
            after = after.replace(f'"{old}"', f'"{new}"')
        if after != before:
            path.write_text(after)
            print(f"edit {name}")
    print("Regenerate the usage index: node sdk/domain/cli/usage-index.mjs --write " + str(catalog))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--catalog", required=True, type=Path)
    parser.add_argument("--changed", action="append", default=[], required=True)
    parser.add_argument("--in-place", action="append", default=[])
    parser.add_argument("--update", action="append", default=[])
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    cascade(
        args.catalog,
        [key(item) for item in args.changed],
        [key(item) for item in args.in_place],
        args.update,
        args.dry_run,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
