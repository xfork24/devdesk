"""Point a copied data set at itself.

The registry, the projects and their working copies are stored with absolute paths. A copy that
kept them would open the projects of the original: refused while another Host holds them, and
written to once it has stopped. The platform moves data sets, it does not copy them, so the copy
is rewritten here. Sealed payloads stay as they are; they record history and open nothing.
"""
import json
import sqlite3
from pathlib import Path

MARKER = ".devdesk-domain-storage"
LOCATIONS = "execution/git-operations/*.json"


def origin(data):
    """The folder the data set was written in, as its own domain folders name it."""
    roots = {json.loads(marker.read_text())["host_root"] for marker in data.glob(f"*/{MARKER}")}
    if len(roots) != 1:
        raise SystemExit(f"{data} 的领域目录登记不一致：{sorted(roots)}")
    return roots.pop()


def rewrite(database, old, new):
    """Replace the folder in every text of one database; immutable rows cannot name a place to open."""
    db = sqlite3.connect(database)
    try:
        for (table,) in db.execute("select name from sqlite_master where type='table' and sql not like 'CREATE VIRTUAL%'").fetchall():
            columns = db.execute(f'pragma table_info("{table}")').fetchall()
            mutable = " and immutable=0" if any(column[1] == "immutable" for column in columns) else ""
            for column in (column[1] for column in columns):
                db.execute(f"""update "{table}" set "{column}"=replace("{column}",?1,?2)
                    where typeof("{column}")='text' and instr("{column}",?1){mutable}""", (old, new))
        db.commit()
        db.execute("pragma wal_checkpoint(truncate)")
    finally:
        db.close()


def relocate(data):
    """Returns the folder the copy came from."""
    data = Path(data).resolve()
    old, new = origin(data), str(data)
    if old == new:
        return old
    # A path ends or goes on with a separator, so a sibling folder with the same beginning is left alone.
    for before, after in ((old + "/", new + "/"), (old + '"', new + '"')):
        for database in (*data.glob("core/*.sqlite3"), *data.glob("*/projects/*/project.sqlite3")):
            rewrite(database, before, after)
        for path in (*data.glob(f"*/{MARKER}"), *data.glob(f"*/projects/*/{LOCATIONS}")):
            text = path.read_text()
            if before in text:
                path.write_text(text.replace(before, after))
    outside = [root for root in roots(data) if not Path(root).is_relative_to(data)]
    if outside or origin(data) != new:
        raise SystemExit(f"副本仍指向原数据，不能启动：{outside or origin(data)}")
    return old


def roots(data):
    """Every folder the Host would open for this data set."""
    db = sqlite3.connect(f"file:{data / 'core/domain-packages.sqlite3'}?mode=ro", uri=True)
    try:
        found = [root for table in ("domain_storage", "domain_project_storage")
                 for (root,) in db.execute(f"select data_root from {table} where data_root is not null")]
    finally:
        db.close()
    for database in data.glob("*/projects/*/project.sqlite3"):
        db = sqlite3.connect(f"file:{database}?mode=ro", uri=True)
        try:
            found += [path for (path,) in db.execute("select workspace from projects where workspace like '/%'")]
            found += [path for (path,) in db.execute(
                "select json_extract(data,'$.path') from extension_resources where json_extract(data,'$.path') like '/%'")]
        finally:
            db.close()
    return found
