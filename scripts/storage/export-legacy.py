#!/usr/bin/env python3
"""Export one offline legacy DevDesk database without opening it for writes."""
import argparse
import base64
import fcntl
import hashlib
import json
import os
import shutil
import sqlite3
from contextlib import ExitStack, closing
from pathlib import Path


def json_value(value):
    if isinstance(value, bytes):
        return {"sqlite_blob_base64": base64.b64encode(value).decode("ascii")}
    return value


def file_hash(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def sql_name(identifier):
    return '"' + identifier.replace('"', '""') + '"'


def require_regular(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Expected a regular file at {path}")


def lock(stack, directory):
    # Use the lock file already created by that Host. The exporter never creates
    # or writes dataset metadata and does not use immutable=1 to bypass WAL.
    path = directory / ".devdesk.lock"
    require_regular(path)
    stream = stack.enter_context(path.open("rb"))
    fcntl.flock(stream.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)


def collect_assets(source, output):
    for name in ("artifacts", "payloads", "history", "features", "workflows"):
        root = source / name
        if not root.exists() and not root.is_symlink():
            continue
        if root.is_symlink() or not root.is_dir():
            raise ValueError(f"Unexpected asset directory {root}")
        for path in sorted(root.rglob("*")):
            if path.is_symlink():
                raise ValueError(f"Asset is a symbolic link at {path}")
            if path.is_dir():
                continue
            require_regular(path)
            target = output / "raw" / path.relative_to(source)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(path, target)
            if path.stat().st_size != target.stat().st_size or file_hash(path) != file_hash(target):
                raise ValueError(f"Asset changed while copying {path}")


def export(database, core, output):
    require_regular(database)
    database = database.resolve(strict=True)
    core = core.resolve(strict=True)
    output = output.resolve()
    if any(output.is_relative_to(root) for root in (core, database.parent)):
        raise ValueError("Use a new export directory outside the dataset and project")
    with ExitStack() as stack:
        lock(stack, core)
        if database.parent != core:
            lock(stack, database.parent)
        for suffix in ("-wal", "-shm", "-journal"):
            if (database.parent / (database.name + suffix)).is_symlink():
                raise ValueError(f"SQLite sidecar {suffix} is a symbolic link")
        db = stack.enter_context(closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)))
        db.execute("PRAGMA query_only=ON")
        version, = db.execute("PRAGMA user_version").fetchone()
        if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
            raise ValueError("Source SQLite integrity check failed")
        if db.execute("PRAGMA foreign_key_check").fetchone() is not None:
            raise ValueError("Source SQLite foreign-key check failed")
        output.mkdir(mode=0o700)
        raw = output / "raw"
        raw.mkdir()
        snapshot = raw / database.name
        with closing(sqlite3.connect(snapshot)) as copy:
            db.backup(copy)
            copy.execute("PRAGMA journal_mode=DELETE")
            assert copy.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        collect_assets(database.parent, output)
        if database.parent == core:
            registry = core / "domain-packages.sqlite3"
            if registry.exists():
                require_regular(registry)
                with closing(sqlite3.connect(registry.as_uri() + "?mode=ro", uri=True)) as source:
                    with closing(sqlite3.connect(raw / registry.name)) as copy:
                        source.backup(copy)
                        copy.execute("PRAGMA journal_mode=DELETE")
        manifest = {"format": "devdesk-legacy-export/v1", "source": str(database),
                    "sqlite_user_version": version, "raw": [], "presentation": "facts.jsonl"}
        with (output / "facts.jsonl").open("w", encoding="utf-8") as facts:
            for table, ddl in db.execute(
                "SELECT name,sql FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name"
            ):
                columns = [row[1] for row in db.execute(f"PRAGMA table_xinfo({sql_name(table)})")
                           if row[6] == 0]
                facts.write(json.dumps({"table": table, "sql": ddl, "columns": columns}) + "\n")
                if columns:
                    fields = ",".join(map(sql_name, columns))
                    for row in db.execute(f"SELECT {fields} FROM {sql_name(table)}"):
                        facts.write(json.dumps({"table": table, "values": list(map(json_value, row))},
                                               ensure_ascii=False) + "\n")
        for path in sorted(raw.rglob("*")):
            if path.is_file():
                manifest["raw"].append({"file": str(path.relative_to(output)),
                                        "size": path.stat().st_size, "sha256": file_hash(path)})
        for path in [snapshot, output / "facts.jsonl"]:
            with path.open("rb") as handle:
                os.fsync(handle.fileno())
        publication = output / ".manifest-pending.json"
        with publication.open("x", encoding="utf-8") as handle:
            json.dump(manifest, handle, ensure_ascii=False, indent=2)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        publication.rename(output / "MANIFEST.json")
        directory = os.open(output, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
        return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--database", type=Path, required=True)
    parser.add_argument("--core", type=Path, required=True, help="Directory holding the legacy dataset lock")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        manifest = export(args.database, args.core, args.output)
    except (OSError, ValueError, sqlite3.Error) as error:
        parser.exit(1, f"Export failed: {error}\n")
    print(json.dumps({"version": manifest["sqlite_user_version"], "files": len(manifest["raw"])}))


if __name__ == "__main__":
    main()
